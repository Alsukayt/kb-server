//! Tests of encryption per folder: the store wrapper, the backup
//! confirmation, moves, rotation, and what kb_status and errors show.
//! Every key here is invented and made at test time.

use crate::caller::{Caller, Scope};
use crate::commit::CommitContext;
use crate::crypto::{MasterKey, RustCipher};
use crate::encrypted::{
    Backup, EncryptingStore, EncryptionError, KeyState, Rewrapped, backup_digest, rewrap_marker,
};
use crate::guard_suite::block_on;
use crate::memory::MemoryStore;
use crate::seal::{self, FileForm, Marker};
use crate::server::ServerInfo;
use crate::storage::{BlobSha, Change, CommitId, Storage, StorageError};
use crate::tools::dispatch;
use crate::writes::{self, AppendRequest, EditRequest, MoveRequest, WriteError, WriteRequest};
use serde_json::json;

const SECRET_TEXT: &str = "invented private line 6e2d";
const OTHER_TEXT: &str = "second invented line 91ab";

type Enc = EncryptingStore<MemoryStore, RustCipher>;

fn master(n: u8) -> MasterKey {
    MasterKey::from_bytes([n; 32])
}

fn ctx() -> CommitContext {
    CommitContext {
        client: "encryption-test-client".to_owned(),
        session: "encryption-test-session".to_owned(),
        reason: "encryption test".to_owned(),
    }
}

fn put(path: &str, content: &str) -> Change {
    Change::Put {
        path: path.to_owned(),
        content: content.to_owned(),
    }
}

/// A memory store holding `files`, committed straight, without the wrapper.
fn memory(files: &[(&str, &str)]) -> MemoryStore {
    let s = MemoryStore::new();
    if !files.is_empty() {
        block_on(async {
            let h = s.head().await.expect("head");
            let changes: Vec<Change> = files.iter().map(|(p, c)| put(p, c)).collect();
            s.commit(&h, &changes, "test seed").await.expect("seed");
        });
    }
    s
}

/// Keys for `m`, with the backup confirmed when `confirmed`.
fn keys(m: Option<MasterKey>, digest: Option<&str>) -> KeyState {
    block_on(KeyState::new(&RustCipher::counter(7), m, digest)).expect("keys")
}

fn confirmed(m: MasterKey) -> KeyState {
    let d = block_on(backup_digest(&RustCipher::counter(7), &m)).expect("digest");
    keys(Some(m), Some(&d))
}

fn wrap(inner: MemoryStore, k: KeyState) -> Enc {
    EncryptingStore::new(inner, RustCipher::counter(11), k)
}

/// A store with an empty marker on `secret/` and a plain folder `plain/`.
fn base() -> Enc {
    wrap(
        memory(&[
            ("secret/.sensitive", ""),
            ("plain/readme-note.md", "# Plain\n"),
        ]),
        confirmed(master(1)),
    )
}

fn head<S: Storage>(s: &S) -> CommitId {
    block_on(s.head()).expect("head")
}

fn raw(s: &Enc, path: &str) -> Option<String> {
    let h = head(s);
    block_on(s.inner().read(&h, path))
        .expect("raw read")
        .map(|f| f.content)
}

fn read(s: &Enc, path: &str) -> Result<Option<String>, StorageError> {
    let h = head(s);
    block_on(s.read(&h, path)).map(|f| f.map(|f| f.content))
}

fn write(s: &Enc, path: &str, content: &str) -> Result<crate::writes::WriteOutcome, WriteError> {
    let h = head(s);
    let sha = block_on(s.read(&h, path))
        .ok()
        .flatten()
        .map(|f| f.sha.as_str().to_owned());
    block_on(writes::write(
        s,
        &ctx(),
        WriteRequest {
            path,
            content,
            expect_sha: sha.as_deref(),
            allow_shrink: true,
        },
    ))
}

fn refused_by(got: Result<impl std::fmt::Debug, WriteError>, want: EncryptionError) {
    match got {
        Ok(o) => panic!("expected {want:?}, the write succeeded: {o:?}"),
        Err(e) => assert_eq!(e, WriteError::Storage(StorageError::Encryption(want))),
    }
}

fn note(text: &str) -> String {
    format!("# Private\n\n## Log\n\n- {text}\n")
}

#[test]
fn write_into_encrypted_folder_stores_only_ciphertext() {
    let s = base();
    let before = s.inner().commit_count();
    let marker_before = raw(&s, "secret/.sensitive").expect("marker");
    assert_eq!(seal::parse_marker(&marker_before), Marker::Empty);
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    assert_eq!(s.inner().commit_count(), before + 1, "one commit");
    let stored = raw(&s, "secret/a.md").expect("stored");
    assert!(
        matches!(seal::parse_file(&stored), FileForm::Sealed(_)),
        "{stored}"
    );
    assert!(!stored.contains(SECRET_TEXT));
    assert!(matches!(
        seal::parse_marker(&raw(&s, "secret/.sensitive").expect("marker")),
        Marker::Keyed(_)
    ));
    assert_eq!(read(&s, "secret/a.md").unwrap(), Some(note(SECRET_TEXT)));
    // Outside the encrypted folder nothing changes.
    write(&s, "plain/b.md", &note(OTHER_TEXT)).expect("plain write");
    assert_eq!(raw(&s, "plain/b.md"), Some(note(OTHER_TEXT)));
}

#[test]
fn every_write_tool_stores_only_ciphertext() {
    let s = base();
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    let h = head(&s);
    let sha = block_on(s.read(&h, "secret/a.md")).unwrap().unwrap().sha;
    block_on(writes::append(
        &s,
        &ctx(),
        AppendRequest {
            path: "secret/a.md",
            heading: "## Log",
            text: "- appended 3f1c",
        },
    ))
    .expect("append");
    let h = head(&s);
    let sha2 = block_on(s.read(&h, "secret/a.md")).unwrap().unwrap().sha;
    assert_ne!(sha, sha2);
    block_on(writes::edit(
        &s,
        &ctx(),
        EditRequest {
            path: "secret/a.md",
            expect_sha: sha2.as_str(),
            passage: "appended 3f1c",
            replacement: "edited 3f1c",
        },
    ))
    .expect("edit");
    block_on(writes::move_note(
        &s,
        &ctx(),
        MoveRequest {
            from: "secret/a.md",
            to: "secret/sub/b.md",
        },
    ))
    .expect("move");
    let stored = raw(&s, "secret/sub/b.md").expect("moved");
    assert!(matches!(seal::parse_file(&stored), FileForm::Sealed(_)));
    for t in [SECRET_TEXT, "3f1c", "Private"] {
        assert!(!stored.contains(t), "{t}");
    }
    assert_eq!(raw(&s, "secret/a.md"), None);
    let back = read(&s, "secret/sub/b.md").unwrap().unwrap();
    assert!(
        back.contains(SECRET_TEXT) && back.contains("- edited 3f1c"),
        "{back}"
    );
}

#[test]
fn moved_ciphertext_does_not_decrypt() {
    let s = base();
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    let stored = raw(&s, "secret/a.md").unwrap();
    // Copied by hand to another path in the same folder, same key.
    let h = head(&s);
    block_on(
        s.inner()
            .commit(&h, &[put("secret/b.md", &stored)], "copy by hand"),
    )
    .unwrap();
    assert_eq!(
        read(&s, "secret/b.md"),
        Err(StorageError::Encryption(EncryptionError::Undecryptable))
    );
    assert_eq!(read(&s, "secret/a.md").unwrap(), Some(note(SECRET_TEXT)));
}

#[test]
fn ciphertext_outside_its_folder_is_refused() {
    let s = base();
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    let stored = raw(&s, "secret/a.md").unwrap();
    let h = head(&s);
    block_on(
        s.inner()
            .commit(&h, &[put("plain/a.md", &stored)], "copy by hand"),
    )
    .unwrap();
    assert_eq!(
        read(&s, "plain/a.md"),
        Err(StorageError::Encryption(EncryptionError::KeyNotFound))
    );
    let broken = stored.replacen("kb-sealed 1 ", "kb-sealed 1 x", 1);
    let h = head(&s);
    block_on(
        s.inner()
            .commit(&h, &[put("secret/c.md", &broken)], "broken"),
    )
    .unwrap();
    assert_eq!(
        read(&s, "secret/c.md"),
        Err(StorageError::Encryption(EncryptionError::FileUnreadable))
    );
}

#[test]
fn wrong_master_key_is_refused() {
    let a = base();
    write(&a, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    let inner = memory(&[]);
    // The same repository content, under another master key.
    let files: Vec<(String, String)> = ["secret/.sensitive", "secret/a.md"]
        .iter()
        .map(|p| ((*p).to_owned(), raw(&a, p).unwrap()))
        .collect();
    block_on(async {
        let h = inner.head().await.unwrap();
        let changes: Vec<Change> = files.iter().map(|(p, c)| put(p, c)).collect();
        inner.commit(&h, &changes, "copy").await.unwrap();
    });
    let b = wrap(inner, confirmed(master(2)));
    let marker = raw(&b, "secret/.sensitive").unwrap();
    let before = b.inner().commit_count();
    assert_eq!(
        read(&b, "secret/a.md"),
        Err(StorageError::Encryption(EncryptionError::WrongMasterKey))
    );
    refused_by(
        write(&b, "secret/new.md", &note(OTHER_TEXT)),
        EncryptionError::WrongMasterKey,
    );
    assert_eq!(b.inner().commit_count(), before, "nothing committed");
    assert_eq!(raw(&b, "secret/.sensitive").unwrap(), marker, "marker kept");
}

#[test]
fn encrypted_write_needs_backup_confirmation() {
    let s = base();
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write while confirmed");
    let snapshot: Vec<(String, String)> =
        ["secret/.sensitive", "secret/a.md", "plain/readme-note.md"]
            .iter()
            .map(|p| ((*p).to_owned(), raw(&s, p).unwrap()))
            .collect();
    let inner = memory(&[]);
    block_on(async {
        let h = inner.head().await.unwrap();
        let changes: Vec<Change> = snapshot.iter().map(|(p, c)| put(p, c)).collect();
        inner.commit(&h, &changes, "copy").await.unwrap();
    });
    let u = wrap(inner, keys(Some(master(1)), None));
    let before = u.inner().commit_count();
    refused_by(
        write(&u, "secret/b.md", &note(OTHER_TEXT)),
        EncryptionError::BackupNotConfirmed,
    );
    refused_by(
        write(&u, "secret/a.md", &note(OTHER_TEXT)),
        EncryptionError::BackupNotConfirmed,
    );
    assert_eq!(u.inner().commit_count(), before, "nothing committed");
    // Reads are not affected, nor plain writes.
    assert_eq!(read(&u, "secret/a.md").unwrap(), Some(note(SECRET_TEXT)));
    write(&u, "plain/c.md", "# C\n").expect("plain write");
}

#[test]
fn first_encrypted_write_needs_backup_confirmation() {
    let u = wrap(
        memory(&[("secret/.sensitive", "")]),
        keys(Some(master(1)), None),
    );
    refused_by(
        write(&u, "secret/a.md", &note(SECRET_TEXT)),
        EncryptionError::BackupNotConfirmed,
    );
    assert_eq!(raw(&u, "secret/a.md"), None);
    assert_eq!(raw(&u, "secret/.sensitive"), Some(String::new()));
    let msg = StorageError::Encryption(EncryptionError::BackupNotConfirmed).to_string();
    assert!(
        msg.contains("KB_MASTER_KEY_BACKUP_SHA256") && msg.contains("SETUP"),
        "{msg}"
    );
}

#[test]
fn wrong_backup_digest_refuses_encrypted_writes() {
    let other = block_on(backup_digest(&RustCipher::counter(1), &master(9))).unwrap();
    let k = keys(Some(master(1)), Some(&other));
    assert_eq!(k.status().backup, Backup::Mismatch);
    let s = wrap(memory(&[("secret/.sensitive", "")]), k);
    refused_by(
        write(&s, "secret/a.md", &note(SECRET_TEXT)),
        EncryptionError::BackupMismatch,
    );
    let junk = keys(Some(master(1)), Some(&"0".repeat(64)));
    assert_eq!(junk.status().backup, Backup::Mismatch);
}

#[test]
fn backup_digest_is_sha256_of_the_key_text() {
    use sha2::Digest as _;
    let m = master(3);
    let want = crate::crypto::hex(&sha2::Sha256::digest(m.to_text().as_bytes()));
    assert_eq!(
        block_on(backup_digest(&RustCipher::counter(1), &m)).unwrap(),
        want
    );
    assert_eq!(
        keys(Some(m.clone()), Some(&want)).status().backup,
        Backup::Confirmed
    );
    assert_eq!(keys(Some(m.clone()), None).status().backup, Backup::NotSet);
    assert_eq!(keys(Some(m), Some("  ")).status().backup, Backup::NotSet);
}

#[test]
fn no_master_key_refuses_encrypted_reads_and_writes() {
    let s = base();
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    let snapshot: Vec<(String, String)> = ["secret/.sensitive", "secret/a.md"]
        .iter()
        .map(|p| ((*p).to_owned(), raw(&s, p).unwrap()))
        .collect();
    let inner = memory(&[("plain/x.md", "# X\n")]);
    block_on(async {
        let h = inner.head().await.unwrap();
        let changes: Vec<Change> = snapshot.iter().map(|(p, c)| put(p, c)).collect();
        inner.commit(&h, &changes, "copy").await.unwrap();
    });
    let n = wrap(inner, keys(None, None));
    assert_eq!(
        read(&n, "secret/a.md"),
        Err(StorageError::Encryption(EncryptionError::KeyMissing))
    );
    refused_by(
        write(&n, "secret/b.md", "# B\n"),
        EncryptionError::KeyMissing,
    );
    assert_eq!(read(&n, "plain/x.md").unwrap(), Some("# X\n".to_owned()));
}

#[test]
fn move_out_of_encrypted_folder_is_refused() {
    let s = base();
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    let before = s.inner().commit_count();
    let got = block_on(writes::move_note(
        &s,
        &ctx(),
        MoveRequest {
            from: "secret/a.md",
            to: "plain/a.md",
        },
    ));
    refused_by(got, EncryptionError::MoveOut);
    assert_eq!(s.inner().commit_count(), before);
    assert_eq!(raw(&s, "plain/a.md"), None);
    assert!(raw(&s, "secret/a.md").is_some());
}

#[test]
fn moves_into_and_between_encrypted_folders_encrypt_for_the_destination() {
    let s = wrap(
        memory(&[
            ("secret/.sensitive", ""),
            ("vault/.sensitive", ""),
            ("plain/p.md", &note(OTHER_TEXT)),
        ]),
        confirmed(master(1)),
    );
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    for (from, to) in [("secret/a.md", "vault/a.md"), ("plain/p.md", "secret/p.md")] {
        block_on(writes::move_note(&s, &ctx(), MoveRequest { from, to })).expect(to);
        let stored = raw(&s, to).unwrap();
        let FileForm::Sealed(f) = seal::parse_file(&stored) else {
            panic!("{to} is not sealed");
        };
        let Marker::Keyed(w) =
            seal::parse_marker(&raw(&s, &seal::marker_path(seal::folder_of(to))).unwrap())
        else {
            panic!("no key for {to}");
        };
        assert_eq!(f.key, w.key, "{to} uses its own folder's key");
        assert_eq!(raw(&s, from), None);
    }
    assert_eq!(read(&s, "vault/a.md").unwrap(), Some(note(SECRET_TEXT)));
    assert_eq!(read(&s, "secret/p.md").unwrap(), Some(note(OTHER_TEXT)));
}

#[test]
fn write_of_sealed_text_is_refused() {
    let s = base();
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    let stored = raw(&s, "secret/a.md").unwrap();
    for path in ["secret/b.md", "plain/b.md"] {
        refused_by(write(&s, path, &stored), EncryptionError::SealedContent);
        assert_eq!(raw(&s, path), None);
    }
}

#[test]
fn unreadable_marker_refuses_writes() {
    let s = wrap(
        memory(&[("secret/.sensitive", "this folder is private\n")]),
        confirmed(master(1)),
    );
    refused_by(
        write(&s, "secret/a.md", &note(SECRET_TEXT)),
        EncryptionError::MarkerUnreadable,
    );
    assert_eq!(raw(&s, "secret/a.md"), None);
    // An unreadable marker below a good one refuses too.
    let t = wrap(
        memory(&[("a/.sensitive", ""), ("a/b/.sensitive", "version = 9\n")]),
        confirmed(master(1)),
    );
    refused_by(
        write(&t, "a/b/x.md", &note(SECRET_TEXT)),
        EncryptionError::MarkerUnreadable,
    );
    write(&t, "a/y.md", &note(OTHER_TEXT)).expect("beside the bad marker");
}

#[test]
fn marker_changes_through_the_core_are_refused() {
    let s = base();
    let h = head(&s);
    for c in [
        put("secret/.sensitive", ""),
        Change::Delete {
            path: "secret/.sensitive".to_owned(),
        },
        put(".sensitive", ""),
    ] {
        assert_eq!(
            block_on(s.commit(&h, &[c], "marker")),
            Err(StorageError::Encryption(EncryptionError::MarkerPath))
        );
    }
}

#[test]
fn nested_markers_keep_old_files_readable() {
    let s = wrap(memory(&[("a/b/.sensitive", "")]), confirmed(master(1)));
    write(&s, "a/b/x.md", &note(SECRET_TEXT)).expect("inner write");
    // A marker is added above, by hand.
    let h = head(&s);
    block_on(
        s.inner()
            .commit(&h, &[put("a/.sensitive", "")], "outer marker"),
    )
    .unwrap();
    assert_eq!(read(&s, "a/b/x.md").unwrap(), Some(note(SECRET_TEXT)));
    write(&s, "a/b/y.md", &note(OTHER_TEXT)).expect("write under both");
    let Marker::Keyed(outer) = seal::parse_marker(&raw(&s, "a/.sensitive").unwrap()) else {
        panic!("the outer marker governs and gets the key");
    };
    let FileForm::Sealed(y) = seal::parse_file(&raw(&s, "a/b/y.md").unwrap()) else {
        panic!("y not sealed");
    };
    assert_eq!(y.key, outer.key);
    assert_eq!(read(&s, "a/b/y.md").unwrap(), Some(note(OTHER_TEXT)));
    assert_eq!(read(&s, "a/b/x.md").unwrap(), Some(note(SECRET_TEXT)));
}

#[test]
fn plain_file_in_encrypted_folder_is_encrypted_on_its_next_write() {
    let s = wrap(
        memory(&[
            ("secret/.sensitive", ""),
            ("secret/old.md", &note(SECRET_TEXT)),
        ]),
        confirmed(master(1)),
    );
    let h = head(&s);
    let f = block_on(s.read(&h, "secret/old.md")).unwrap().unwrap();
    assert_eq!(f.content, note(SECRET_TEXT));
    assert_eq!(f.sha, BlobSha::of(&note(SECRET_TEXT)));
    block_on(writes::edit(
        &s,
        &ctx(),
        EditRequest {
            path: "secret/old.md",
            expect_sha: f.sha.as_str(),
            passage: SECRET_TEXT,
            replacement: OTHER_TEXT,
        },
    ))
    .expect("edit");
    let stored = raw(&s, "secret/old.md").unwrap();
    assert!(matches!(seal::parse_file(&stored), FileForm::Sealed(_)));
    assert_eq!(read(&s, "secret/old.md").unwrap(), Some(note(OTHER_TEXT)));
}

#[test]
fn stale_sha_guard_works_on_encrypted_files() {
    let s = base();
    let out = write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    assert_eq!(out.sha, BlobSha::of(&note(SECRET_TEXT)));
    write(&s, "secret/a.md", &note(OTHER_TEXT)).expect("second write");
    let got = block_on(writes::edit(
        &s,
        &ctx(),
        EditRequest {
            path: "secret/a.md",
            expect_sha: out.sha.as_str(),
            passage: OTHER_TEXT,
            replacement: "x",
        },
    ));
    assert_eq!(got.unwrap_err(), WriteError::StaleSha);
}

#[test]
fn rotation_rewraps_without_reencrypting() {
    let c = RustCipher::counter(5);
    let s = wrap(
        memory(&[("secret/.sensitive", ""), ("other/.sensitive", "")]),
        confirmed(master(1)),
    );
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    let file_before = raw(&s, "secret/a.md").unwrap();
    let marker = raw(&s, "secret/.sensitive").unwrap();
    let new_text = match block_on(rewrap_marker(&c, "secret", &marker, &master(1), &master(2))) {
        Ok(Rewrapped::Changed(t)) => t,
        other => panic!("{other:?}"),
    };
    let (Marker::Keyed(old_w), Marker::Keyed(new_w)) =
        (seal::parse_marker(&marker), seal::parse_marker(&new_text))
    else {
        panic!("markers");
    };
    assert_eq!(old_w.key, new_w.key, "the data key keeps its id");
    assert_ne!(old_w.master, new_w.master);
    // Running again is harmless; an empty marker needs nothing.
    assert_eq!(
        block_on(rewrap_marker(
            &c,
            "secret",
            &new_text,
            &master(1),
            &master(2)
        )),
        Ok(Rewrapped::AlreadyNew)
    );
    assert_eq!(
        block_on(rewrap_marker(&c, "other", "", &master(1), &master(2))),
        Ok(Rewrapped::Empty)
    );
    assert_eq!(
        block_on(rewrap_marker(&c, "secret", &marker, &master(3), &master(2))),
        Err(EncryptionError::WrongMasterKey)
    );
    // The rewrapped marker in the repository: the file is byte for byte
    // the same and opens with the new key only.
    let h = head(&s);
    block_on(
        s.inner()
            .commit(&h, &[put("secret/.sensitive", &new_text)], "rotate"),
    )
    .unwrap();
    assert_eq!(raw(&s, "secret/a.md").unwrap(), file_before);
    let inner = memory(&[
        ("secret/.sensitive", &new_text),
        ("secret/a.md", &file_before),
    ]);
    let new = wrap(inner, confirmed(master(2)));
    assert_eq!(read(&new, "secret/a.md").unwrap(), Some(note(SECRET_TEXT)));
    assert_eq!(
        read(&s, "secret/a.md"),
        Err(StorageError::Encryption(EncryptionError::WrongMasterKey))
    );
}

#[test]
fn debug_and_errors_hold_no_key_or_note_text() {
    let s = base();
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    let m = master(0x5a);
    let text = m.to_text();
    let k = confirmed(m);
    let shown = format!("{k:?} {s:?}");
    assert!(!shown.contains(&text[6..]), "{shown}");
    assert!(!shown.contains("90, 90"), "{shown}");
    assert!(!shown.to_lowercase().contains("5a5a"), "{shown}");
    for e in [
        EncryptionError::KeyMissing,
        EncryptionError::BackupNotConfirmed,
        EncryptionError::BackupMismatch,
        EncryptionError::WrongMasterKey,
        EncryptionError::KeyNotFound,
        EncryptionError::Undecryptable,
        EncryptionError::FileUnreadable,
        EncryptionError::MarkerUnreadable,
        EncryptionError::SealedContent,
        EncryptionError::MoveOut,
        EncryptionError::MarkerPath,
        EncryptionError::Cipher,
    ] {
        let t = format!("{e} {e:?} {:?}", StorageError::Encryption(e));
        assert!(
            !t.contains(SECRET_TEXT) && !t.contains("secret/a.md"),
            "{t}"
        );
    }
}

fn status_of(s: &Enc) -> serde_json::Value {
    let caller = Caller::new("sample-user", Scope::Read, "c", "s").unwrap();
    let info = ServerInfo {
        build: "test".to_owned(),
        credential: None,
    };
    block_on(dispatch(s, &info, &caller, "kb_status", &json!({}))).expect("status")
}

#[test]
fn status_reports_encryption_without_key_material() {
    let m = master(0x33);
    let text = m.to_text();
    let s = wrap(memory(&[("a.md", "# A\n")]), keys(Some(m.clone()), None));
    let v = status_of(&s);
    assert_eq!(
        v["encryption"],
        json!({"master_key_set": true, "backup_confirmed": false, "backup": "not confirmed: no digest set"})
    );
    let c = wrap(memory(&[("a.md", "# A\n")]), confirmed(m));
    let v2 = status_of(&c);
    assert_eq!(v2["encryption"]["backup_confirmed"], json!(true));
    for out in [v.to_string(), v2.to_string()] {
        assert!(!out.contains(&text[6..]) && !out.contains("3333"), "{out}");
    }
    let none = wrap(memory(&[("a.md", "# A\n")]), keys(None, None));
    assert_eq!(
        status_of(&none)["encryption"]["master_key_set"],
        json!(false)
    );
}

#[test]
fn kb_read_and_kb_edit_work_on_encrypted_files() {
    let s = wrap(
        memory(&[
            ("users/sample-user/personal/.sensitive", ""),
            ("users/sample-user/README.md", "# Me\n"),
        ]),
        confirmed(master(1)),
    );
    let w = Caller::new("sample-user", Scope::Write, "c", "s").unwrap();
    let info = ServerInfo {
        build: "test".to_owned(),
        credential: None,
    };
    let path = "users/sample-user/personal/diary.md";
    let r = block_on(dispatch(
        &s,
        &info,
        &w,
        "kb_write",
        &json!({"path": path, "content": note(SECRET_TEXT), "reason": "test"}),
    ))
    .expect("write");
    assert_eq!(r["sha"], json!(BlobSha::of(&note(SECRET_TEXT)).as_str()));
    let got = block_on(dispatch(&s, &info, &w, "kb_read", &json!({"path": path}))).expect("read");
    assert_eq!(got["content"], json!(note(SECRET_TEXT)));
    let e = block_on(dispatch(
        &s,
        &info,
        &w,
        "kb_edit",
        &json!({"path": path, "expect_sha": got["sha"], "passage": SECRET_TEXT, "replacement": OTHER_TEXT, "reason": "test"}),
    ))
    .expect("edit");
    let after = block_on(dispatch(&s, &info, &w, "kb_read", &json!({"path": path}))).expect("read");
    assert_eq!(after["sha"], e["sha"]);
    assert!(!raw(&s, path).unwrap().contains(OTHER_TEXT));
    // A refusal answers with the fixed text only.
    let bad = block_on(dispatch(
        &s,
        &info,
        &w,
        "kb_move",
        &json!({"from": path, "to": "users/sample-user/diary.md", "reason": "test"}),
    ))
    .unwrap_err();
    let shown = bad.to_json().to_string();
    assert!(shown.contains("cannot be moved"), "{shown}");
    assert!(!shown.contains(OTHER_TEXT));
}
