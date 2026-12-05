//! Small HTML helpers for the two pages the Worker shows: the consent page
//! and the error page.

/// Escapes text for an HTML text node or a quoted attribute value.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// The referrer policy of every page. same-origin sends nothing to other
/// sites, and lets the browser send the real Origin on the consent form.
/// no-referrer would make it send `Origin: null`, which the origin check
/// refuses.
#[cfg(not(feature = "break_referrer_policy"))]
const REFERRER_POLICY: &str = "same-origin";
#[cfg(feature = "break_referrer_policy")]
const REFERRER_POLICY: &str = "no-referrer";

/// Headers every page carries: no framing, no caching, no referrer to other
/// sites, and a content policy that allows inline styles only. There is no
/// form-action
/// directive: the oauth-provider crate explains that it breaks clients
/// whose callback redirects again.
pub const PAGE_HEADERS: [(&str, &str); 5] = [
    (
        "Content-Security-Policy",
        "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'",
    ),
    ("X-Frame-Options", "DENY"),
    ("Cache-Control", "no-store"),
    ("Referrer-Policy", REFERRER_POLICY),
    ("X-Content-Type-Options", "nosniff"),
];

/// A whole page with a title and a body that is already escaped HTML.
pub fn page(title: &str, body_html: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<title>{}</title><style>body{{font-family:system-ui,sans-serif;max-width:36rem;margin:2rem auto;padding:0 1rem;line-height:1.5}}\
fieldset{{border:1px solid #888;margin:1rem 0}}button{{margin-right:1rem;padding:.4rem 1rem}}</style></head>\
<body>{}</body></html>\n",
        escape(title),
        body_html
    )
}

/// The error page: a title and one sentence, both escaped.
pub fn error_page(title: &str, message: &str) -> String {
    page(
        title,
        &format!("<h1>{}</h1><p>{}</p>", escape(title), escape(message)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_covers_markup_and_quotes() {
        assert_eq!(
            escape("<script>\"x\"&'y'</script>"),
            "&lt;script&gt;&quot;x&quot;&amp;&#39;y&#39;&lt;/script&gt;"
        );
    }

    /// The Worker sends PAGE_HEADERS on every page it renders, the consent
    /// page and the error pages alike. With no-referrer a browser sends
    /// `Origin: null` on the consent form, which the origin check refuses.
    #[test]
    fn every_page_sends_referrer_policy_same_origin() {
        let found: Vec<&str> = PAGE_HEADERS
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("Referrer-Policy"))
            .map(|(_, v)| *v)
            .collect();
        assert_eq!(found, vec!["same-origin"]);
    }

    #[test]
    fn error_page_escapes() {
        let p = error_page("Bad <b>", "a \"quote\" <i>");
        assert!(!p.contains("<b>") && !p.contains("<i>"), "{p}");
    }
}
