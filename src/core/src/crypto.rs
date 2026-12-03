//! The encryption primitives the core needs, behind one small trait.
//!
//! The core never calls a crypto library itself. It asks a [`Cipher`] for
//! AES-256-GCM with a 96 bit nonce and a 128 bit tag, for SHA-256, and for
//! random bytes. The Cloudflare Worker implements it with the platform's Web
//! Crypto. [`RustCipher`] implements it in pure Rust (the RustCrypto
//! `aes-gcm` and `sha2` crates), for the tests and for tools that run on a
//! computer, such as `kb-keys`.
//!
//! Key types never print their bytes: their `Debug` output gives the length
//! only, and they have no `Display`.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use std::fmt;

/// Reads a master key's base64url. It accepts unused bits set in the last
/// character on purpose: the one text per key rule is the round trip check
/// in [`MasterKey::parse`], a single guard that a test can see removed.
const KEY_TEXT_DECODER: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::RequireNone),
);

/// A key length in bytes: AES-256.
pub const KEY_BYTES: usize = 32;
/// A nonce length in bytes: 96 bits, as AES-GCM recommends.
pub const NONCE_BYTES: usize = 12;
/// The tag length in bytes: 128 bits, appended to the ciphertext.
pub const TAG_BYTES: usize = 16;
/// The prefix of a master key's text form.
pub const MASTER_KEY_PREFIX: &str = "kbmk1_";

/// A failure of the cipher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CryptoError {
    /// Decryption failed: a wrong key, wrong associated data, or a changed
    /// ciphertext. AES-GCM cannot tell these apart.
    Authentication,
    /// The library or the platform failed. A fixed text from the source.
    Platform(&'static str),
}

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CryptoError::Authentication => f.write_str("decryption failed"),
            CryptoError::Platform(what) => write!(f, "the encryption library failed: {what}"),
        }
    }
}

impl std::error::Error for CryptoError {}

/// AES-256-GCM, SHA-256 and random bytes.
///
/// The methods are async without a `Send` bound, as in
/// [`Storage`](crate::storage::Storage), because Web Crypto answers with
/// promises and futures on Cloudflare Workers are not `Send`.
///
/// An implementation never logs a key, a nonce, associated data or a
/// plaintext.
#[allow(async_fn_in_trait)]
pub trait Cipher {
    /// Encrypts `plain` with AES-256-GCM. The result is the ciphertext with
    /// the 16 byte tag appended.
    async fn seal(
        &self,
        key: &[u8; KEY_BYTES],
        nonce: &[u8; NONCE_BYTES],
        aad: &[u8],
        plain: &[u8],
    ) -> Result<Vec<u8>, CryptoError>;

    /// Decrypts and checks a result of [`Cipher::seal`]. Any mismatch of
    /// key, nonce, associated data or bytes is
    /// [`CryptoError::Authentication`].
    async fn open(
        &self,
        key: &[u8; KEY_BYTES],
        nonce: &[u8; NONCE_BYTES],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Vec<u8>, CryptoError>;

    /// The SHA-256 of `data`.
    async fn sha256(&self, data: &[u8]) -> Result<[u8; 32], CryptoError>;

    /// Fills `out` with random bytes from a cryptographic source.
    fn fill_random(&self, out: &mut [u8]) -> Result<(), CryptoError>;
}

fn redacted(f: &mut fmt::Formatter<'_>, name: &str, bytes: &[u8]) -> fmt::Result {
    if cfg!(feature = "break_key_debug") {
        return f.debug_tuple(name).field(&bytes).finish();
    }
    write!(f, "{name}({} bytes)", bytes.len())
}

/// Why a master key's text was refused. Never holds the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyTextError {
    /// The text does not start with [`MASTER_KEY_PREFIX`].
    Prefix,
    /// The rest is not 43 characters of unpadded base64url that decode to
    /// exactly 32 bytes, written the one canonical way.
    Encoding,
}

impl fmt::Display for KeyTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyTextError::Prefix => write!(f, "a master key starts with {MASTER_KEY_PREFIX}"),
            KeyTextError::Encoding => {
                f.write_str("a master key is kbmk1_ followed by 43 base64url characters (32 bytes)")
            }
        }
    }
}

impl std::error::Error for KeyTextError {}

/// The master key: 32 random bytes, held in the platform's secret store.
/// It wraps every folder's data key and never encrypts a note itself.
///
/// Its text form is `kbmk1_` and 43 characters of unpadded base64url. The
/// prefix lets the secret scan of the checks find one pasted into a note.
#[derive(Clone, PartialEq, Eq)]
pub struct MasterKey([u8; KEY_BYTES]);

impl MasterKey {
    /// Reads the text form. Spaces and line breaks around it are ignored.
    pub fn parse(text: &str) -> Result<Self, KeyTextError> {
        let t = text.trim();
        let rest = t
            .strip_prefix(MASTER_KEY_PREFIX)
            .ok_or(KeyTextError::Prefix)?;
        if rest.len() != 43 {
            return Err(KeyTextError::Encoding);
        }
        let bytes = KEY_TEXT_DECODER
            .decode(rest)
            .map_err(|_| KeyTextError::Encoding)?;
        let key: [u8; KEY_BYTES] = bytes.try_into().map_err(|_| KeyTextError::Encoding)?;
        let k = Self(key);
        if k.to_text() != t && !cfg!(feature = "break_master_key_canonical") {
            return Err(KeyTextError::Encoding);
        }
        Ok(k)
    }

    /// Wraps 32 bytes, for example from [`MasterKey::generate`].
    pub fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        Self(bytes)
    }

    /// A new random master key.
    pub fn generate<C: Cipher>(cipher: &C) -> Result<Self, CryptoError> {
        let mut b = [0u8; KEY_BYTES];
        cipher.fill_random(&mut b)?;
        Ok(Self(b))
    }

    /// The text form, the one value the owner backs up and stores as the
    /// secret. Only the tools that create or rotate a key call this.
    pub fn to_text(&self) -> String {
        format!("{MASTER_KEY_PREFIX}{}", URL_SAFE_NO_PAD.encode(self.0))
    }

    /// The raw bytes, for a [`Cipher`] call only.
    pub fn expose(&self) -> &[u8; KEY_BYTES] {
        &self.0
    }
}

impl fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        redacted(f, "MasterKey", &self.0)
    }
}

/// A folder's data key: 32 random bytes that encrypt every file of that
/// folder. It is stored only wrapped by the master key, in the folder's
/// marker file.
#[derive(Clone, PartialEq, Eq)]
pub struct DataKey([u8; KEY_BYTES]);

impl DataKey {
    /// Wraps 32 bytes.
    pub fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        Self(bytes)
    }

    /// The raw bytes, for a [`Cipher`] call only.
    pub fn expose(&self) -> &[u8; KEY_BYTES] {
        &self.0
    }
}

impl fmt::Debug for DataKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        redacted(f, "DataKey", &self.0)
    }
}

/// The id of a data key: 16 random bytes, written in hex in the marker
/// file and in the header of every file it encrypts. Not secret.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyId(pub [u8; 16]);

impl KeyId {
    /// Lowercase hex, 32 characters.
    pub fn to_hex(&self) -> String {
        hex(&self.0)
    }

    /// Reads exactly 32 lowercase hex digits.
    pub fn from_hex(s: &str) -> Option<Self> {
        let v = unhex(s)?;
        Some(Self(v.try_into().ok()?))
    }
}

impl fmt::Debug for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyId({})", self.to_hex())
    }
}

/// Lowercase hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads lowercase hex. `None` for an odd length or any other character.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// The pure Rust [`Cipher`]: RustCrypto `aes-gcm` and `sha2`. Randomness
/// comes from the function given, so this crate needs no randomness source
/// of its own: a tool passes the operating system's
/// (`getrandom::fill`), a test passes `RustCipher::counter` (tests and test-support only).
#[cfg(any(test, feature = "rust-cipher"))]
pub struct RustCipher {
    random: Box<RandomSource>,
}

/// Where [`RustCipher`] takes its random bytes from.
#[cfg(any(test, feature = "rust-cipher"))]
pub type RandomSource = dyn Fn(&mut [u8]) -> Result<(), CryptoError>;

#[cfg(any(test, feature = "rust-cipher"))]
impl RustCipher {
    /// A cipher whose random bytes come from `random`.
    pub fn new(random: impl Fn(&mut [u8]) -> Result<(), CryptoError> + 'static) -> Self {
        Self {
            random: Box::new(random),
        }
    }

    /// For tests only: random bytes that are the SHA-256 of a seed and a
    /// counter. Different on every call, the same in every run. Never use
    /// it for a real key. It exists only in this crate's tests and with the
    /// feature test-support, so a tool built with rust-cipher alone, such
    /// as a release build of kb-keys, cannot call it (tools/kb-keys checks
    /// this at compile time).
    #[cfg(any(test, feature = "test-support"))]
    pub fn counter(seed: u64) -> Self {
        use sha2::Digest as _;
        let n = std::cell::Cell::new(0u64);
        Self::new(move |out: &mut [u8]| {
            for chunk in out.chunks_mut(32) {
                n.set(n.get() + 1);
                let mut h = sha2::Sha256::new();
                h.update(b"kb-core test random");
                h.update(seed.to_le_bytes());
                h.update(n.get().to_le_bytes());
                let d = h.finalize();
                chunk.copy_from_slice(&d[..chunk.len()]);
            }
            Ok(())
        })
    }
}

#[cfg(any(test, feature = "rust-cipher"))]
impl Cipher for RustCipher {
    async fn seal(
        &self,
        key: &[u8; KEY_BYTES],
        nonce: &[u8; NONCE_BYTES],
        aad: &[u8],
        plain: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        use aes_gcm::aead::{Aead, KeyInit, Payload};
        let c = aes_gcm::Aes256Gcm::new_from_slice(key)
            .map_err(|_| CryptoError::Platform("bad key length"))?;
        c.encrypt(
            aes_gcm::Nonce::from_slice(nonce),
            Payload { msg: plain, aad },
        )
        .map_err(|_| CryptoError::Platform("encryption failed"))
    }

    async fn open(
        &self,
        key: &[u8; KEY_BYTES],
        nonce: &[u8; NONCE_BYTES],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        use aes_gcm::aead::{Aead, KeyInit, Payload};
        let c = aes_gcm::Aes256Gcm::new_from_slice(key)
            .map_err(|_| CryptoError::Platform("bad key length"))?;
        c.decrypt(
            aes_gcm::Nonce::from_slice(nonce),
            Payload { msg: sealed, aad },
        )
        .map_err(|_| CryptoError::Authentication)
    }

    async fn sha256(&self, data: &[u8]) -> Result<[u8; 32], CryptoError> {
        use sha2::Digest as _;
        Ok(sha2::Sha256::digest(data).into())
    }

    fn fill_random(&self, out: &mut [u8]) -> Result<(), CryptoError> {
        (self.random)(out)
    }
}

/// Runs a future to completion on the current thread, for a tool that
/// calls the core's async encryption functions with a [`RustCipher`]. It
/// parks the thread while the future is pending.
#[cfg(any(test, feature = "rust-cipher"))]
pub fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};
    struct ThreadWaker(std::thread::Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// Published test vectors, run by the tests of every [`Cipher`]: the
/// AES-256 cases 13, 14 and 16 of McGrew and Viega, "The Galois/Counter
/// Mode of Operation (GCM)", and SHA-256 of "abc" from FIPS 180-2.
pub mod vectors {
    /// One AES-256-GCM case: key, nonce, associated data, plaintext,
    /// ciphertext, tag, all in hex.
    pub struct GcmCase {
        /// The key.
        pub key: &'static str,
        /// The nonce.
        pub nonce: &'static str,
        /// The associated data.
        pub aad: &'static str,
        /// The plaintext.
        pub plain: &'static str,
        /// The ciphertext.
        pub cipher: &'static str,
        /// The tag.
        pub tag: &'static str,
    }

    /// Cases 13, 14 and 16.
    pub const GCM: [GcmCase; 3] = [
        GcmCase {
            key: "0000000000000000000000000000000000000000000000000000000000000000",
            nonce: "000000000000000000000000",
            aad: "",
            plain: "",
            cipher: "",
            tag: "530f8afbc74536b9a963b4f1c4cb738b",
        },
        GcmCase {
            key: "0000000000000000000000000000000000000000000000000000000000000000",
            nonce: "000000000000000000000000",
            aad: "",
            plain: "00000000000000000000000000000000",
            cipher: "cea7403d4d606b6e074ec5d3baf39d18",
            tag: "d0d1c8a799996bf0265b98b5d48ab919",
        },
        GcmCase {
            key: "feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308",
            nonce: "cafebabefacedbaddecaf888",
            aad: "feedfacedeadbeeffeedfacedeadbeefabaddad2",
            plain: "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
            cipher: "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662",
            tag: "76fc6ece0f4e1768cddf8853bb2d551b",
        },
    ];

    /// SHA-256 of the three bytes "abc".
    pub const SHA256_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    /// Runs every vector through `c`. `Err` names the first case that
    /// failed.
    pub async fn check<C: super::Cipher>(c: &C) -> Result<(), &'static str> {
        let h = |s: &str| super::unhex(s).unwrap_or_default();
        for (i, v) in GCM.iter().enumerate() {
            let name = ["gcm case 13", "gcm case 14", "gcm case 16"][i];
            let key: [u8; 32] = h(v.key).try_into().map_err(|_| name)?;
            let nonce: [u8; 12] = h(v.nonce).try_into().map_err(|_| name)?;
            let mut want = h(v.cipher);
            want.extend(h(v.tag));
            let got = c
                .seal(&key, &nonce, &h(v.aad), &h(v.plain))
                .await
                .map_err(|_| name)?;
            if got != want {
                return Err(name);
            }
            let back = c
                .open(&key, &nonce, &h(v.aad), &got)
                .await
                .map_err(|_| name)?;
            if back != h(v.plain) {
                return Err(name);
            }
            let mut bad = got.clone();
            if let Some(last) = bad.last_mut() {
                *last ^= 1;
            }
            if c.open(&key, &nonce, &h(v.aad), &bad).await.is_ok() {
                return Err(name);
            }
        }
        let d = c.sha256(b"abc").await.map_err(|_| "sha-256")?;
        if super::hex(&d) != SHA256_ABC {
            return Err("sha-256");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard_suite::block_on;

    #[test]
    fn rust_cipher_passes_the_published_vectors() {
        assert_eq!(block_on(vectors::check(&RustCipher::counter(1))), Ok(()));
    }

    #[test]
    fn master_key_text_round_trips_and_is_strict() {
        let c = RustCipher::counter(2);
        let k = MasterKey::generate(&c).unwrap();
        let t = k.to_text();
        assert!(t.starts_with("kbmk1_") && t.len() == 49, "{}", t.len());
        assert_eq!(MasterKey::parse(&format!("  {t}\n")).unwrap(), k);
        assert_eq!(MasterKey::parse(&t[1..]), Err(KeyTextError::Prefix));
        assert_eq!(MasterKey::parse(&t[..48]), Err(KeyTextError::Encoding));
        let padded = format!("{t}=");
        assert_eq!(MasterKey::parse(&padded), Err(KeyTextError::Encoding));
        let std_alphabet = t.replace('-', "+").replace('_', "/");
        if std_alphabet[6..] != t[6..] {
            assert!(MasterKey::parse(&std_alphabet).is_err());
        }
    }

    // Review of slice 8, finding 10: one key has one text. The last of the
    // 43 characters carries 4 bits of the key and 2 unused bits; a text
    // with an unused bit set decodes to the same bytes but is refused.
    #[test]
    fn master_key_text_must_be_canonical() {
        let zero = format!("kbmk1_{}", "A".repeat(43));
        assert_eq!(
            MasterKey::parse(&zero).unwrap(),
            MasterKey::from_bytes([0; 32])
        );
        for last in ['B', 'C', 'D'] {
            let t = format!("kbmk1_{}{last}", "A".repeat(42));
            assert_eq!(MasterKey::parse(&t), Err(KeyTextError::Encoding), "{t}");
        }
    }

    #[test]
    fn debug_of_keys_is_redacted() {
        let m = MasterKey::from_bytes([0xab; 32]);
        let d = DataKey::from_bytes([0xcd; 32]);
        for text in [format!("{m:?}"), format!("{d:?}")] {
            assert!(text.contains("32 bytes"), "{text}");
            assert!(!text.contains("171"), "{text}");
            assert!(!text.contains("205"), "{text}");
            assert!(!text.to_lowercase().contains("abab"), "{text}");
        }
        assert!(!format!("{m:?}").contains(&m.to_text()[6..]));
    }
}
