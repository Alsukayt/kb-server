//! The core's cipher on the platform's Web Crypto: AES-256-GCM, SHA-256
//! and random bytes from `crypto.subtle` and `crypto.getRandomValues`,
//! called through js_sys. No crypto code is compiled into the Worker.
//!
//! Before its first use in an isolate, [`self_test`] runs the published
//! vectors (kb_core::crypto::vectors) through it. When one fails, the MCP
//! endpoint answers 503 rather than encrypt with a cipher that is wrong.

use kb_core::Cipher;
use kb_core::crypto::{CryptoError, KEY_BYTES, NONCE_BYTES, vectors};
use std::cell::Cell;
use worker::js_sys::{self, Array, Function, Object, Promise, Reflect, Uint8Array};
use worker::wasm_bindgen::{JsCast, JsValue};
use worker::wasm_bindgen_futures::JsFuture;

thread_local! {
    /// The result of the self test in this isolate, once run.
    static TESTED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// AES-256-GCM, SHA-256 and random bytes from Web Crypto.
#[derive(Clone, Copy, Debug, Default)]
pub struct WebCipher;

const FAILED: CryptoError = CryptoError::Platform("Web Crypto refused the call");

fn get(target: &JsValue, name: &str) -> Result<JsValue, CryptoError> {
    Reflect::get(target, &JsValue::from_str(name)).map_err(|_| FAILED)
}

fn crypto() -> Result<JsValue, CryptoError> {
    get(&js_sys::global(), "crypto")
}

fn subtle() -> Result<JsValue, CryptoError> {
    get(&crypto()?, "subtle")
}

/// Calls `target.name(args...)` and awaits the promise it returns.
async fn call(target: &JsValue, name: &str, args: &[JsValue]) -> Result<JsValue, CryptoError> {
    let f: Function = get(target, name)?.dyn_into().map_err(|_| FAILED)?;
    let list = Array::new();
    for a in args {
        list.push(a);
    }
    let p: Promise = f
        .apply(target, &list)
        .map_err(|_| FAILED)?
        .dyn_into()
        .map_err(|_| FAILED)?;
    JsFuture::from(p).await.map_err(|_| FAILED)
}

fn bytes(b: &[u8]) -> JsValue {
    Uint8Array::from(b).into()
}

fn to_vec(buffer: &JsValue) -> Vec<u8> {
    Uint8Array::new(buffer).to_vec()
}

async fn aes_key(key: &[u8; KEY_BYTES]) -> Result<JsValue, CryptoError> {
    let algo = Object::new();
    Reflect::set(&algo, &"name".into(), &"AES-GCM".into()).map_err(|_| FAILED)?;
    let usages = Array::of2(&"encrypt".into(), &"decrypt".into());
    call(
        &subtle()?,
        "importKey",
        &[
            "raw".into(),
            bytes(key),
            algo.into(),
            JsValue::FALSE,
            usages.into(),
        ],
    )
    .await
}

fn gcm_params(nonce: &[u8; NONCE_BYTES], aad: &[u8]) -> Result<JsValue, CryptoError> {
    let p = Object::new();
    let set = |k: &str, v: &JsValue| Reflect::set(&p, &k.into(), v).map_err(|_| FAILED);
    set("name", &"AES-GCM".into())?;
    set("iv", &bytes(nonce))?;
    if !cfg!(feature = "break_webcrypto_aad") {
        set("additionalData", &bytes(aad))?;
    }
    set("tagLength", &JsValue::from_f64(128.0))?;
    Ok(p.into())
}

impl Cipher for WebCipher {
    async fn seal(
        &self,
        key: &[u8; KEY_BYTES],
        nonce: &[u8; NONCE_BYTES],
        aad: &[u8],
        plain: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        let k = aes_key(key).await?;
        let out = call(
            &subtle()?,
            "encrypt",
            &[gcm_params(nonce, aad)?, k, bytes(plain)],
        )
        .await?;
        Ok(to_vec(&out))
    }

    async fn open(
        &self,
        key: &[u8; KEY_BYTES],
        nonce: &[u8; NONCE_BYTES],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        let k = aes_key(key).await?;
        // Web Crypto rejects a failed tag check with an OperationError; any
        // rejection of decrypt counts as a failed check.
        let out = call(
            &subtle()?,
            "decrypt",
            &[gcm_params(nonce, aad)?, k, bytes(sealed)],
        )
        .await
        .map_err(|_| CryptoError::Authentication)?;
        Ok(to_vec(&out))
    }

    async fn sha256(&self, data: &[u8]) -> Result<[u8; 32], CryptoError> {
        let out = call(&subtle()?, "digest", &["SHA-256".into(), bytes(data)]).await?;
        to_vec(&out).try_into().map_err(|_| FAILED)
    }

    fn fill_random(&self, out: &mut [u8]) -> Result<(), CryptoError> {
        // getRandomValues fills at most 65536 bytes per call.
        for chunk in out.chunks_mut(65536) {
            let arr = Uint8Array::new_with_length(chunk.len() as u32);
            let c = crypto()?;
            let f: Function = get(&c, "getRandomValues")?.dyn_into().map_err(|_| FAILED)?;
            f.call1(&c, &arr).map_err(|_| FAILED)?;
            if !cfg!(feature = "break_webcrypto_random") {
                arr.copy_to(chunk);
            }
        }
        Ok(())
    }
}

/// Web Crypto with every ciphertext changed in its last byte: a cipher
/// that is wrong, for the local only switch LOCAL_BREAK_SELF_TEST.
struct WrongCipher;

impl Cipher for WrongCipher {
    async fn seal(
        &self,
        key: &[u8; KEY_BYTES],
        nonce: &[u8; NONCE_BYTES],
        aad: &[u8],
        plain: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        let mut out = WebCipher.seal(key, nonce, aad, plain).await?;
        if let Some(last) = out.last_mut() {
            *last ^= 1;
        }
        Ok(out)
    }

    async fn open(
        &self,
        key: &[u8; KEY_BYTES],
        nonce: &[u8; NONCE_BYTES],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        WebCipher.open(key, nonce, aad, sealed).await
    }

    async fn sha256(&self, data: &[u8]) -> Result<[u8; 32], CryptoError> {
        WebCipher.sha256(data).await
    }

    fn fill_random(&self, out: &mut [u8]) -> Result<(), CryptoError> {
        WebCipher.fill_random(out)
    }
}

/// Runs the published vectors through Web Crypto once per isolate. True
/// when every one passed. `broken` (the local only switch
/// LOCAL_BREAK_SELF_TEST) runs them through a wrong cipher instead, every
/// time, so the scripted client test can see the endpoint close.
pub async fn self_test(broken: bool) -> bool {
    if broken {
        return vectors::check(&WrongCipher).await.is_ok();
    }
    if let Some(done) = TESTED.with(Cell::get) {
        return done;
    }
    let ok = vectors::check(&WebCipher).await.is_ok();
    TESTED.with(|t| t.set(Some(ok)));
    ok
}
