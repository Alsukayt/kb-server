//! Optional encryption per folder, as a storage wrapper.
//!
//! [`EncryptingStore`] wraps any [`Storage`] and is itself a `Storage`. The
//! platform puts it around the real store, so every read and every commit
//! of the core passes through it, the one commit function included:
//!
//! - A read of an encrypted file decrypts it before the core sees it. So
//!   kb_read, kb_router, the rules and the four writes all work on plain
//!   text, and the guards of append, edit and write (headings, passages,
//!   line endings, the shrink check) run on plain text.
//! - A commit encrypts every `Put` into an encrypted folder before it
//!   reaches the storage. Plain text never reaches the storage for a path
//!   inside an encrypted folder.
//!
//! What it refuses, each with a fixed [`EncryptionError`]:
//!
//! - Any encrypted write while the owner has not confirmed a backup of the
//!   master key ([`Backup`]). Reads are not affected.
//! - Content that is already an encrypted file: the client sends plain
//!   text, the server encrypts it for its path.
//! - A commit that deletes a file inside an encrypted folder and puts a
//!   file outside every encrypted folder: a move out of an encrypted folder.
//! - A change to a marker file through the core.
//! - A marker it cannot read, and a marker the master key does not open. It
//!   never replaces such a marker with a new key, because that would lose
//!   the files encrypted under the old one.
//! - Any write into a listed folder whose marker is missing: a deleted
//!   marker never turns writes plain.
//! - Any write into a listed folder whose marker is empty while an
//!   encrypted file below it has no key on its path: an emptied marker
//!   never gets a new key that would orphan the old files. Before a first
//!   key the server looks below the folder at most [`SCAN_LIMIT`] times
//!   and refuses beyond that.
//! - Any write into a folder that is not listed but whose marker holds a
//!   key: it is never written plain and never given a new key.
//!
//! Marking: encryption is opted in. A folder is encrypted when it, or a
//! folder above it, is listed in the setting KB_ENCRYPTED_FOLDERS
//! ([`EncryptedFolders`]); the listed folder holds the marker file
//! `.sensitive` (see [`crate::seal`]), whose data key encrypts every new
//! file below it. A marker nested inside a listed folder adds nothing for
//! writes. An empty marker in a folder that is not listed only allows
//! personal data there (check 7 of kb-checks): writes stay plain. Reads
//! look for the key named in the file's header among every marker on the
//! path, listed or not, so a folder taken off the list stays readable.
//!
//! Commit messages: the reason a client gives is withheld for any commit
//! that touches an encrypted folder ([`WITHHELD_REASON`]); the action line
//! with its paths, the client and the session stay. Paths are not secret
//! by design.
//!
//! Blob shas: for an encrypted file, the sha the core sees, returns and
//! takes as `expect_sha` is the git blob sha of the decrypted text, not of
//! the ciphertext in the repository. It changes whenever the text changes,
//! so the stale sha guard works as for a plain file, and the guard suite
//! runs unchanged on an encrypted folder. A plain file in an encrypted
//! folder (one written before the folder was marked) is read as it is and
//! encrypted on its next write.

use crate::crypto::{Cipher, CryptoError, DataKey, KEY_BYTES, KeyId, MasterKey, NONCE_BYTES};
use crate::seal::{self, FileForm, Marker, SealedFile, WrappedKey};
use crate::storage::BlobSha;
use crate::storage::{Change, CommitId, Entry, EntryKind, FileAtCommit, Storage, StorageError};
use std::collections::HashMap;
use std::fmt;

/// Why an encrypted read or write was refused. Every text is fixed: no
/// path, no note text and no key material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncryptionError {
    /// The server has no master key.
    KeyMissing,
    /// No backup of the master key has been confirmed.
    BackupNotConfirmed,
    /// The confirmed backup is of another key.
    BackupMismatch,
    /// The master key does not open the folder's data key.
    WrongMasterKey,
    /// No marker on the file's path holds the key named in its header.
    KeyNotFound,
    /// The file does not decrypt at this path.
    Undecryptable,
    /// The file starts like an encrypted file but is not one.
    FileUnreadable,
    /// A marker holds text this version does not read.
    MarkerUnreadable,
    /// The content of a write is already an encrypted file.
    SealedContent,
    /// A move out of an encrypted folder into a plain one.
    MoveOut,
    /// A change to a marker file.
    MarkerPath,
    /// The cipher failed.
    Cipher,
    /// A folder listed in KB_ENCRYPTED_FOLDERS has no marker file.
    MarkerMissing,
    /// A folder whose marker holds a key is not listed in
    /// KB_ENCRYPTED_FOLDERS.
    NotListed,
    /// A listed folder's marker is empty but encrypted files already sit
    /// below it: a new key would leave them unreadable.
    MarkerEmptied,
    /// A listed folder's marker is empty and the folder holds more than
    /// [`SCAN_LIMIT`] files and folders to look at before its first key.
    ScanLimit,
}

/// How many folder listings and file reads the server spends, at most,
/// looking for encrypted files below a listed folder whose marker is
/// empty, before it makes the folder's first key. An invented value: with
/// a write of about 20 requests, the first write stays within two thirds
/// of the free plan's 50 requests.
pub const SCAN_LIMIT: usize = 12;

/// The reason recorded in the commit message of a commit that touches an
/// encrypted folder, in place of the reason the client gave.
pub const WITHHELD_REASON: &str = "withheld (encrypted folder)";

/// Why the KB_ENCRYPTED_FOLDERS setting was refused. A fixed text, never
/// the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoldersError(pub &'static str);

impl fmt::Display for FoldersError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for FoldersError {}

/// The folders the owner listed in the setting KB_ENCRYPTED_FOLDERS.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EncryptedFolders(Vec<String>);

impl EncryptedFolders {
    /// No folder is encrypted.
    pub fn none() -> Self {
        Self::default()
    }

    /// Reads the setting: folder paths from the repository root, separated
    /// by commas, spaces around each ignored. Empty or only spaces: no
    /// folder. Each folder follows the path rule for folders (lowercase a
    /// to z, 0 to 9, hyphen, underscore and dot, no segment starting with a
    /// dot, no folder name ending in .md, no leading, trailing or double
    /// slash). The root cannot be listed, a folder cannot be listed twice,
    /// and no listed folder may sit inside another.
    pub fn parse(text: &str) -> Result<Self, FoldersError> {
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let mut out: Vec<String> = Vec::new();
        for entry in text.split(',') {
            let f = entry.trim();
            if !cfg!(feature = "break_folders_validation") {
                check_folder(f)?;
                for other in &out {
                    if other == f {
                        return Err(FoldersError("names a folder twice"));
                    }
                    if f.starts_with(&format!("{other}/")) || other.starts_with(&format!("{f}/")) {
                        return Err(FoldersError(
                            "names a folder inside another listed folder; list the outer one only",
                        ));
                    }
                }
            }
            out.push(f.to_owned());
        }
        Ok(Self(out))
    }

    /// True when no folder is listed.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The listed folders, in the order given.
    pub fn folders(&self) -> &[String] {
        &self.0
    }

    /// The listed folder that `folder` is, or sits in.
    pub fn listing(&self, folder: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|l| folder == l.as_str() || folder.starts_with(&format!("{l}/")))
            .map(String::as_str)
    }
}

/// One listed folder against the path rule for folders.
fn check_folder(f: &str) -> Result<(), FoldersError> {
    if f.is_empty() {
        return Err(FoldersError(
            "names an empty folder: folder paths are separated by single commas",
        ));
    }
    if f.len() > crate::path::MAX_PATH_BYTES {
        return Err(FoldersError("names a folder longer than 255 bytes"));
    }
    for seg in f.split('/') {
        if seg.is_empty() {
            return Err(FoldersError(
                "must hold folder paths from the repository root, with no leading, trailing or double slash",
            ));
        }
        if seg.starts_with('.') {
            return Err(FoldersError(
                "names a folder with a segment that starts with a dot",
            ));
        }
        let allowed =
            |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.');
        if !seg.chars().all(allowed) {
            return Err(FoldersError(
                "may hold only a to z, 0 to 9, hyphen, underscore, dot, slash and commas",
            ));
        }
        if seg.ends_with(".md") {
            return Err(FoldersError("names a folder ending in .md"));
        }
    }
    Ok(())
}

/// The commit message with the reason replaced by [`WITHHELD_REASON`]. The
/// action line, with its paths, and the client and session lines stay.
fn withhold_reason(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    for line in message.split_inclusive('\n') {
        if line.starts_with("Reason: ") {
            out.push_str("Reason: ");
            out.push_str(WITHHELD_REASON);
            if line.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.push_str(line);
        }
    }
    out
}

impl fmt::Display for EncryptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            EncryptionError::KeyMissing => {
                "encryption is not set up: the server has no master key (KB_MASTER_KEY)"
            }
            EncryptionError::BackupNotConfirmed => {
                "writes into an encrypted folder are refused until the owner confirms a backup of the master key: set KB_MASTER_KEY_BACKUP_SHA256 to the SHA-256 of the backed up key, as docs/SETUP.md says"
            }
            EncryptionError::BackupMismatch => {
                "writes into an encrypted folder are refused: KB_MASTER_KEY_BACKUP_SHA256 is not the SHA-256 of the master key in use; back up the key in use and set the digest of that copy, as docs/SETUP.md says"
            }
            EncryptionError::WrongMasterKey => {
                "the master key does not open this folder's key: it was wrapped by another master key"
            }
            EncryptionError::KeyNotFound => {
                "the file is encrypted with a key that no folder on its path holds; it was moved or its folder marker changed outside the server"
            }
            EncryptionError::Undecryptable => {
                "the file cannot be decrypted at this path; it was moved or changed outside the server"
            }
            EncryptionError::FileUnreadable => {
                "the file starts like an encrypted file but is not in a format this server reads"
            }
            EncryptionError::MarkerUnreadable => {
                "a .sensitive marker on this path holds text this server does not read; encrypted reads and writes there are refused"
            }
            EncryptionError::SealedContent => {
                "the content is an encrypted file; send the plain text and the server encrypts it"
            }
            EncryptionError::MoveOut => {
                "a file in an encrypted folder cannot be moved to a folder that is not encrypted"
            }
            EncryptionError::MarkerPath => {
                "a .sensitive marker is changed in git, not through the server"
            }
            EncryptionError::Cipher => "the encryption library failed",
            EncryptionError::MarkerMissing => {
                "this folder is listed in KB_ENCRYPTED_FOLDERS but its .sensitive marker is missing; writes are refused until the marker is restored in git"
            }
            EncryptionError::NotListed => {
                "this folder's .sensitive marker holds an encryption key but the folder is not listed in KB_ENCRYPTED_FOLDERS; writes are refused until it is listed"
            }
            EncryptionError::MarkerEmptied => {
                "this encrypted folder's .sensitive marker is empty but encrypted files already sit below it, and a new key would leave them unreadable; writes are refused until the marker's key is restored from git history"
            }
            EncryptionError::ScanLimit => {
                "this encrypted folder's .sensitive marker is empty and the folder holds more files than the server checks for encrypted ones before it makes the folder's first key; writes are refused. Make the first encrypted write while the folder holds few files"
            }
        })
    }
}

impl std::error::Error for EncryptionError {}

impl From<EncryptionError> for StorageError {
    fn from(e: EncryptionError) -> Self {
        StorageError::Encryption(e)
    }
}

/// Whether the owner confirmed a backup of the master key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backup {
    /// The configured digest is the SHA-256 of the master key's text.
    Confirmed,
    /// No digest is configured.
    NotSet,
    /// A digest is configured, of another key.
    Mismatch,
}

/// What kb_status may say about encryption. Never key material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncryptionStatus {
    /// True when the server has a master key.
    pub master_key_set: bool,
    /// The backup confirmation.
    pub backup: Backup,
}

/// The master key and the state of its backup.
pub struct KeyState {
    master: Option<MasterKey>,
    id: [u8; 8],
    backup: Backup,
}

impl fmt::Debug for KeyState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyState")
            .field("master", &self.master)
            .field("backup", &self.backup)
            .finish()
    }
}

/// The id of a master key written in markers: the first 8 bytes of the
/// SHA-256 of a fixed label and the key. It tells which master key wrapped
/// a data key, and reveals nothing about the key.
pub async fn master_id<C: Cipher>(cipher: &C, master: &MasterKey) -> Result<[u8; 8], CryptoError> {
    let mut data = b"kb-template master key id\0".to_vec();
    data.extend_from_slice(master.expose());
    let d = cipher.sha256(&data).await?;
    let mut id = [0u8; 8];
    id.copy_from_slice(&d[..8]);
    Ok(id)
}

/// The backup digest of a master key: the lowercase hex SHA-256 of its
/// text form, exactly as the owner stores and backs it up.
pub async fn backup_digest<C: Cipher>(
    cipher: &C,
    master: &MasterKey,
) -> Result<String, CryptoError> {
    let d = cipher.sha256(master.to_text().as_bytes()).await?;
    Ok(crate::crypto::hex(&d))
}

impl KeyState {
    /// The state from the master key and the backup digest the owner
    /// configured (64 lowercase hex digits, or `None`).
    ///
    /// The digest confirms the backup: the owner computes it from the
    /// backed up copy of the key, never from the server, and the server
    /// only compares. A wrong or missing digest refuses every encrypted
    /// write, never a read.
    pub async fn new<C: Cipher>(
        cipher: &C,
        master: Option<MasterKey>,
        backup_sha256: Option<&str>,
    ) -> Result<Self, CryptoError> {
        let Some(m) = master else {
            return Ok(Self {
                master: None,
                id: [0; 8],
                backup: Backup::NotSet,
            });
        };
        let id = master_id(cipher, &m).await?;
        let backup = match backup_sha256.map(str::trim) {
            None | Some("") => Backup::NotSet,
            Some(_) if cfg!(feature = "break_backup_digest_compare") => Backup::Confirmed,
            Some(d) => {
                let want = backup_digest(cipher, &m).await?;
                let same = d.len() == want.len()
                    && d.bytes()
                        .zip(want.bytes())
                        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                        == 0;
                if same {
                    Backup::Confirmed
                } else {
                    Backup::Mismatch
                }
            }
        };
        Ok(Self {
            master: Some(m),
            id,
            backup,
        })
    }

    /// What kb_status may say.
    pub fn status(&self) -> EncryptionStatus {
        EncryptionStatus {
            master_key_set: self.master.is_some(),
            backup: self.backup,
        }
    }

    fn master(&self) -> Result<&MasterKey, EncryptionError> {
        self.master.as_ref().ok_or(EncryptionError::KeyMissing)
    }

    fn may_write(&self) -> Result<&MasterKey, EncryptionError> {
        let m = self.master()?;
        if cfg!(feature = "break_backup_required") {
            return Ok(m);
        }
        match self.backup {
            Backup::Confirmed => Ok(m),
            Backup::NotSet => Err(EncryptionError::BackupNotConfirmed),
            Backup::Mismatch => Err(EncryptionError::BackupMismatch),
        }
    }
}

/// Unwraps a folder's data key with the master key.
pub async fn unwrap_key<C: Cipher>(
    cipher: &C,
    master: &MasterKey,
    master_id: &[u8; 8],
    folder: &str,
    w: &WrappedKey,
) -> Result<DataKey, EncryptionError> {
    if &w.master != master_id {
        return Err(EncryptionError::WrongMasterKey);
    }
    let raw = cipher
        .open(
            master.expose(),
            &w.nonce,
            &seal::key_aad(folder, &w.key),
            &w.body,
        )
        .await
        .map_err(|e| match e {
            CryptoError::Authentication => EncryptionError::WrongMasterKey,
            CryptoError::Platform(_) => EncryptionError::Cipher,
        })?;
    let bytes: [u8; KEY_BYTES] = raw
        .try_into()
        .map_err(|_| EncryptionError::WrongMasterKey)?;
    Ok(DataKey::from_bytes(bytes))
}

/// Wraps a folder's data key with the master key, under a new nonce.
pub async fn wrap_key<C: Cipher>(
    cipher: &C,
    master: &MasterKey,
    master_id: &[u8; 8],
    folder: &str,
    id: KeyId,
    key: &DataKey,
) -> Result<WrappedKey, EncryptionError> {
    let mut nonce = [0u8; NONCE_BYTES];
    if !cfg!(feature = "break_wrap_fixed_nonce") {
        cipher
            .fill_random(&mut nonce)
            .map_err(|_| EncryptionError::Cipher)?;
    }
    let body = cipher
        .seal(
            master.expose(),
            &nonce,
            &seal::key_aad(folder, &id),
            key.expose(),
        )
        .await
        .map_err(|_| EncryptionError::Cipher)?;
    Ok(WrappedKey {
        key: id,
        master: *master_id,
        nonce,
        body,
    })
}

/// Encrypts a file's text for `path` with `key`. The result is the whole
/// text of the encrypted file.
pub async fn seal_text<C: Cipher>(
    cipher: &C,
    path: &str,
    id: KeyId,
    key: &DataKey,
    plain: &str,
) -> Result<String, EncryptionError> {
    // A new random nonce for every seal: one key encrypts many files and
    // every version of each, and AES-GCM must never see a nonce twice.
    let mut nonce = [0u8; NONCE_BYTES];
    if !cfg!(feature = "break_seal_fixed_nonce") {
        cipher
            .fill_random(&mut nonce)
            .map_err(|_| EncryptionError::Cipher)?;
    }
    let body = cipher
        .seal(
            key.expose(),
            &nonce,
            &seal::file_aad(path, &id),
            plain.as_bytes(),
        )
        .await
        .map_err(|_| EncryptionError::Cipher)?;
    Ok(seal::format_file(&SealedFile {
        key: id,
        nonce,
        body,
    }))
}

/// Decrypts an encrypted file read at `path`.
pub async fn open_text<C: Cipher>(
    cipher: &C,
    path: &str,
    key: &DataKey,
    f: &SealedFile,
) -> Result<String, EncryptionError> {
    let raw = cipher
        .open(
            key.expose(),
            &f.nonce,
            &seal::file_aad(path, &f.key),
            &f.body,
        )
        .await
        .map_err(|e| match e {
            CryptoError::Authentication => EncryptionError::Undecryptable,
            CryptoError::Platform(_) => EncryptionError::Cipher,
        })?;
    String::from_utf8(raw).map_err(|_| EncryptionError::FileUnreadable)
}

/// The result of rewrapping one marker for a new master key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rewrapped {
    /// The marker has no key: nothing to do.
    Empty,
    /// The marker is already wrapped by the new master key, and it opens.
    AlreadyNew,
    /// The new text of the marker: the same data key, wrapped by the new
    /// master key.
    Changed(String),
}

/// Rewraps the data key in one marker from the old master key to the new
/// one. The data key itself does not change, so no file is re-encrypted.
pub async fn rewrap_marker<C: Cipher>(
    cipher: &C,
    folder: &str,
    text: &str,
    old: &MasterKey,
    new: &MasterKey,
) -> Result<Rewrapped, EncryptionError> {
    let w = match seal::parse_marker(text) {
        Marker::Empty => return Ok(Rewrapped::Empty),
        Marker::Unreadable => return Err(EncryptionError::MarkerUnreadable),
        Marker::Keyed(w) => w,
    };
    let old_id = master_id(cipher, old)
        .await
        .map_err(|_| EncryptionError::Cipher)?;
    let new_id = master_id(cipher, new)
        .await
        .map_err(|_| EncryptionError::Cipher)?;
    if w.master == new_id && old_id != new_id {
        // It names the new key: it must also open with it, or the marker
        // was changed by hand and the rotation would report a key it lost.
        if !cfg!(feature = "break_rotate_already_new_unwrap") {
            unwrap_key(cipher, new, &new_id, folder, &w).await?;
        }
        return Ok(Rewrapped::AlreadyNew);
    }
    let key = unwrap_key(cipher, old, &old_id, folder, &w).await?;
    let (to, to_id) = if cfg!(feature = "break_rotate_new_key") {
        (old, old_id)
    } else {
        (new, new_id)
    };
    let again = wrap_key(cipher, to, &to_id, folder, w.key, &key).await?;
    Ok(Rewrapped::Changed(seal::format_marker(&again)))
}

/// Every marker on a path, outermost first, with its folder.
type PathMarkers = Vec<(String, Marker)>;

/// How a commit treats the changes in one folder.
#[derive(Clone, Debug)]
enum Policy {
    /// No listed folder and no key on the path: stored as given.
    Plain,
    /// Inside a listed folder: encrypted with the data key in the marker of
    /// `folder`, the listed folder.
    Encrypted {
        /// The listed folder.
        folder: String,
        /// Its marker.
        marker: Marker,
        /// The keys held by markers above the listed folder: files below
        /// it sealed with one of these stay readable whatever its marker
        /// holds.
        outer: Vec<KeyId>,
    },
    /// Every change in the folder is refused with this error.
    Refused(EncryptionError),
}

/// The policy for a folder, from the listing and the markers on its path.
///
/// - Inside a listed folder: encrypted under the listed folder's own
///   marker. Its marker missing, or any marker on the path unreadable,
///   refuses. A marker nested inside adds nothing for writes.
/// - Not inside a listed folder: a marker that holds a key refuses (the
///   folder was encrypted and must be listed again, never written plain or
///   newly keyed); an unreadable marker refuses (it may be a damaged key);
///   an empty marker only allows personal data there (check 7): plain.
fn policy(folders: &EncryptedFolders, folder: &str, markers: &PathMarkers) -> Policy {
    let unreadable = markers.iter().any(|(_, m)| matches!(m, Marker::Unreadable))
        && !cfg!(feature = "break_marker_unreadable");
    let Some(listed) = folders.listing(folder) else {
        let keyed = markers.iter().any(|(_, m)| matches!(m, Marker::Keyed(_)));
        if keyed && !cfg!(feature = "break_unlisted_keyed") {
            return Policy::Refused(EncryptionError::NotListed);
        }
        if unreadable {
            return Policy::Refused(EncryptionError::MarkerUnreadable);
        }
        return Policy::Plain;
    };
    if unreadable {
        return Policy::Refused(EncryptionError::MarkerUnreadable);
    }
    let governing = if cfg!(feature = "break_outermost_marker") {
        // Removed guard: the innermost marker at or below the listed
        // folder governs.
        markers.iter().rev().find(|(f, _)| f.len() >= listed.len())
    } else {
        markers.iter().find(|(f, _)| f == listed)
    };
    match governing {
        Some((f, m)) => Policy::Encrypted {
            folder: f.clone(),
            marker: m.clone(),
            outer: markers
                .iter()
                .filter(|(above, _)| above.len() < listed.len())
                .filter_map(|(_, m)| match m {
                    Marker::Keyed(w) => Some(w.key),
                    _ => None,
                })
                .collect(),
        },
        None if cfg!(feature = "break_listed_marker_missing") => Policy::Plain,
        None => Policy::Refused(EncryptionError::MarkerMissing),
    }
}

/// A storage that encrypts and decrypts the files of encrypted folders.
/// See the module documentation.
pub struct EncryptingStore<S, C> {
    inner: S,
    cipher: C,
    keys: KeyState,
    folders: EncryptedFolders,
}

impl<S, C> fmt::Debug for EncryptingStore<S, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncryptingStore")
            .field("keys", &self.keys)
            .field("folders", &self.folders.0.len())
            .finish_non_exhaustive()
    }
}

impl<S: Storage, C: Cipher> EncryptingStore<S, C> {
    /// Wraps `inner`. `folders` are the folders listed in
    /// KB_ENCRYPTED_FOLDERS.
    pub fn new(inner: S, cipher: C, keys: KeyState, folders: EncryptedFolders) -> Self {
        Self {
            inner,
            cipher,
            keys,
            folders,
        }
    }

    /// The wrapped store.
    pub fn inner(&self) -> &S {
        &self.inner
    }

    async fn path_markers(&self, at: &CommitId, folder: &str) -> Result<PathMarkers, StorageError> {
        let mut out = Vec::new();
        for f in seal::ancestors(folder) {
            if let Some(file) = self.inner.read(at, &seal::marker_path(&f)).await? {
                let m = seal::parse_marker(&file.content);
                out.push((f, m));
            }
        }
        Ok(out)
    }

    async fn decrypt(
        &self,
        at: &CommitId,
        path: &str,
        f: &SealedFile,
    ) -> Result<String, StorageError> {
        let master = self.keys.master()?;
        let markers = self.path_markers(at, seal::folder_of(path)).await?;
        let found = markers.iter().find_map(|(folder, m)| match m {
            Marker::Keyed(w) if w.key == f.key => Some((folder, w)),
            _ => None,
        });
        let Some((folder, w)) = found else {
            if markers.iter().any(|(_, m)| matches!(m, Marker::Unreadable)) {
                return Err(EncryptionError::MarkerUnreadable.into());
            }
            return Err(EncryptionError::KeyNotFound.into());
        };
        let key = unwrap_key(&self.cipher, master, &self.keys.id, folder, w).await?;
        Ok(open_text(&self.cipher, path, &key, f).await?)
    }

    /// Refuses a first key for the listed folder `listed`, whose marker is
    /// empty, while a file below it is encrypted with a key that no marker
    /// on its path holds, or only starts like an encrypted file. Such a
    /// marker was emptied in git; a new key would leave those files
    /// unreadable. Markers above `listed` hold `outer`; markers nested
    /// below it are read on the way. Only notes (`.md`) are read. It looks
    /// at most [`SCAN_LIMIT`] times (a listing or a read each) and refuses
    /// beyond that.
    async fn refuse_orphans(
        &self,
        at: &CommitId,
        listed: &str,
        outer: &[KeyId],
    ) -> Result<(), StorageError> {
        if cfg!(feature = "break_marker_emptied") {
            return Ok(());
        }
        let mut looks = 0usize;
        let mut look = || {
            looks += 1;
            if looks > SCAN_LIMIT && !cfg!(feature = "break_marker_scan_limit") {
                return Err(StorageError::from(EncryptionError::ScanLimit));
            }
            Ok(())
        };
        let mut pending: Vec<(String, Vec<KeyId>)> = vec![(listed.to_owned(), outer.to_vec())];
        while let Some((folder, mut keys)) = pending.pop() {
            look()?;
            let entries = self.inner.list(at, &folder).await?;
            let nested = folder != listed
                && entries
                    .iter()
                    .any(|e| e.kind == EntryKind::File && e.name == seal::MARKER);
            if nested {
                look()?;
                if let Some(f) = self.inner.read(at, &seal::marker_path(&folder)).await?
                    && let Marker::Keyed(w) = seal::parse_marker(&f.content)
                {
                    keys.push(w.key);
                }
            }
            for e in &entries {
                let path = format!("{folder}/{}", e.name);
                match e.kind {
                    EntryKind::Folder => pending.push((path, keys.clone())),
                    EntryKind::File if e.name.ends_with(".md") => {
                        look()?;
                        // A link or a submodule is never read through, so a
                        // new key cannot leave it less readable.
                        let f = match self.inner.read(at, &path).await {
                            Ok(Some(f)) => f,
                            Ok(None) | Err(StorageError::NotAFile) => continue,
                            Err(e) => return Err(e),
                        };
                        match seal::parse_file(&f.content) {
                            FileForm::Plain => {}
                            FileForm::Sealed(s) if keys.contains(&s.key) => {}
                            _ => return Err(EncryptionError::MarkerEmptied.into()),
                        }
                    }
                    EntryKind::File => {}
                }
            }
        }
        Ok(())
    }

    /// The data key of the governing marker for a write, creating one for
    /// an empty marker. A new key comes with the marker's new text. An
    /// empty marker gets a key only when no encrypted file below it would
    /// be left without its key ([`Self::refuse_orphans`]).
    async fn write_key(
        &self,
        at: &CommitId,
        folder: &str,
        marker: &Marker,
        outer: &[KeyId],
    ) -> Result<(KeyId, DataKey, Option<String>), StorageError> {
        let master = self.keys.may_write()?;
        let existing = match marker {
            Marker::Unreadable => return Err(EncryptionError::MarkerUnreadable.into()),
            Marker::Keyed(w) => {
                match unwrap_key(&self.cipher, master, &self.keys.id, folder, w).await {
                    Ok(k) => Some((w.key, k)),
                    Err(_) if cfg!(feature = "break_seal_keep_marker") => None,
                    Err(e) => return Err(e.into()),
                }
            }
            Marker::Empty => {
                self.refuse_orphans(at, folder, outer).await?;
                None
            }
        };
        if let Some((id, key)) = existing {
            return Ok((id, key, None));
        }
        let mut id = [0u8; 16];
        let mut bytes = [0u8; KEY_BYTES];
        self.cipher
            .fill_random(&mut id)
            .map_err(|_| EncryptionError::Cipher)?;
        self.cipher
            .fill_random(&mut bytes)
            .map_err(|_| EncryptionError::Cipher)?;
        let (id, key) = (KeyId(id), DataKey::from_bytes(bytes));
        let w = wrap_key(&self.cipher, master, &self.keys.id, folder, id, &key).await?;
        Ok((id, key, Some(seal::format_marker(&w))))
    }
}

impl<S: Storage, C: Cipher> Storage for EncryptingStore<S, C> {
    async fn head(&self) -> Result<CommitId, StorageError> {
        self.inner.head().await
    }

    async fn read(&self, at: &CommitId, path: &str) -> Result<Option<FileAtCommit>, StorageError> {
        let Some(file) = self.inner.read(at, path).await? else {
            return Ok(None);
        };
        match seal::parse_file(&file.content) {
            FileForm::Plain => Ok(Some(file)),
            FileForm::Malformed => Err(EncryptionError::FileUnreadable.into()),
            FileForm::Sealed(f) => {
                let content = self.decrypt(at, path, &f).await?;
                let sha = BlobSha::of(&content);
                Ok(Some(FileAtCommit { content, sha }))
            }
        }
    }

    async fn list(&self, at: &CommitId, folder: &str) -> Result<Vec<Entry>, StorageError> {
        self.inner.list(at, folder).await
    }

    async fn commit(
        &self,
        parent: &CommitId,
        changes: &[Change],
        message: &str,
    ) -> Result<CommitId, StorageError> {
        for c in changes {
            if seal::is_marker_path(c.path()) && !cfg!(feature = "break_marker_path") {
                return Err(EncryptionError::MarkerPath.into());
            }
            if let Change::Put { content, .. } = c
                && seal::looks_sealed(content)
                && !cfg!(feature = "break_sealed_content")
            {
                return Err(EncryptionError::SealedContent.into());
            }
        }
        // The policy of every folder the commit touches, from the listing
        // and the markers at the parent the core read from. A refusal for
        // any change refuses the whole commit, deletes included.
        let mut policies: HashMap<String, Policy> = HashMap::new();
        for c in changes {
            let folder = seal::folder_of(c.path());
            if !policies.contains_key(folder) {
                let markers = self.path_markers(parent, folder).await?;
                let p = policy(&self.folders, folder, &markers);
                if let Policy::Refused(e) = p {
                    return Err(e.into());
                }
                policies.insert(folder.to_owned(), p);
            }
        }
        let encrypted = |p: &str| {
            matches!(
                policies.get(seal::folder_of(p)),
                Some(Policy::Encrypted { .. })
            )
        };
        let deletes_encrypted = changes
            .iter()
            .any(|c| matches!(c, Change::Delete { path } if encrypted(path)));
        let puts_plain = changes
            .iter()
            .any(|c| matches!(c, Change::Put { path, .. } if !encrypted(path)));
        if deletes_encrypted && puts_plain && !cfg!(feature = "break_move_out_plain") {
            return Err(EncryptionError::MoveOut.into());
        }
        // The reason a client gives is stored in plain git history. For a
        // commit that touches an encrypted folder it is withheld; the
        // action line with its paths, the client and the session stay.
        let touches_encrypted = changes.iter().any(|c| encrypted(c.path()));
        let message = if touches_encrypted && !cfg!(feature = "break_reason_withheld") {
            withhold_reason(message)
        } else {
            message.to_owned()
        };

        let mut keys: HashMap<String, (KeyId, DataKey)> = HashMap::new();
        let mut markers: Vec<Change> = Vec::new();
        let mut out: Vec<Change> = Vec::with_capacity(changes.len() + 1);
        for c in changes {
            let Change::Put { path, content } = c else {
                out.push(c.clone());
                continue;
            };
            let Some(Policy::Encrypted {
                folder,
                marker,
                outer,
            }) = policies.get(seal::folder_of(path))
            else {
                out.push(c.clone());
                continue;
            };
            if cfg!(feature = "break_seal_plaintext") {
                out.push(c.clone());
                continue;
            }
            if !keys.contains_key(folder) {
                let (id, key, new_marker) = self.write_key(parent, folder, marker, outer).await?;
                if let Some(text) = new_marker {
                    markers.push(Change::Put {
                        path: seal::marker_path(folder),
                        content: text,
                    });
                }
                keys.insert(folder.clone(), (id, key));
            }
            let Some((id, key)) = keys.get(folder) else {
                return Err(EncryptionError::Cipher.into());
            };
            let sealed = seal_text(&self.cipher, path, *id, key, content).await?;
            out.push(Change::Put {
                path: path.clone(),
                content: sealed,
            });
        }
        out.extend(markers);
        self.inner.commit(parent, &out, &message).await
    }

    /// The inner store's archive, as stored: encrypted files stay
    /// ciphertext. kb_find never searches a folder marked sensitive, so it
    /// needs no decryption here.
    async fn archive(
        &self,
        at: &CommitId,
        keep: &dyn Fn(&str) -> bool,
        limits: &crate::storage::ArchiveLimits,
    ) -> Result<Vec<crate::storage::ArchivedFile>, StorageError> {
        self.inner.archive(at, keep, limits).await
    }

    /// The inner store's commit listing. The messages were made at commit
    /// time, with the reason of an encrypted change already withheld.
    async fn history(
        &self,
        at: &CommitId,
        query: &crate::storage::HistoryQuery<'_>,
    ) -> Result<Vec<crate::storage::CommitInfo>, StorageError> {
        self.inner.history(at, query).await
    }

    fn encryption(&self) -> Option<EncryptionStatus> {
        Some(self.keys.status())
    }
}
