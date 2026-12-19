//! The Workers glue of search: the Workers AI binding as the core's
//! Embedder, the Vectorize binding as its VectorIndex, and the index state
//! in a Durable Object instance of its own. Every decision is in
//! kb_platform_cloudflare::search.
//!
//! workers-rs 0.8 has a Workers AI binding but no Vectorize binding, so
//! the Vectorize calls go through the JavaScript object directly.

use crate::count_subrequest;
use crate::store::BINDING;
use kb_core::search::{Backend, Embedder, MODEL, Match, SearchError, Vector, VectorIndex};
use kb_platform_cloudflare::search::{
    AI_BINDING, STATE_OBJECT, VECTORIZE_BINDING, classify, embed_input, embeddings_from,
    matches_from, query_options, upsert_body,
};
use serde_json::Value;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use worker::send::SendWrapper;
use worker::{Ai, Env, Method, Request, RequestInit, Stub};

/// The search bindings of this Worker, when both are bound.
pub struct Search {
    embedder: WorkersEmbedder,
    index: VectorizeIndex,
}

impl Search {
    /// Both bindings, or `None` when either is missing.
    pub fn from_env(env: &Env) -> Option<Self> {
        let ai = env.ai(AI_BINDING).ok()?;
        let raw: &JsValue = env.as_ref();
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

fn js_message(e: &JsValue) -> String {
    e.as_string()
        .or_else(|| {
            js_sys::Reflect::get(e, &JsValue::from_str("message"))
                .ok()
                .and_then(|m| m.as_string())
        })
        .unwrap_or_default()
}

/// Workers AI.
pub struct WorkersEmbedder(Ai);

impl Embedder for WorkersEmbedder {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, SearchError> {
        count_subrequest();
        let answer: Value = self
            .0
            .run(MODEL, embed_input(texts))
            .await
            .map_err(|e| classify(&e.to_string()))?;
        embeddings_from(&answer, texts.len())
    }
}

/// Local only: runs [`WorkersEmbedder`] against a stand in for the Workers
/// AI binding, a plain JavaScript object whose `run` writes down what it
/// received, and answers with that record. The real `Ai::run` converts the
/// input on the way, so this is the one place where the shape of the input
/// that Workers AI sees can be tested without a Cloudflare login.
pub async fn local_embed_check(req: Request) -> worker::Result<worker::Response> {
    let local = matches!(
        req.url()?.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]")
    );
    if !local {
        return worker::Response::error("Not found", 404);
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
    let embedder = WorkersEmbedder(fake.clone().unchecked_into::<Ai>());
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

/// Vectorize, and the state object.
pub struct VectorizeIndex {
    js: JsValue,
    state: SendWrapper<Stub>,
}

fn to_js(v: &Value) -> Result<JsValue, SearchError> {
    js_sys::JSON::parse(&v.to_string()).map_err(|_| SearchError::Failed("bad JSON"))
}

impl VectorizeIndex {
    async fn call(&self, method: &str, args: &[JsValue]) -> Result<Value, SearchError> {
        count_subrequest();
        let f = js_sys::Reflect::get(&self.js, &JsValue::from_str(method))
            .ok()
            .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
            .ok_or(SearchError::NotConfigured)?;
        let promise = match args {
            [a] => f.call1(&self.js, a),
            [a, b] => f.call2(&self.js, a, b),
            _ => f.call0(&self.js),
        }
        .map_err(|e| classify(&js_message(&e)))?;
        let promise: js_sys::Promise = promise
            .dyn_into()
            .map_err(|_| SearchError::Failed("the vector index answered no promise"))?;
        let out = JsFuture::from(promise)
            .await
            .map_err(|e| classify(&js_message(&e)))?;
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
            _ => Err(FAILED),
        }
    }
}

impl VectorIndex for VectorizeIndex {
    async fn upsert(&self, vectors: &[Vector]) -> Result<(), SearchError> {
        self.call("upsert", &[to_js(&upsert_body(vectors))?])
            .await
            .map(|_| ())
    }

    async fn delete(&self, ids: &[String]) -> Result<(), SearchError> {
        let ids = Value::from(ids.to_vec());
        self.call("deleteByIds", &[to_js(&ids)?]).await.map(|_| ())
    }

    async fn query(&self, vector: &[f32], top_k: usize) -> Result<Vec<Match>, SearchError> {
        let v = Value::from(vector.iter().map(|x| f64::from(*x)).collect::<Vec<f64>>());
        let answer = self
            .call("query", &[to_js(&v)?, to_js(&query_options(top_k))?])
            .await?;
        matches_from(&answer)
    }

    async fn load_state(&self) -> Result<Option<String>, SearchError> {
        self.state_request(Method::Get, None).await
    }

    async fn save_state(&self, state: &str) -> Result<(), SearchError> {
        self.state_request(Method::Put, Some(state.to_owned()))
            .await
            .map(|_| ())
    }
}
