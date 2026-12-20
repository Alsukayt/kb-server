//! Search on Cloudflare: Workers AI for the embeddings and a Vectorize
//! index for the vectors. Every decision is here, in plain Rust; the
//! Worker crate only moves JSON to and from the two bindings.
//!
//! Both bindings are declared in wrangler.toml. A deploy fails when the
//! Vectorize index named there does not exist. When either binding is
//! missing at run time, kb_search answers that search is not configured
//! and writes go on without re-embedding.
//!
//! Free allowances, read on 14 December 2026 (sources in .coord/NOTES.md):
//! Workers AI 10,000 Neurons a day on every plan, bge-m3 costs 1,075
//! Neurons per million input tokens; past the allowance on the Free plan
//! "further operations will fail with an error". Vectorize on the Free plan:
//! 30 million queried and 5 million stored vector dimensions a month, so
//! about 4,800 sections at 1024 dimensions.

use kb_core::find::FindPlan;
use kb_core::search::{Match, SYNC_LOOKS_FREE, SYNC_LOOKS_PAID, SearchError, Vector};
use serde::Serialize;
use serde_json::{Value, json};

/// The Workers AI binding name.
pub const AI_BINDING: &str = "AI";

/// The Vectorize binding name.
pub const VECTORIZE_BINDING: &str = "VECTORIZE";

/// The name of the Durable Object instance that keeps the index state.
/// It is a separate instance of the login store class, so the login sweep
/// never sees it.
pub const STATE_OBJECT: &str = "search-index";

/// The setting that asks the scheduled run to rebuild the index: `head`
/// or a full commit id. Each new value runs once.
pub const REBUILD_SETTING: &str = "KB_SEARCH_REBUILD";

/// What a rebuild setting asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rebuild {
    /// Rebuild at the branch head.
    Head,
    /// Rebuild at this commit.
    At(String),
}

/// Reads the rebuild setting. Empty or unset is `None`; anything that is
/// neither `head` nor 40 lowercase hex digits is refused.
pub fn rebuild_request(value: Option<&str>) -> Result<Option<Rebuild>, &'static str> {
    match value.map(str::trim) {
        None | Some("") => Ok(None),
        Some("head") => Ok(Some(Rebuild::Head)),
        Some(c)
            if c.len() == 40
                && c.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
        {
            Ok(Some(Rebuild::At(c.to_owned())))
        }
        Some(_) => Err("KB_SEARCH_REBUILD must be head or a full commit id"),
    }
}

/// The storage requests one scheduled sync run may make.
pub fn sync_looks(plan: FindPlan) -> usize {
    match plan {
        FindPlan::Free => SYNC_LOOKS_FREE,
        FindPlan::Paid => SYNC_LOOKS_PAID,
    }
}

/// The input of one embedding call. A struct, not a `serde_json` value:
/// `Ai::run` converts its input with serde-wasm-bindgen, which turns a map
/// into a JavaScript `Map`, and Workers AI then finds no `text` property.
/// A struct becomes a plain object.
#[derive(Serialize)]
pub struct EmbedIn<'a> {
    /// The texts to embed.
    pub text: &'a [String],
}

/// The input of one embedding call.
pub fn embed_input(texts: &[String]) -> EmbedIn<'_> {
    EmbedIn { text: texts }
}

/// The embeddings out of a Workers AI answer: `data`, one array per text.
pub fn embeddings_from(answer: &Value, count: usize) -> Result<Vec<Vec<f32>>, SearchError> {
    const BAD: SearchError = SearchError::Failed("the embedding service answered an unknown form");
    let data = answer.get("data").and_then(Value::as_array).ok_or(BAD)?;
    if data.len() != count {
        return Err(BAD);
    }
    data.iter()
        .map(|row| {
            row.as_array()
                .ok_or(BAD)?
                .iter()
                .map(|x| x.as_f64().map(|f| f as f32).ok_or(BAD))
                .collect()
        })
        .collect()
}

/// The vectors as Vectorize takes them.
pub fn upsert_body(vectors: &[Vector]) -> Value {
    Value::Array(
        vectors
            .iter()
            .map(|v| json!({ "id": v.id, "values": v.values, "metadata": v.metadata }))
            .collect(),
    )
}

/// The query options: top_k, capped at what Vectorize allows with
/// metadata, and all metadata back.
pub fn query_options(top_k: usize) -> Value {
    json!({ "topK": top_k.min(kb_core::search::QUERY_TOP_K), "returnMetadata": "all" })
}

/// The matches out of a Vectorize answer. Entries of an unknown form are
/// left out. An answer without the list is a failure: an empty list would
/// say that the search was complete and found nothing.
pub fn matches_from(answer: &Value) -> Result<Vec<Match>, SearchError> {
    let Some(list) = answer.get("matches").and_then(Value::as_array) else {
        if cfg!(feature = "break_search_matches_missing") {
            return Ok(Vec::new());
        }
        return Err(SearchError::Failed(
            "the vector index answered an unknown form",
        ));
    };
    Ok(list
        .iter()
        .filter_map(|m| {
            Some(Match {
                id: m.get("id")?.as_str()?.to_owned(),
                score: m.get("score")?.as_f64()? as f32,
                metadata: m.get("metadata").cloned().unwrap_or(Value::Null),
            })
        })
        .collect())
}

/// Sorts a provider error into used up or failed. The message is read
/// here and never passed on: it may echo input.
///
/// Workers AI answers a used up daily allowance with error 4006 and words
/// about the daily free allocation of Neurons, and a rate limit with 429
/// or "too many requests". The Vectorize pages give no error text for the
/// Free plan past its allowance; the word "quota" is taken as used up.
/// Broad words such as "limit" or "exceeded" are not, since a request past
/// a size limit is a fault, not an allowance. Either way search refuses.
pub fn classify(message: &str) -> SearchError {
    let m = message.to_ascii_lowercase();
    let used_up = [
        "4006",
        "daily free allocation",
        "neurons",
        "429",
        "too many requests",
        "quota",
    ];
    // Words of a call past a size limit, so the core can retry in halves.
    // Invented from common provider wording; the bge-m3 page gives none.
    let oversize = [
        "too long",
        "too large",
        "too big",
        "too many tokens",
        "context length",
        "3006",
        "413",
    ];
    if used_up.iter().any(|w| m.contains(w)) {
        SearchError::Exhausted
    } else if oversize.iter().any(|w| m.contains(w)) && !cfg!(feature = "break_search_oversize") {
        SearchError::Oversize
    } else {
        SearchError::Failed("the search provider failed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebuild_setting_is_strict() {
        assert_eq!(rebuild_request(None), Ok(None));
        assert_eq!(rebuild_request(Some(" ")), Ok(None));
        assert_eq!(rebuild_request(Some("head")), Ok(Some(Rebuild::Head)));
        let c = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            rebuild_request(Some(c)),
            Ok(Some(Rebuild::At(c.to_owned())))
        );
        for bad in ["HEAD", "main", "0123", &c.to_uppercase()] {
            assert!(rebuild_request(Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn embed_input_has_one_text_field() {
        // Native only: this cannot tell a plain object from a Map. The
        // Worker test item 20 runs the real conversion.
        let texts = vec!["a".to_owned(), "b".to_owned()];
        let v = serde_json::to_value(embed_input(&texts)).expect("json");
        assert_eq!(v, json!({"text": ["a", "b"]}));
    }

    #[test]
    fn embeddings_are_read_and_counted() {
        let a = json!({"shape": [2, 3], "data": [[0.1, 0.2, 0.3], [1, 0, 0]]});
        let e = embeddings_from(&a, 2).expect("read");
        assert_eq!(e.len(), 2);
        assert_eq!(e[1], vec![1.0, 0.0, 0.0]);
        assert!(embeddings_from(&a, 3).is_err());
        assert!(embeddings_from(&json!({"data": [["x"]]}), 1).is_err());
    }

    #[test]
    fn used_up_allowance_is_told_apart() {
        assert_eq!(
            classify(
                "AiError: 4006: you have used up your daily free allocation of 10,000 neurons"
            ),
            SearchError::Exhausted
        );
        assert_eq!(
            classify("VECTOR_QUERY_ERROR: quota exceeded"),
            SearchError::Exhausted
        );
        for broad in [
            "VECTOR_QUERY_ERROR: topK exceeds the limit of 50",
            "request body exceeded the size limit",
        ] {
            assert_eq!(
                classify(broad),
                SearchError::Failed("the search provider failed"),
                "{broad}"
            );
        }
        let other = classify("network connection lost with some note text");
        assert_eq!(other, SearchError::Failed("the search provider failed"));
        assert!(!other.to_string().contains("note text"));
    }

    #[test]
    fn matches_and_bodies_have_the_vectorize_form() {
        let a = json!({"matches": [
            {"id": "x-0", "score": 0.5, "metadata": {"path": "a.md"}},
            {"score": 0.1}
        ]});
        let m = matches_from(&a).expect("matches");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].id, "x-0");
        let v = Vector {
            id: "x-0".into(),
            values: vec![0.5],
            metadata: json!({"path": "a.md"}),
        };
        assert_eq!(
            upsert_body(&[v]),
            json!([{"id": "x-0", "values": [0.5], "metadata": {"path": "a.md"}}])
        );
        assert_eq!(query_options(500)["topK"], json!(50));
    }

    /// An answer without its list is a fault, not an empty result: an
    /// empty list would read as a complete search that found nothing.
    #[test]
    fn an_answer_without_matches_is_a_failure() {
        for bad in [
            Value::Null,
            json!({}),
            json!({"count": 0}),
            json!({"matches": null}),
            json!({"matches": {"0": {}}}),
        ] {
            let got = matches_from(&bad);
            assert!(matches!(got, Err(SearchError::Failed(_))), "{bad}: {got:?}");
        }
        assert_eq!(matches_from(&json!({"matches": []})), Ok(Vec::new()));
    }

    /// A rate limit is taken as used up, so the refusal names both.
    #[test]
    fn a_rate_limit_is_named_in_the_refusal() {
        for m in ["error 429", "Too many requests"] {
            let text = classify(m).to_string();
            assert!(text.contains("used up or rate limited"), "{text}");
        }
    }

    #[test]
    fn free_plan_sync_leaves_room_in_fifty_subrequests() {
        assert!(sync_looks(FindPlan::Free) + 10 <= 50);
        assert!(sync_looks(FindPlan::Paid) > sync_looks(FindPlan::Free));
    }

    /// A call refused as too large is told apart, so the core can retry
    /// it in halves. Used up still wins, and other faults stay failures.
    #[test]
    fn a_size_refusal_is_oversize() {
        for m in [
            "AiError: 3006: Input is too long",
            "Request is too large",
            "too many tokens in the input",
            "exceeds the maximum context length",
            "413 Payload Too Large",
        ] {
            assert_eq!(classify(m), SearchError::Oversize, "{m}");
        }
        assert_eq!(
            classify("4006: daily free allocation"),
            SearchError::Exhausted
        );
        assert!(matches!(classify("internal"), SearchError::Failed(_)));
    }
}
