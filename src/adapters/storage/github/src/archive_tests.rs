//! Tests of the archive read over the simulated API: the two requests,
//! the redirect host, the token, the gzip frame, the tar reader and the
//! limits. Every value here is invented.

use crate::sim::{self, Sim, TarEntry, build_tar, gzip};
use crate::tests::store;
use crate::transport::{DOWNLOAD_BASE, Method};
use kb_core::guard_suite::block_on;
use kb_core::{ArchiveLimits, ArchivedFile, CommitId, Storage, StorageError};
use serde_json::json;

const WIDE: ArchiveLimits = ArchiveLimits {
    max_packed_bytes: 1 << 30,
    max_unpacked_bytes: 1 << 30,
    max_kept_bytes: 1 << 30,
    max_kept_files: 100_000,
};

fn all(_: &str) -> bool {
    true
}

fn files() -> Vec<(&'static str, &'static str)> {
    vec![
        ("README.md", "# Notes\n"),
        ("projects/alpha/overview.md", "# Alpha\n\nText.\n"),
        ("users/sample-user/notes.md", "# Notes\n"),
    ]
}

fn archive(sim: &Sim, limits: &ArchiveLimits) -> Result<Vec<ArchivedFile>, StorageError> {
    let s = store(sim);
    let at = CommitId::new(sim.head());
    block_on(s.archive(&at, &all, limits))
}

fn paths(files: &[ArchivedFile]) -> Vec<&str> {
    files.iter().map(|f| f.path.as_str()).collect()
}

#[test]
fn archive_reads_every_file_in_two_requests() {
    let sim = Sim::with_files(&files());
    sim.clear_log();
    let got = archive(&sim, &WIDE).expect("archive");
    assert_eq!(
        paths(&got),
        vec![
            "README.md",
            "projects/alpha/overview.md",
            "users/sample-user/notes.md"
        ]
    );
    assert_eq!(got[1].content, b"# Alpha\n\nText.\n");
    let calls = sim.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].0, Method::Get);
    assert!(
        calls[0].1.ends_with(&format!("/tarball/{}", sim.head())),
        "{calls:?}"
    );
    assert_eq!(sim.downloads().len(), 1);
}

#[test]
fn archive_download_never_carries_the_token() {
    let sim = Sim::with_files(&files());
    archive(&sim, &WIDE).expect("archive");
    for d in sim.downloads() {
        assert!(d.header("authorization").is_none(), "{d:?}");
        assert!(
            d.headers.iter().all(|(_, v)| !v.contains(sim::TOKEN)),
            "{d:?}"
        );
        assert!(d.url.starts_with(DOWNLOAD_BASE));
    }
}

#[test]
fn archive_link_off_the_download_host_is_refused() {
    for link in [
        "https://evil.example.test/a.tar.gz",
        "http://codeload.github.com/x",
        "https://codeload.github.com.evil.test/x",
        "",
    ] {
        let sim = Sim::with_files(&files());
        let link = link.to_owned();
        sim.hook(
            sim::Hook::on(Method::Get, "/tarball/").rewrite(move |mut r| {
                r.headers = vec![("location".to_owned(), link)];
                r
            }),
        );
        let e = archive(&sim, &WIDE).expect_err("refused");
        assert!(matches!(e, StorageError::Adapter { .. }), "{e:?}");
        assert!(sim.downloads().is_empty(), "fetched a link off the host");
    }
}

#[test]
fn archive_of_an_unknown_commit_is_not_found() {
    let sim = Sim::with_files(&files());
    let s = store(&sim);
    let r = block_on(s.archive(&CommitId::new("1".repeat(40)), &all, &WIDE));
    assert_eq!(r.err(), Some(StorageError::NotFound));
    let r = block_on(s.archive(&CommitId::new("../x"), &all, &WIDE));
    assert_eq!(r.err(), Some(StorageError::NotFound));
}

#[test]
fn archive_never_returns_links_or_submodules() {
    let sim = Sim::with_files(&files());
    sim.0.borrow_mut().commit_entries(
        &[
            json!({"path": "notes/link.md", "mode": "120000", "type": "blob", "content": "../README.md"}),
            json!({"path": "notes/sub", "mode": "160000", "type": "commit", "sha": "1".repeat(40)}),
        ],
        "links",
    );
    let got = archive(&sim, &WIDE).expect("archive");
    assert!(
        !paths(&got).iter().any(|p| p.starts_with("notes/")),
        "{:?}",
        paths(&got)
    );
}

#[test]
fn archive_keeps_only_what_keep_accepts() {
    let sim = Sim::with_files(&files());
    let s = store(&sim);
    let at = CommitId::new(sim.head());
    let got = block_on(s.archive(&at, &|p| p.starts_with("projects/"), &WIDE)).expect("archive");
    assert_eq!(paths(&got), vec!["projects/alpha/overview.md"]);
}

#[test]
fn archive_reads_long_paths_from_the_ustar_prefix() {
    let deep = format!("projects/{}/{}.md", "f".repeat(90), "n".repeat(60));
    let sim = Sim::with_files(&[(deep.as_str(), "# Deep\n")]);
    let got = archive(&sim, &WIDE).expect("archive");
    assert_eq!(paths(&got), vec![deep.as_str()]);
}

#[test]
fn archive_reads_paths_from_pax_headers() {
    let sim = Sim::with_files(&files());
    sim.0.borrow_mut().pax_all = true;
    let got = archive(&sim, &WIDE).expect("archive");
    assert_eq!(
        paths(&got),
        vec![
            "README.md",
            "projects/alpha/overview.md",
            "users/sample-user/notes.md"
        ]
    );
}

#[test]
fn archive_refuses_past_the_packed_limit() {
    let sim = Sim::with_files(&files());
    // A transport that hands back a whole body past the cap: the store's
    // own length check must refuse it.
    sim.0.borrow_mut().download_answer = Some((200, gzip(&one_file_tar())));
    let tight = ArchiveLimits {
        max_packed_bytes: 40,
        ..WIDE
    };
    assert_eq!(archive(&sim, &tight).err(), Some(StorageError::OverBudget));
}

#[test]
fn archive_refuses_past_the_unpacked_limit() {
    let big = "x".repeat(200_000);
    let sim = Sim::with_files(&[("notes/big.md", big.as_str())]);
    let tight = ArchiveLimits {
        max_unpacked_bytes: 100_000,
        ..WIDE
    };
    // The packed archive is small: only the unpacked count can refuse it.
    assert_eq!(archive(&sim, &tight).err(), Some(StorageError::OverBudget));
}

#[test]
fn archive_refuses_past_the_kept_limits() {
    let sim = Sim::with_files(&files());
    let few = ArchiveLimits {
        max_kept_files: 2,
        ..WIDE
    };
    assert_eq!(archive(&sim, &few).err(), Some(StorageError::OverBudget));
    let small = ArchiveLimits {
        max_kept_bytes: 10,
        ..WIDE
    };
    assert_eq!(archive(&sim, &small).err(), Some(StorageError::OverBudget));
}

fn answered(body: Vec<u8>) -> Result<Vec<ArchivedFile>, StorageError> {
    let sim = Sim::with_files(&files());
    sim.0.borrow_mut().download_answer = Some((200, body));
    archive(&sim, &WIDE)
}

fn one_file_tar() -> Vec<u8> {
    let entries: Vec<TarEntry> = vec![("a.md".to_owned(), b'0', b"# A\n".to_vec(), String::new())];
    build_tar("o-r-1234567", &"1".repeat(40), &entries, false)
}

#[test]
fn archive_refuses_a_damaged_gzip_stream() {
    let good = gzip(&one_file_tar());
    assert_eq!(paths(&answered(good.clone()).expect("good")), vec!["a.md"]);
    let n = good.len();
    // A wrong CRC-32.
    let mut crc = good.clone();
    crc[n - 8] ^= 1;
    assert!(matches!(answered(crc), Err(StorageError::Adapter { .. })));
    // A wrong length.
    let mut len = good.clone();
    len[n - 4] ^= 1;
    assert!(matches!(answered(len), Err(StorageError::Adapter { .. })));
    // Cut short.
    assert!(matches!(
        answered(good[..n - 12].to_vec()),
        Err(StorageError::Adapter { .. })
    ));
    // Not gzip.
    assert!(matches!(
        answered(one_file_tar()),
        Err(StorageError::Adapter { .. })
    ));
}

#[test]
fn archive_refuses_a_damaged_tar_file() {
    let mut tar = one_file_tar();
    // The checksum of the file's header (the second header, after the
    // global header and its one block of records, then the top folder).
    tar[512 * 3 + 148] = b'7';
    assert!(matches!(
        answered(gzip(&tar)),
        Err(StorageError::Adapter { .. })
    ));
    // No end blocks.
    let tar = one_file_tar();
    let cut = tar[..tar.len() - 1024].to_vec();
    assert!(matches!(
        answered(gzip(&cut)),
        Err(StorageError::Adapter { .. })
    ));
}

#[test]
fn archive_never_returns_a_path_outside_the_tree() {
    let entries: Vec<TarEntry> = vec![
        (
            "../escape.md".to_owned(),
            b'0',
            b"x".to_vec(),
            String::new(),
        ),
        (
            "a/../../b.md".to_owned(),
            b'0',
            b"x".to_vec(),
            String::new(),
        ),
        ("ok.md".to_owned(), b'0', b"x".to_vec(), String::new()),
    ];
    let tar = build_tar("o-r-1234567", &"1".repeat(40), &entries, false);
    assert_eq!(
        paths(&answered(gzip(&tar)).expect("archive")),
        vec!["ok.md"]
    );
}

#[test]
fn archive_download_failure_is_an_error() {
    let sim = Sim::with_files(&files());
    sim.0.borrow_mut().download_answer = Some((404, Vec::new()));
    assert!(matches!(
        archive(&sim, &WIDE),
        Err(StorageError::Adapter {
            status: Some(404),
            ..
        })
    ));
}

#[test]
fn debug_of_archived_file_hides_content() {
    let f = ArchivedFile {
        path: "a.md".to_owned(),
        content: b"distinctive 77aa".to_vec(),
    };
    assert!(!format!("{f:?}").contains("distinctive"));
}

/// Bytes that deflate barely shrinks, from a fixed seed.
fn noise(n: usize) -> String {
    let alphabet = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789+/";
    let mut x: u64 = 0x5e2_1234_5678;
    (0..n)
        .map(|_| {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            char::from(alphabet[(x >> 58) as usize])
        })
        .collect()
}

const CAP: u64 = 50_000;

fn big_sim() -> Sim {
    let big = noise(200_000);
    Sim::with_files(&[("notes/big.md", big.as_str())])
}

#[test]
fn archive_download_stops_reading_at_the_cap() {
    let sim = big_sim();
    let tight = ArchiveLimits {
        max_packed_bytes: CAP,
        ..WIDE
    };
    assert_eq!(archive(&sim, &tight).err(), Some(StorageError::OverBudget));
    assert_eq!(sim.downloads()[0].max_bytes, CAP);
    let read = sim.0.borrow().download_read;
    assert!(read as u64 <= CAP, "read {read} bytes past a cap of {CAP}");
}

#[test]
fn archive_download_refuses_a_large_content_length() {
    let sim = big_sim();
    sim.0.borrow_mut().send_length = true;
    sim.0.borrow_mut().download_read = usize::MAX;
    let tight = ArchiveLimits {
        max_packed_bytes: CAP,
        ..WIDE
    };
    assert_eq!(archive(&sim, &tight).err(), Some(StorageError::OverBudget));
    let read = sim.0.borrow().download_read;
    assert_eq!(read, usize::MAX, "the body was read: {read} bytes");
}

#[test]
fn capped_body_refuses_past_its_cap() {
    use crate::transport::{CappedBody, OverCap};
    assert_eq!(CappedBody::new(10, Some("11")).err(), Some(OverCap));
    assert!(CappedBody::new(10, Some("10")).is_ok());
    assert!(CappedBody::new(10, None).is_ok());
    let mut b = CappedBody::new(10, None).expect("body");
    assert_eq!(b.push(b"123456"), Ok(()));
    assert_eq!(b.push(b"7890"), Ok(()));
    assert_eq!(b.push(b"x"), Err(OverCap));
    assert!(b.len() <= 10, "{}", b.len());
    let mut b = CappedBody::new(10, None).expect("body");
    assert_eq!(b.push(&[0u8; 11]), Err(OverCap));
    assert!(b.len() <= 10, "{}", b.len());
}

#[test]
fn download_headers_drop_authorization() {
    use crate::transport::download_headers;
    let given = vec![
        ("User-Agent".to_owned(), "kb".to_owned()),
        ("Authorization".to_owned(), "Bearer t-5e2".to_owned()),
        ("AUTHORIZATION".to_owned(), "token t-5e2".to_owned()),
    ];
    assert_eq!(
        download_headers(&given),
        vec![("User-Agent".to_owned(), "kb".to_owned())]
    );
}

/// A tar file with the global header and the top folder, then `rest`
/// (already blocks), then the end blocks.
fn raw_tar(top: &str, rest: &[u8], end: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let global = sim::pax_record("comment", &"1".repeat(40));
    out.extend_from_slice(&sim::tar_header(
        "pax_global_header",
        "",
        global.len(),
        b'g',
        "",
    ));
    sim::tar_body(&mut out, global.as_bytes());
    out.extend_from_slice(&sim::tar_header(&format!("{top}/"), "", 0, b'5', ""));
    out.extend_from_slice(rest);
    if end {
        out.extend(std::iter::repeat_n(0u8, 1024));
    }
    out
}

/// A file entry whose path comes from a meta entry of `kind` (`x` or `L`).
fn named_by(kind: u8, full: &str, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let meta = if kind == b'x' {
        sim::pax_record("path", full)
    } else {
        format!("{full}\0")
    };
    out.extend_from_slice(&sim::tar_header("././@LongLink", "", meta.len(), kind, ""));
    sim::tar_body(&mut out, meta.as_bytes());
    out.extend_from_slice(&sim::tar_header("short-name", "", content.len(), b'0', ""));
    sim::tar_body(&mut out, content);
    out
}

#[test]
fn archive_reads_gnu_long_names() {
    let long = format!("o-r-1234567/projects/{}/n.md", "g".repeat(120));
    let tar = raw_tar("o-r-1234567", &named_by(b'L', &long, b"# G\n"), true);
    let got = answered(gzip(&tar)).expect("archive");
    assert_eq!(paths(&got), vec![&long["o-r-1234567/".len()..]]);
    assert_eq!(got[0].content, b"# G\n");
}

#[test]
fn archive_refuses_a_path_under_another_top_folder() {
    for kind in *b"xL" {
        let tar = raw_tar("o-r-1234567", &named_by(kind, "other-top/a.md", b"x"), true);
        let r = answered(gzip(&tar));
        assert!(
            matches!(r, Err(StorageError::Adapter { .. })),
            "{}: {:?}",
            char::from(kind),
            r.map(|f| f.into_iter().map(|f| f.path).collect::<Vec<_>>())
        );
    }
    // The same path under the right top folder is read.
    let tar = raw_tar(
        "o-r-1234567",
        &named_by(b'x', "o-r-1234567/a.md", b"x"),
        true,
    );
    assert_eq!(paths(&answered(gzip(&tar)).expect("archive")), vec!["a.md"]);
}

#[test]
fn archive_refuses_an_oversized_meta_entry() {
    for kind in *b"xL" {
        let long = format!("o-r-1234567/{}.md", "m".repeat(70 * 1024));
        let tar = raw_tar("o-r-1234567", &named_by(kind, &long, b"x"), true);
        let r = answered(gzip(&tar));
        assert!(
            matches!(r, Err(StorageError::Adapter { .. })),
            "{}: {:?}",
            char::from(kind),
            r.map(|f| f.len())
        );
    }
}

#[test]
fn archive_refuses_a_tar_without_end_blocks() {
    let entries: Vec<TarEntry> = vec![("a.md".to_owned(), b'0', b"# A\n".to_vec(), String::new())];
    let tar = build_tar("o-r-1234567", &"1".repeat(40), &entries, false);
    let cut = tar[..tar.len() - 1024].to_vec();
    assert!(matches!(
        answered(gzip(&cut)),
        Err(StorageError::Adapter { .. })
    ));
}
