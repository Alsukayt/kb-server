//! Tests of encryption per folder: the store wrapper, the backup
//! confirmation, moves, rotation, and what kb_status and errors show.
//! Every key here is invented and made at test time.

use crate::caller::{Caller, Scope};
use crate::commit::CommitContext;
use crate::crypto::{DataKey, KeyId};
use crate::crypto::{MasterKey, RustCipher};
use crate::encrypted::{
    Backup, EncryptedFolders, EncryptingStore, EncryptionError, KeyState, Rewrapped, SCAN_LIMIT,
    WITHHELD_REASON, backup_digest, master_id, rewrap_marker, seal_text, unwrap_key, wrap_key,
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

/// The folders most tests list in KB_ENCRYPTED_FOLDERS.
const LISTED: &str = "secret,vault,other,users/sample-user/personal";

fn listed(folders: &str) -> EncryptedFolders {
    EncryptedFolders::parse(folders).expect("listing")
}

fn wrap(inner: MemoryStore, k: KeyState) -> Enc {
    wrap_listed(inner, k, LISTED)
}

fn wrap_listed(inner: MemoryStore, k: KeyState, folders: &str) -> Enc {
    EncryptingStore::new(inner, RustCipher::counter(11), k, listed(folders))
}

/// A new memory store holding a copy of `paths` from `s`, as stored.
fn copy_of(s: &Enc, paths: &[&str]) -> MemoryStore {
    let files: Vec<(String, String)> = paths
        .iter()
        .map(|p| ((*p).to_owned(), raw(s, p).expect("copied file")))
        .collect();
    let inner = memory(&[]);
    block_on(async {
        let h = inner.head().await.expect("head");
        let changes: Vec<Change> = files.iter().map(|(p, c)| put(p, c)).collect();
        inner.commit(&h, &changes, "copy").await.expect("copy");
    });
    inner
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
    let t = wrap_listed(
        memory(&[("a/.sensitive", ""), ("a/b/.sensitive", "version = 9\n")]),
        confirmed(master(1)),
        "a",
    );
    refused_by(
        write(&t, "a/b/x.md", &note(SECRET_TEXT)),
        EncryptionError::MarkerUnreadable,
    );
    write(&t, "a/y.md", &note(OTHER_TEXT)).expect("beside the bad marker");
    // Second review of slice 8: an unreadable marker in a folder that is
    // not listed refuses writes too (it may be a damaged key), and stays.
    let u = wrap_listed(
        memory(&[("loose/.sensitive", "this folder is private\n")]),
        confirmed(master(1)),
        "secret",
    );
    let before = u.inner().commit_count();
    for path in ["loose/a.md", "loose/deeper/b.md"] {
        refused_by(
            write(&u, path, &note(SECRET_TEXT)),
            EncryptionError::MarkerUnreadable,
        );
        assert_eq!(raw(&u, path), None, "{path}");
    }
    assert_eq!(u.inner().commit_count(), before, "nothing committed");
    assert_eq!(
        raw(&u, "loose/.sensitive").as_deref(),
        Some("this folder is private\n")
    );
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
    let first = wrap_listed(
        memory(&[("a/b/.sensitive", "")]),
        confirmed(master(1)),
        "a/b",
    );
    write(&first, "a/b/x.md", &note(SECRET_TEXT)).expect("inner write");
    // A marker is added above by hand, and the owner lists the outer
    // folder instead of the inner one.
    let h = head(&first);
    block_on(
        first
            .inner()
            .commit(&h, &[put("a/.sensitive", "")], "outer marker"),
    )
    .unwrap();
    let s = wrap_listed(
        copy_of(&first, &["a/.sensitive", "a/b/.sensitive", "a/b/x.md"]),
        confirmed(master(1)),
        "a",
    );
    assert_eq!(read(&s, "a/b/x.md").unwrap(), Some(note(SECRET_TEXT)));
    write(&s, "a/b/y.md", &note(OTHER_TEXT)).expect("write under both");
    let Marker::Keyed(outer) = seal::parse_marker(&raw(&s, "a/.sensitive").unwrap()) else {
        panic!("the listed outer folder's marker governs and gets the key");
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
        EncryptionError::MarkerMissing,
        EncryptionError::NotListed,
        EncryptionError::MarkerEmptied,
        EncryptionError::ScanLimit,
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
        find_plan: Default::default(),
        today: Some("2026-12-14".to_owned()),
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
        find_plan: Default::default(),
        today: Some("2026-12-14".to_owned()),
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

// Review of slice 8, finding 2, 3 and 11: encryption is opted in per folder
// through KB_ENCRYPTED_FOLDERS. The marker alone turns nothing on.

#[test]
fn encrypted_folders_setting_is_parsed_strictly() {
    for empty in ["", "  ", " \n "] {
        assert!(
            EncryptedFolders::parse(empty).unwrap().is_empty(),
            "{empty:?}"
        );
    }
    let f = EncryptedFolders::parse(" users/ann/personal , vault ").unwrap();
    assert_eq!(f.folders(), ["users/ann/personal", "vault"]);
    assert!(!f.is_empty());
    assert_eq!(f.listing("vault"), Some("vault"));
    assert_eq!(
        f.listing("users/ann/personal/sub/deeper"),
        Some("users/ann/personal")
    );
    for outside in [
        "",
        "users",
        "users/ann",
        "users/ann/personalx",
        "vault2",
        "a/vault",
    ] {
        assert_eq!(f.listing(outside), None, "{outside}");
    }
    let long = "x".repeat(300);
    let bad = [
        "/vault",
        "vault/",
        "a//b",
        "Vault",
        "a,,b",
        "a,",
        ",a",
        ".",
        "..",
        ".kb",
        "a/.hidden",
        "a/../b",
        "a b",
        "a\\b",
        "notes.md",
        "notes.md/sub",
        "a,a",
        "a,a/b",
        "a/b,a",
        long.as_str(),
    ];
    for b in bad {
        let e = EncryptedFolders::parse(b).expect_err(b);
        assert!(
            !e.to_string().contains("a/.hidden") && !e.to_string().contains("Vault"),
            "{e}"
        );
    }
}

#[test]
fn unlisted_folder_with_empty_marker_writes_plain() {
    let s = wrap_listed(
        memory(&[("secret/.sensitive", "")]),
        confirmed(master(1)),
        "",
    );
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    assert_eq!(raw(&s, "secret/a.md"), Some(note(SECRET_TEXT)));
    assert_eq!(
        raw(&s, "secret/.sensitive"),
        Some(String::new()),
        "no key made"
    );
    // With no master key at all, as a server without encryption runs.
    let n = wrap_listed(memory(&[("secret/.sensitive", "")]), keys(None, None), "");
    write(&n, "secret/b.md", "# B\n").expect("plain write without a key");
    assert_eq!(raw(&n, "secret/b.md"), Some("# B\n".to_owned()));
    // A listed sibling does not reach it.
    let o = wrap_listed(
        memory(&[("secret/.sensitive", ""), ("vault/.sensitive", "")]),
        confirmed(master(1)),
        "vault",
    );
    write(&o, "secret/c.md", "# C\n").expect("write beside a listed folder");
    assert_eq!(raw(&o, "secret/c.md"), Some("# C\n".to_owned()));
}

#[test]
fn listed_folder_without_marker_refuses_writes() {
    let s = wrap_listed(
        memory(&[("plain/x.md", "# X\n"), ("secret/sub/.sensitive", "")]),
        confirmed(master(1)),
        "secret",
    );
    let before = s.inner().commit_count();
    for path in ["secret/a.md", "secret/sub/b.md", "secret/deep/er/c.md"] {
        refused_by(
            write(&s, path, &note(SECRET_TEXT)),
            EncryptionError::MarkerMissing,
        );
        assert_eq!(raw(&s, path), None, "{path}");
    }
    let moved = block_on(writes::move_note(
        &s,
        &ctx(),
        MoveRequest {
            from: "plain/x.md",
            to: "secret/x.md",
        },
    ));
    refused_by(moved, EncryptionError::MarkerMissing);
    assert_eq!(s.inner().commit_count(), before, "nothing committed");
    let msg = EncryptionError::MarkerMissing.to_string();
    assert!(msg.contains("KB_ENCRYPTED_FOLDERS"), "{msg}");
}

#[test]
fn deleted_marker_never_turns_writes_plain() {
    let s = base();
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    let h = head(&s);
    block_on(s.inner().commit(
        &h,
        &[Change::Delete {
            path: "secret/.sensitive".to_owned(),
        }],
        "marker deleted in git",
    ))
    .unwrap();
    let before = s.inner().commit_count();
    refused_by(
        write(&s, "secret/b.md", &note(OTHER_TEXT)),
        EncryptionError::MarkerMissing,
    );
    assert_eq!(raw(&s, "secret/b.md"), None);
    assert_eq!(s.inner().commit_count(), before);
}

#[test]
fn unlisted_keyed_folder_reads_but_refuses_writes() {
    let s = base();
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write while listed");
    let u = wrap_listed(
        copy_of(
            &s,
            &["secret/.sensitive", "secret/a.md", "plain/readme-note.md"],
        ),
        confirmed(master(1)),
        "vault",
    );
    let marker = raw(&u, "secret/.sensitive").unwrap();
    let before = u.inner().commit_count();
    assert_eq!(read(&u, "secret/a.md").unwrap(), Some(note(SECRET_TEXT)));
    for path in ["secret/b.md", "secret/sub/c.md", "secret/a.md"] {
        refused_by(
            write(&u, path, &note(OTHER_TEXT)),
            EncryptionError::NotListed,
        );
    }
    let h = head(&u);
    let sha = block_on(u.read(&h, "secret/a.md")).unwrap().unwrap().sha;
    let edited = block_on(writes::edit(
        &u,
        &ctx(),
        EditRequest {
            path: "secret/a.md",
            expect_sha: sha.as_str(),
            passage: SECRET_TEXT,
            replacement: OTHER_TEXT,
        },
    ));
    refused_by(edited, EncryptionError::NotListed);
    let moved = block_on(writes::move_note(
        &u,
        &ctx(),
        MoveRequest {
            from: "secret/a.md",
            to: "plain/a.md",
        },
    ));
    assert!(moved.is_err(), "a move out of the keyed folder succeeded");
    assert_eq!(u.inner().commit_count(), before, "nothing committed");
    assert_eq!(raw(&u, "secret/.sensitive").unwrap(), marker, "no new key");
    assert_eq!(raw(&u, "plain/a.md"), None);
    let msg = EncryptionError::NotListed.to_string();
    assert!(msg.contains("KB_ENCRYPTED_FOLDERS"), "{msg}");
}

// Finding 1: the reason a client gives is not kept for encrypted folders.

#[test]
fn commit_reason_is_withheld_for_encrypted_folders() {
    let s = base();
    let private = CommitContext {
        reason: "private reason 4b7e".to_owned(),
        ..ctx()
    };
    let last_message = |s: &Enc| s.inner().message(&head(s)).expect("message");
    block_on(writes::write(
        &s,
        &private,
        WriteRequest {
            path: "secret/a.md",
            content: &note(SECRET_TEXT),
            expect_sha: None,
            allow_shrink: false,
        },
    ))
    .expect("encrypted write");
    let msg = last_message(&s);
    assert!(msg.starts_with("kb write secret/a.md\n"), "{msg}");
    assert!(
        msg.contains(&format!("\nReason: {WITHHELD_REASON}\n")),
        "{msg}"
    );
    assert!(msg.contains("\nClient: encryption-test-client\n"), "{msg}");
    assert!(
        msg.contains("\nSession: encryption-test-session\n"),
        "{msg}"
    );
    assert!(!msg.contains("4b7e"), "{msg}");
    // A move from a plain folder into an encrypted one.
    write(&s, "plain/m.md", "# M\n").expect("plain");
    block_on(writes::move_note(
        &s,
        &private,
        MoveRequest {
            from: "plain/m.md",
            to: "secret/m.md",
        },
    ))
    .expect("move in");
    let msg = last_message(&s);
    assert!(
        msg.starts_with("kb move plain/m.md to secret/m.md\n"),
        "{msg}"
    );
    assert!(!msg.contains("4b7e"), "{msg}");
    // A plain write keeps its reason.
    let plain = CommitContext {
        reason: "plain reason 2c9d".to_owned(),
        ..ctx()
    };
    block_on(writes::write(
        &s,
        &plain,
        WriteRequest {
            path: "plain/b.md",
            content: "# B\n",
            expect_sha: None,
            allow_shrink: false,
        },
    ))
    .expect("plain write");
    let msg = last_message(&s);
    assert!(msg.contains("\nReason: plain reason 2c9d\n"), "{msg}");
}

// Finding 4: every seal and every wrap takes a new nonce.

#[test]
fn sealing_twice_uses_fresh_nonces() {
    let c = RustCipher::counter(31);
    let key = DataKey::from_bytes([7; 32]);
    let id = KeyId([8; 16]);
    let seal = |text: &str| block_on(seal_text(&c, "secret/a.md", id, &key, text)).unwrap();
    let (a, b) = (seal("same text 7c1a\n"), seal("same text 7c1a\n"));
    assert_ne!(a, b, "the same text sealed twice gave the same file");
    let (FileForm::Sealed(fa), FileForm::Sealed(fb)) = (seal::parse_file(&a), seal::parse_file(&b))
    else {
        panic!("not sealed");
    };
    assert_ne!(fa.nonce, fb.nonce);
    assert_ne!(fa.body, fb.body);
}

#[test]
fn wrapping_twice_uses_fresh_nonces() {
    let c = RustCipher::counter(32);
    let m = master(1);
    let mid = block_on(master_id(&c, &m)).unwrap();
    let key = DataKey::from_bytes([9; 32]);
    let id = KeyId([3; 16]);
    let wrap = || block_on(wrap_key(&c, &m, &mid, "secret", id, &key)).unwrap();
    let (a, b) = (wrap(), wrap());
    assert_ne!(a.nonce, b.nonce);
    assert_ne!(a.body, b.body);
    for w in [a, b] {
        assert_eq!(
            block_on(unwrap_key(&c, &m, &mid, "secret", &w)).unwrap(),
            key
        );
    }
}

// Finding 10: a marker that names the new master key must open with it.

#[test]
fn rotation_refuses_a_marker_that_claims_the_new_key_but_does_not_open() {
    let c = RustCipher::counter(33);
    let s = base();
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    let marker = raw(&s, "secret/.sensitive").unwrap();
    let Marker::Keyed(mut w) = seal::parse_marker(&marker) else {
        panic!("no key");
    };
    // Wrapped by master 1, but its master field names master 2.
    w.master = block_on(master_id(&c, &master(2))).unwrap();
    let forged = seal::format_marker(&w);
    assert_eq!(
        block_on(rewrap_marker(&c, "secret", &forged, &master(1), &master(2))),
        Err(EncryptionError::WrongMasterKey)
    );
}

// Finding 8: a copy with Windows line endings still opens.

#[test]
fn encrypted_file_with_crlf_line_endings_decrypts() {
    let s = base();
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("write");
    let crlf = raw(&s, "secret/a.md").unwrap().replace('\n', "\r\n");
    let h = head(&s);
    block_on(
        s.inner()
            .commit(&h, &[put("secret/a.md", &crlf)], "checked out on Windows"),
    )
    .unwrap();
    assert_eq!(read(&s, "secret/a.md").unwrap(), Some(note(SECRET_TEXT)));
}

// Second review of slice 8: a listed folder whose marker is empty while
// encrypted files already sit below it (a marker blanked in git) never
// gets a new key, which would leave the old files unreadable.

/// A store listing `secret`, its marker emptied after two encrypted
/// writes, one of them in a folder below.
fn emptied() -> Enc {
    let s = base();
    write(&s, "secret/a.md", &note(SECRET_TEXT)).expect("first write");
    write(&s, "secret/deep/b.md", &note(OTHER_TEXT)).expect("deeper write");
    let h = head(&s);
    block_on(
        s.inner()
            .commit(&h, &[put("secret/.sensitive", "")], "marker blanked in git"),
    )
    .unwrap();
    s
}

#[test]
fn emptied_marker_with_encrypted_files_below_refuses_writes() {
    let s = emptied();
    let before = s.inner().commit_count();
    for path in ["secret/c.md", "secret/deep/c.md", "secret/new/c.md"] {
        refused_by(
            write(&s, path, &note(SECRET_TEXT)),
            EncryptionError::MarkerEmptied,
        );
        assert_eq!(raw(&s, path), None, "{path}");
    }
    let moved = block_on(writes::move_note(
        &s,
        &ctx(),
        MoveRequest {
            from: "plain/readme-note.md",
            to: "secret/moved.md",
        },
    ));
    refused_by(moved, EncryptionError::MarkerEmptied);
    assert_eq!(s.inner().commit_count(), before, "nothing committed");
    assert_eq!(raw(&s, "secret/.sensitive").as_deref(), Some(""));
    // Only a deeper encrypted file left: refused as well.
    let t = wrap(
        copy_of(&s, &["secret/.sensitive", "secret/deep/b.md"]),
        confirmed(master(1)),
    );
    refused_by(
        write(&t, "secret/c.md", &note(SECRET_TEXT)),
        EncryptionError::MarkerEmptied,
    );
    assert_eq!(raw(&t, "secret/.sensitive").as_deref(), Some(""));
    // A file that only starts like an encrypted file is refused too.
    let u = wrap(
        memory(&[
            ("secret/.sensitive", ""),
            ("secret/broken.md", "kb-sealed 1 00\nnot base64\n"),
        ]),
        confirmed(master(1)),
    );
    refused_by(
        write(&u, "secret/c.md", &note(SECRET_TEXT)),
        EncryptionError::MarkerEmptied,
    );
    let msg = EncryptionError::MarkerEmptied.to_string();
    assert!(msg.contains("git history"), "{msg}");
}

#[test]
fn empty_marker_over_plain_files_gets_its_first_key() {
    // Plain notes from before the folder was listed, a nested folder, and
    // a file that is not a note: none is an encrypted file.
    let s = wrap(
        memory(&[
            ("secret/.sensitive", ""),
            ("secret/old.md", &note(SECRET_TEXT)),
            ("secret/sub/older.md", "# Older\n"),
            ("secret/sub/picture.png", "not a note"),
        ]),
        confirmed(master(1)),
    );
    write(&s, "secret/new.md", &note(OTHER_TEXT)).expect("first key");
    assert!(matches!(
        seal::parse_marker(&raw(&s, "secret/.sensitive").unwrap()),
        Marker::Keyed(_)
    ));
    assert_eq!(read(&s, "secret/old.md").unwrap(), Some(note(SECRET_TEXT)));
    assert_eq!(read(&s, "secret/new.md").unwrap(), Some(note(OTHER_TEXT)));
}

#[test]
fn empty_marker_check_stops_at_its_limit() {
    // One listing and SCAN_LIMIT notes: one look more than the limit.
    let names: Vec<String> = (0..SCAN_LIMIT)
        .map(|n| format!("secret/n{n:02}.md"))
        .collect();
    let mut files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "# Plain\n")).collect();
    files.push(("secret/.sensitive", ""));
    let s = wrap(memory(&files), confirmed(master(1)));
    let before = s.inner().commit_count();
    refused_by(
        write(&s, "secret/new.md", &note(SECRET_TEXT)),
        EncryptionError::ScanLimit,
    );
    assert_eq!(s.inner().commit_count(), before, "nothing committed");
    assert_eq!(raw(&s, "secret/.sensitive").as_deref(), Some(""));
    // One note fewer fits.
    let t = wrap(
        copy_of(&s, &files[1..].iter().map(|(p, _)| *p).collect::<Vec<_>>()),
        confirmed(master(1)),
    );
    write(&t, "secret/new.md", &note(SECRET_TEXT)).expect("within the limit");
    let msg = EncryptionError::ScanLimit.to_string();
    assert!(msg.contains(".sensitive"), "{msg}");
}

// Merge of main (slices 3c and 7) into slice 8.

/// kb_write through the tools as the person sample-user, with write scope.
fn tool_write(s: &Enc, path: &str, content: &str) -> Result<serde_json::Value, String> {
    let caller = Caller::new("sample-user", Scope::Write, "c", "s").unwrap();
    let info = ServerInfo {
        build: "test".to_owned(),
        credential: None,
        find_plan: Default::default(),
        today: Some("2026-12-14".to_owned()),
    };
    let args = json!({ "path": path, "content": content, "reason": "merge test" });
    block_on(dispatch(s, &info, &caller, "kb_write", &args)).map_err(|f| f.error.to_string())
}

#[test]
fn encrypted_writes_still_refuse_while_org_rules_are_unreadable() {
    const PRIVATE: &str = "users/sample-user/personal/diary.md";
    const ORG_UNREADABLE: &str = "the organization rules cannot be read, so writes are refused";
    let seed = [("users/sample-user/personal/.sensitive", "")];
    // rules/org.md a link, and rules/org.md a file that only looks
    // encrypted, which the encrypting store cannot read.
    let link = wrap(memory(&seed), confirmed(master(1)));
    link.inner().add_link("rules/org.md");
    let broken = wrap(
        memory(&[seed[0], ("rules/org.md", "kb-sealed 1 00\nnot base64\n")]),
        confirmed(master(1)),
    );
    for s in [&link, &broken] {
        let before = s.inner().commit_count();
        let got = tool_write(s, PRIVATE, &note(SECRET_TEXT));
        assert_eq!(got.unwrap_err(), ORG_UNREADABLE);
        assert_eq!(s.inner().commit_count(), before, "nothing committed");
        assert_eq!(
            raw(s, "users/sample-user/personal/.sensitive").as_deref(),
            Some("")
        );
    }
    // Readable organization rules: the same write goes out, encrypted.
    let ok = wrap(
        memory(&[seed[0], ("rules/org.md", "# Organization\n")]),
        confirmed(master(1)),
    );
    tool_write(&ok, PRIVATE, &note(SECRET_TEXT)).expect("write");
    assert!(matches!(
        seal::parse_file(&raw(&ok, PRIVATE).unwrap()),
        FileForm::Sealed(_)
    ));
}

#[test]
fn example_notes_empty_personal_marker_stays_plain() {
    // The example's personal/.sensitive is empty and the folder is not
    // listed: it only marks personal data, writes stay plain.
    const MARKER: &str =
        include_str!("../../../example-notes/users/sample-user/personal/.sensitive");
    const NOTE: &str =
        include_str!("../../../example-notes/users/sample-user/personal/notes-to-self.md");
    assert_eq!(seal::parse_marker(MARKER), Marker::Empty);
    let s = wrap_listed(
        memory(&[
            ("users/sample-user/personal/.sensitive", MARKER),
            ("users/sample-user/personal/notes-to-self.md", NOTE),
        ]),
        confirmed(master(1)),
        "secret",
    );
    assert_eq!(
        read(&s, "users/sample-user/personal/notes-to-self.md")
            .unwrap()
            .as_deref(),
        Some(NOTE)
    );
    let path = "users/sample-user/personal/new.md";
    write(&s, path, &note(OTHER_TEXT)).expect("plain write");
    assert_eq!(raw(&s, path), Some(note(OTHER_TEXT)));
    assert_eq!(
        raw(&s, "users/sample-user/personal/.sensitive").as_deref(),
        Some(MARKER)
    );
}

#[test]
fn links_below_an_empty_marker_do_not_block_its_first_key() {
    let s = wrap(
        memory(&[("secret/.sensitive", ""), ("secret/old.md", "# Old\n")]),
        confirmed(master(1)),
    );
    s.inner().add_link("secret/link.md");
    write(&s, "secret/new.md", &note(SECRET_TEXT)).expect("first key");
    assert!(matches!(
        seal::parse_marker(&raw(&s, "secret/.sensitive").unwrap()),
        Marker::Keyed(_)
    ));
}

// Version 0.2 slice A: kb_outline and kb_read with a section see the
// plaintext; kb_replace_section stores only ciphertext.

#[test]
fn outline_section_and_replace_section_work_on_encrypted_files() {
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
        find_plan: Default::default(),
        today: Some("2026-12-14".to_owned()),
    };
    let path = "users/sample-user/personal/diary.md";
    let call = |name: &str, args: serde_json::Value| block_on(dispatch(&s, &info, &w, name, &args));
    call(
        "kb_write",
        json!({"path": path, "content": note(SECRET_TEXT), "reason": "test"}),
    )
    .expect("write");
    let o = call("kb_outline", json!({"path": path})).expect("outline");
    assert_eq!(
        o["sections"],
        json!([
            {"heading": "# Private", "level": 1, "bytes": note(SECRET_TEXT).len(), "first_line": 1, "last_line": 5},
            {"heading": "## Log", "level": 2, "bytes": format!("## Log\n\n- {SECRET_TEXT}\n").len(), "first_line": 3, "last_line": 5},
        ])
    );
    let r = call("kb_read", json!({"path": path, "section": "## Log"})).expect("read");
    assert_eq!(r["content"], json!(format!("## Log\n\n- {SECRET_TEXT}\n")));
    assert_eq!(r["sha"], o["sha"]);
    let e = call(
        "kb_replace_section",
        json!({"path": path, "heading": "## Log", "text": format!("- {OTHER_TEXT}"), "expect_sha": o["sha"], "reason": "test"}),
    )
    .expect("replace");
    let stored = raw(&s, path).expect("stored");
    assert!(matches!(seal::parse_file(&stored), FileForm::Sealed(_)));
    assert!(!stored.contains(OTHER_TEXT) && !stored.contains("Log"));
    assert_eq!(read(&s, path).unwrap(), Some(note(OTHER_TEXT)));
    let after = call("kb_read", json!({"path": path})).expect("read");
    assert_eq!(after["sha"], e["sha"]);
}

// Version 0.2 slice B: the size limit measures plaintext, not ciphertext.

/// A note of exactly `bytes` bytes of plaintext.
fn plain_of(bytes: usize) -> String {
    let head = "# Private\n\n";
    let mut s = String::from(head);
    s.push_str(&"x".repeat(bytes - head.len() - 1));
    s.push('\n');
    assert_eq!(s.len(), bytes);
    s
}

#[test]
fn size_limit_measures_plaintext_through_the_encrypting_store() {
    let max = crate::limits::DEFAULT.note_max_bytes;
    let s = base();
    write(&s, "secret/at.md", &plain_of(max)).expect("a note at the limit is written");
    let stored = raw(&s, "secret/at.md").expect("stored");
    assert!(
        stored.len() > max,
        "ciphertext is larger than the plaintext"
    );
    assert_eq!(read(&s, "secret/at.md").unwrap(), Some(plain_of(max)));
    let got = write(&s, "secret/over.md", &plain_of(max + 1));
    assert_eq!(
        got.expect_err("one byte above the limit is refused"),
        WriteError::TooLarge {
            new_bytes: max + 1,
            limit: max,
        }
    );
}

#[test]
fn kb_propose_into_an_encrypted_users_folder_stores_only_ciphertext() {
    let s = wrap_listed(
        memory(&[
            ("users/sample-user/.sensitive", ""),
            ("users/sample-user/README.md", "# Me\n"),
        ]),
        confirmed(master(1)),
        "users/sample-user",
    );
    let w = Caller::new("sample-user", Scope::Write, "c", "s").unwrap();
    let info = ServerInfo {
        build: "test".to_owned(),
        credential: None,
        find_plan: Default::default(),
        today: Some("2026-12-14".to_owned()),
    };
    block_on(dispatch(
        &s,
        &info,
        &w,
        "kb_propose",
        &json!({
            "fact": SECRET_TEXT,
            "source": "invented conversation",
            "stated": "2026-12-14",
            "target": "projects/alpha/overview.md",
            "reason": "test",
        }),
    ))
    .expect("propose");
    let path = "users/sample-user/proposals/2026-12.md";
    let stored = raw(&s, path).expect("proposals file");
    assert!(matches!(seal::parse_file(&stored), FileForm::Sealed(_)));
    for t in [SECRET_TEXT, "invented conversation", "projects/alpha"] {
        assert!(!stored.contains(t), "{t}");
    }
    let got = block_on(dispatch(&s, &info, &w, "kb_read", &json!({"path": path}))).expect("read");
    let content = got["content"].as_str().expect("content");
    assert!(content.contains(SECRET_TEXT), "{content}");
}
