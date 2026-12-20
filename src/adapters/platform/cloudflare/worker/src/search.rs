//! The Workers glue of search: the Workers AI binding as the core's
//! Embedder, the Vectorize binding as its VectorIndex, and the index state
//! in a Durable Object instance of its own. Every decision is in
//! kb_platform_cloudflare::search.
//!
//! Both bindings are called as JavaScript objects directly. workers-rs 0.8
//! has no Vectorize binding, and its `Ai::run` turns a JavaScript Error
//! into a variant the 0.4.1 log labelled RustError, and reads the answer
//! with serde-wasm-bindgen. Here a refusal keeps its JS name and code, and
//! the answer goes through JSON.

use crate::count_subrequest;
use crate::store::BINDING;
use kb_core::search::{Backend, Embedder, MODEL, Match, SearchError, Vector, VectorIndex};
use kb_platform_cloudflare::logline::{Stage, error_class};
use kb_platform_cloudflare::search::{
    AI_BINDING, STATE_OBJECT, VECTORIZE_BINDING, classify, embed_input, embeddings_from,
    matches_from, query_options, upsert_body,
};
use serde_json::Value;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use worker::send::SendWrapper;
use worker::{Env, Method, Request, RequestInit, Stub};

/// The search bindings of this Worker, when both are bound.
pub struct Search {
    embedder: WorkersEmbedder,
    index: VectorizeIndex,
}

impl Search {
    /// Both bindings, or `None` when either is missing.
    pub fn from_env(env: &Env) -> Option<Self> {
        let raw: &JsValue = env.as_ref();
        let ai = js_sys::Reflect::get(raw, &JsValue::from_str(AI_BINDING)).ok()?;
        if ai.is_undefined() || ai.is_null() {
            return None;
        }
        let vectorize = js_sys::Reflect::get(raw, &JsValue::from_str(VECTORIZE_BINDING)).ok()?;
        if vectorize.is_undefined() || vectorize.is_null() {
            return None;
        }
        let stub = env
            .durable_object(BINDING)
            .ok()?
            .id_from_name(STATE_OBJECT)
            .ok()?
            .get_stub()
            .ok()?;
        Some(Self {
            embedder: WorkersEmbedder(ai),
            index: VectorizeIndex {
                js: vectorize,
                state: SendWrapper(stub),
            },
        })
    }

    /// The core's view of the two.
    pub fn backend(&self) -> Backend<'_, WorkersEmbedder, VectorizeIndex> {
        Backend {
            embedder: &self.embedder,
            index: &self.index,
        }
    }
}

fn js_name(e: &JsValue) -> String {
    js_sys::Reflect::get(e, &JsValue::from_str("name"))
        .ok()
        .and_then(|m| m.as_string())
        .unwrap_or_default()
}

/// Records a failed call for the sync log line: stage, counts and the
/// error class (a listed name and a marked code). The message is dropped.
fn fail(stage: Stage, items: usize, bytes: usize, name: &str, message: &str) {
    let class = error_class(name, message);
    LAST_CLASS.with(|c| c.borrow_mut().clone_from(&class));
    crate::record_sync_fail(stage, items, bytes, &class);
}

thread_local! {
    /// The class of the last failed call, for the local check only.
    static LAST_CLASS: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

fn js_message(e: &JsValue) -> String {
    e.as_string()
        .or_else(|| {
            js_sys::Reflect::get(e, &JsValue::from_str("message"))
                .ok()
                .and_then(|m| m.as_string())
        })
        .unwrap_or_default()
}

/// Workers AI: the binding as a JavaScript object.
pub struct WorkersEmbedder(JsValue);

/// Rows of `data` that arrive as typed arrays become plain arrays, so
/// JSON.stringify writes them as lists of numbers.
fn plain_rows(answer: &JsValue) {
    let data =
        js_sys::Reflect::get(answer, &JsValue::from_str("data")).unwrap_or(JsValue::UNDEFINED);
    // The answer's own array, changed in place. js_sys::Array::from would
    // be Array.from, a copy.
    let Ok(rows) = data.dyn_into::<js_sys::Array>() else {
        return;
    };
    for n in 0..rows.length() {
        let row = rows.get(n);
        if js_sys::ArrayBuffer::is_view(&row) {
            // A Float64Array made from any typed array copies its values.
            let plain = js_sys::Array::new();
            for x in js_sys::Float64Array::new(&row).to_vec() {
                plain.push(&JsValue::from_f64(x));
            }
            rows.set(n, plain.into());
        }
    }
}

impl Embedder for WorkersEmbedder {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, SearchError> {
        count_subrequest();
        let items = texts.len();
        let bytes: usize = texts.iter().map(String::len).sum();
        let failed = |e: &JsValue| {
            let m = js_message(e);
            fail(Stage::Embed, items, bytes, &js_name(e), &m);
            classify(&m)
        };
        let body = serde_json::to_string(&embed_input(texts)).map_err(|_| {
            fail(Stage::Embed, items, bytes, "BadJson", "");
            SearchError::Failed("bad JSON")
        })?;
        let input = js_sys::JSON::parse(&body).map_err(|_| {
            fail(Stage::Embed, items, bytes, "BadJson", "");
            SearchError::Failed("bad JSON")
        })?;
        let run = js_sys::Reflect::get(&self.0, &JsValue::from_str("run"))
            .ok()
            .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
            .ok_or(SearchError::NotConfigured)?;
        let promise = run
            .call2(&self.0, &JsValue::from_str(MODEL), &input)
            .map_err(|e| failed(&e))?;
        let promise: js_sys::Promise = promise.dyn_into().map_err(|_| {
            fail(Stage::Embed, items, bytes, "NoPromise", "");
            SearchError::Failed("the embedding service answered no promise")
        })?;
        let out = JsFuture::from(promise).await.map_err(|e| failed(&e))?;
        plain_rows(&out);
        let text = js_sys::JSON::stringify(&out)
            .ok()
            .and_then(|s| s.as_string())
            .unwrap_or_else(|| "null".to_owned());
        let answer: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        embeddings_from(&answer, items).inspect_err(|_| {
            fail(Stage::Embed, items, bytes, "Shape", "");
        })
    }
}

/// Local only: runs [`WorkersEmbedder`] against a stand in for the Workers
/// AI binding, a plain JavaScript object whose `run` writes down what it
/// received, and answers with that record: the one place where the shape
/// of the input that Workers AI sees can be tested without a Cloudflare
/// login. With `?mode=batch` the stand in refuses a call of more than five
/// texts with a JavaScript Error named AiError, answers in the bge-m3 shape
/// with some rows as Float32Array, and ten texts go through the core's
/// [`embed_texts`], as the sync sends them.
pub async fn local_embed_check(req: Request) -> worker::Result<worker::Response> {
    let local = matches!(
        req.url()?.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]")
    );
    if !local {
        return worker::Response::error("Not found", 404);
    }
    if req.url()?.query() == Some("mode=batch") {
        return local_batch_check().await;
    }
    // Workers refuse code from strings, so the stand in is built from
    // closures.
    let seen = std::rc::Rc::new(std::cell::RefCell::new("null".to_owned()));
    let record = std::rc::Rc::clone(&seen);
    let run = Closure::<dyn Fn(JsValue, JsValue) -> js_sys::Promise>::new(
        move |model: JsValue, input: JsValue| {
            let text = js_sys::Reflect::get(&input, &JsValue::from_str("text"))
                .unwrap_or(JsValue::UNDEFINED);
            let array = js_sys::Array::is_array(&text);
            let count = if array {
                js_sys::Array::from(&text).length()
            } else {
                0
            };
            let proto = js_sys::Object::get_prototype_of(&input);
            let plain = input.is_object()
                && proto == js_sys::Object::get_prototype_of(&js_sys::Object::new());
            let own = input.is_object()
                && js_sys::Object::has_own(
                    &js_sys::Object::from(input.clone()),
                    &JsValue::from_str("text"),
                );
            *record.borrow_mut() = format!(
                "{{\"model\":{:?},\"map\":{},\"plain\":{plain},\"own\":{own},\"array\":{array},\"count\":{count}}}",
                model.as_string().unwrap_or_default(),
                input.is_instance_of::<js_sys::Map>(),
            );
            let rows = vec!["[0.5,0.25]"; count as usize].join(",");
            let answer =
                js_sys::JSON::parse(&format!("{{\"data\":[{rows}]}}")).unwrap_or(JsValue::NULL);
            js_sys::Promise::resolve(&answer)
        },
    );
    let fake = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&fake, &JsValue::from_str("run"), run.as_ref());
    let embedder = WorkersEmbedder(fake.clone().into());
    let texts = vec!["alpha".to_owned(), "beta".to_owned()];
    let outcome = match embedder.embed(&texts).await {
        Ok(v) => format!("ok:{}", v.len()),
        Err(e) => format!("error:{e}"),
    };
    drop(run);
    let seen = seen.borrow().clone();
    let mut r = worker::Response::ok(format!("{{\"outcome\":{outcome:?},\"seen\":{seen}}}"))?;
    r.headers_mut().set("Content-Type", "application/json")?;
    Ok(r)
}

/// The row the stand in answers for a text of the form `text N`: the
/// number `N + 1` and 0.25, so every text has a row of its own.
fn row_of(text: &str) -> f32 {
    let n: u32 = text
        .rsplit(' ')
        .next()
        .and_then(|d| d.parse().ok())
        .unwrap_or(0);
    f32::from(u16::try_from(n + 1).unwrap_or(u16::MAX))
}

/// An answer in the bge-m3 shape for the texts, even rows as Float32Array.
/// Each row is derived from its own text, so rows swapped in order show.
fn fake_answer(texts: &js_sys::Array) -> JsValue {
    let count = texts.length();
    let rows = js_sys::Array::new();
    for n in 0..count {
        let first = row_of(&texts.get(n).as_string().unwrap_or_default());
        if n % 2 == 0 {
            rows.push(&js_sys::Float32Array::from(&[first, 0.25][..]));
        } else {
            rows.push(&js_sys::JSON::parse(&format!("[{first},0.25]")).unwrap_or(JsValue::NULL));
        }
    }
    let answer: JsValue = js_sys::Object::new().into();
    let shape = js_sys::JSON::parse(&format!("[{count},2]")).unwrap_or(JsValue::NULL);
    let _ = js_sys::Reflect::set(&answer, &JsValue::from_str("shape"), &shape);
    let _ = js_sys::Reflect::set(&answer, &JsValue::from_str("data"), &rows);
    answer
}

async fn local_batch_check() -> worker::Result<worker::Response> {
    let calls = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let counter = std::rc::Rc::clone(&calls);
    let run = Closure::<dyn Fn(JsValue, JsValue) -> js_sys::Promise>::new(
        move |_model: JsValue, input: JsValue| {
            counter.set(counter.get() + 1);
            let text = js_sys::Reflect::get(&input, &JsValue::from_str("text"))
                .unwrap_or(JsValue::UNDEFINED);
            let texts = js_sys::Array::from(&text);
            let count = texts.length();
            if count > 5 {
                // Invented wording in the form of a Workers AI refusal.
                let e = js_sys::Error::new("AiError: 3006: Input is too long");
                e.set_name("AiError");
                return js_sys::Promise::reject(&e);
            }
            let answer = fake_answer(&texts);
            js_sys::Promise::resolve(&answer)
        },
    );
    let fake = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&fake, &JsValue::from_str("run"), run.as_ref());
    let embedder = WorkersEmbedder(fake.into());
    let texts: Vec<String> = (0..10).map(|n| format!("text {n}")).collect();
    LAST_CLASS.with(|c| c.borrow_mut().clear());
    let (outcome, rows) = match kb_core::search::embed_texts(&embedder, &texts).await {
        Ok(v) => (format!("ok:{}", v.len()), v),
        Err(e) => (format!("error:{e}"), Vec::new()),
    };
    // Row n must be the row of text n, in order.
    let rows_ok = rows.len() == texts.len()
        && rows
            .iter()
            .zip(&texts)
            .all(|(r, t)| r.as_slice() == [row_of(t), 0.25f32]);
    drop(run);
    let class = LAST_CLASS.with(|c| c.borrow().clone());
    let body = serde_json::json!({
        "outcome": outcome,
        "calls": calls.get(),
        "class": class,
        "rows_ok": rows_ok,
        "rows": rows,
    });
    let mut r = worker::Response::ok(body.to_string())?;
    r.headers_mut().set("Content-Type", "application/json")?;
    Ok(r)
}

/// Vectorize, and the state object.
pub struct VectorizeIndex {
    js: JsValue,
    state: SendWrapper<Stub>,
}

fn to_js(v: &Value) -> Result<JsValue, SearchError> {
    js_sys::JSON::parse(&v.to_string()).map_err(|_| SearchError::Failed("bad JSON"))
}

impl VectorizeIndex {
    async fn call(
        &self,
        method: &str,
        args: &[JsValue],
        stage: Stage,
        items: usize,
        bytes: usize,
    ) -> Result<Value, SearchError> {
        count_subrequest();
        let failed = |e: &JsValue| {
            let m = js_message(e);
            fail(stage, items, bytes, &js_name(e), &m);
            classify(&m)
        };
        let f = js_sys::Reflect::get(&self.js, &JsValue::from_str(method))
            .ok()
            .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
            .ok_or(SearchError::NotConfigured)?;
        let promise = match args {
            [a] => f.call1(&self.js, a),
            [a, b] => f.call2(&self.js, a, b),
            _ => f.call0(&self.js),
        }
        .map_err(|e| failed(&e))?;
        let promise: js_sys::Promise = promise.dyn_into().map_err(|_| {
            fail(stage, items, bytes, "NoPromise", "");
            SearchError::Failed("the vector index answered no promise")
        })?;
        let out = JsFuture::from(promise).await.map_err(|e| failed(&e))?;
        let text = js_sys::JSON::stringify(&out)
            .ok()
            .and_then(|s| s.as_string())
            .unwrap_or_else(|| "null".to_owned());
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn state_request(
        &self,
        method: Method,
        body: Option<String>,
    ) -> Result<Option<String>, SearchError> {
        const FAILED: SearchError = SearchError::Failed("the index state store failed");
        count_subrequest();
        let stage = if method == Method::Get {
            Stage::StateLoad
        } else {
            Stage::StateSave
        };
        let bytes = body.as_ref().map_or(0, String::len);
        let mut init = RequestInit::new();
        init.with_method(method);
        if let Some(b) = body {
            init.with_body(Some(b.into()));
        }
        let req = Request::new_with_init("https://login-store.internal/search-state", &init)
            .map_err(|_| FAILED)?;
        let fut = self.state.0.fetch_with_request(req);
        let mut resp = worker::send::SendFuture::new(fut)
            .await
            .map_err(|_| FAILED)?;
        match resp.status_code() {
            200 => Ok(Some(resp.text().await.map_err(|_| FAILED)?)),
            404 => Ok(None),
            status => {
                // The status only: the body may hold a storage error text.
                fail(stage, 1, bytes, "StateStore", &status.to_string());
                Err(FAILED)
            }
        }
    }
}

impl VectorIndex for VectorizeIndex {
    async fn upsert(&self, vectors: &[Vector]) -> Result<(), SearchError> {
        let body = upsert_body(vectors).to_string();
        let js = js_sys::JSON::parse(&body).map_err(|_| {
            fail(Stage::Upsert, vectors.len(), body.len(), "BadJson", "");
            SearchError::Failed("bad JSON")
        })?;
        self.call("upsert", &[js], Stage::Upsert, vectors.len(), body.len())
            .await
            .map(|_| ())
    }

    async fn delete(&self, ids: &[String]) -> Result<(), SearchError> {
        let n = ids.len();
        let ids = Value::from(ids.to_vec());
        let bytes = ids.to_string().len();
        self.call("deleteByIds", &[to_js(&ids)?], Stage::Delete, n, bytes)
            .await
            .map(|_| ())
    }

    async fn query(&self, vector: &[f32], top_k: usize) -> Result<Vec<Match>, SearchError> {
        let v = Value::from(vector.iter().map(|x| f64::from(*x)).collect::<Vec<f64>>());
        let answer = self
            .call(
                "query",
                &[to_js(&v)?, to_js(&query_options(top_k))?],
                Stage::Read,
                1,
                0,
            )
            .await?;
        matches_from(&answer)
    }

    async fn load_state(&self) -> Result<Option<String>, SearchError> {
        self.state_request(Method::Get, None)
            .await
            .inspect_err(|_| fail(Stage::StateLoad, 1, 0, "StateStore", ""))
    }

    async fn save_state(&self, state: &str) -> Result<(), SearchError> {
        self.state_request(Method::Put, Some(state.to_owned()))
            .await
            .inspect_err(|_| {
                fail(Stage::StateSave, 1, state.len(), "StateStore", "");
            })
            .map(|_| ())
    }
}
