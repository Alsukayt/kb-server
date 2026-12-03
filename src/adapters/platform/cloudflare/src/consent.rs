//! The consent page, shown before the person signs in with GitHub.
//!
//! It names the client (from its metadata document, as the oauth-provider
//! crate cleaned it), says where its details come from, names the host the
//! code will be sent to (or, for a redirect URI of an app's own scheme,
//! says the code goes to an app on this device and shows the scheme with
//! the authority, never the authority alone as if it were a website), and
//! lets the person choose read or write. Read is
//! chosen by default. Nothing is approved by following a link: approving
//! takes a POST from this page, which carries the browser binding cookie
//! (see [`crate::cookie`]).

use crate::html::{escape, page};
use kb_core::Scope;
use oauth_provider::parse_params;
use url::Url;

/// What the page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsentView<'a> {
    /// The server's name.
    pub service_name: &'a str,
    /// The client's name.
    pub client_name: &'a str,
    /// The crate's sentence on who the app is and where approving goes.
    pub about: &'a str,
    /// The crate's warning, if any.
    pub warning: Option<&'a str>,
    /// The redirect URI the code goes to.
    pub redirect_uri: &'a str,
    /// The pending sign in.
    pub pending_id: &'a str,
}

/// True when a redirect URI goes to a website: http or https with a host.
/// Any other scheme opens an app on the person's device, whatever its
/// authority says.
fn is_web(u: &Url) -> bool {
    let web_scheme = matches!(u.scheme(), "http" | "https");
    u.host_str().is_some() && (web_scheme || cfg!(feature = "break_consent_app_scheme"))
}

/// Where a redirect URI sends the code: `host[:port]` for a website, and
/// `scheme://authority` (or `scheme:`) for an app's own scheme.
pub fn redirect_host(redirect_uri: &str) -> String {
    let Ok(u) = Url::parse(redirect_uri) else {
        return String::from("an address that could not be read");
    };
    let authority = u.host_str().map(|h| match u.port() {
        Some(p) => format!("{h}:{p}"),
        None => h.to_owned(),
    });
    match authority {
        Some(a) if is_web(&u) => a,
        Some(a) => format!("{}://{a}", u.scheme()),
        None => format!("{}:", u.scheme()),
    }
}

/// The sentence that says where the code goes.
fn destination(redirect_uri: &str) -> String {
    let shown = escape(&redirect_host(redirect_uri));
    match Url::parse(redirect_uri) {
        Ok(u) if is_web(&u) => {
            format!("<p>Its code will be sent to the host <strong>{shown}</strong>.</p>")
        }
        Ok(_) => format!(
            "<p>Its code will be sent to an app on this device, not to a website. \
The app opens addresses that start with <strong>{shown}</strong>.</p>"
        ),
        Err(_) => format!("<p>Its code will be sent to <strong>{shown}</strong>.</p>"),
    }
}

fn shown(s: &str) -> String {
    if cfg!(feature = "break_consent_escape") {
        s.to_owned()
    } else {
        escape(s)
    }
}

/// The consent page.
pub fn render(v: &ConsentView<'_>) -> String {
    let warning = v
        .warning
        .map(|w| format!("<p><strong>{}</strong></p>", escape(w)))
        .unwrap_or_default();
    let body = format!(
        "<h1>Connect {client} to {service}?</h1>\
<p>The app <strong>{client}</strong> asks to use your notes.</p>\
<p>{about}</p>\
{destination}\
{warning}\
<form method=\"post\" action=\"/authorize\">\
<input type=\"hidden\" name=\"pending\" value=\"{pending}\">\
<fieldset><legend>What may it do?</legend>\
<label><input type=\"radio\" name=\"scope\" value=\"read\" checked> Read notes only</label><br>\
<label><input type=\"radio\" name=\"scope\" value=\"write\"> Read and change notes</label>\
</fieldset>\
<p>Next you sign in with GitHub, so the server knows it is you.</p>\
<button type=\"submit\" name=\"decision\" value=\"approve\">Continue</button>\
<button type=\"submit\" name=\"decision\" value=\"cancel\">Cancel</button>\
</form>",
        client = shown(v.client_name),
        service = escape(v.service_name),
        about = escape(v.about),
        destination = destination(v.redirect_uri),
        pending = escape(v.pending_id),
    );
    page(&format!("Connect {}", v.client_name), &body)
}

/// The person's answer on the consent page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    /// The pending sign in it answers.
    pub pending_id: String,
    /// Continue to sign in (true) or cancel (false).
    pub approve: bool,
    /// The scope chosen. Read when cancelling.
    pub scope: Scope,
}

/// Reads the consent form's body. Anything but exactly `read` or `write`
/// for the scope, and `approve` or `cancel` for the decision, is refused.
pub fn parse_decision(body: &str) -> Result<Decision, &'static str> {
    let p = parse_params(body).map_err(|_| "a field was sent more than once")?;
    let pending_id = p
        .get("pending")
        .filter(|v| (16..=64).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric()))
        .ok_or("the form has no valid sign in id")?
        .clone();
    let approve = match p.get("decision").map(String::as_str) {
        Some("approve") => true,
        Some("cancel") => false,
        _ => return Err("the form has no decision"),
    };
    let scope = match p.get("scope").map(String::as_str) {
        Some("read") => Scope::Read,
        Some("write") => Scope::Write,
        _ if cfg!(feature = "break_consent_scope") => Scope::Write,
        None if !approve => Scope::Read,
        _ => return Err("the scope must be read or write"),
    };
    Ok(Decision {
        pending_id,
        approve,
        scope,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PENDING: &str = "abcdefghijklmnopqrstuvwxyz012345";

    fn view<'a>(name: &'a str, redirect: &'a str) -> ConsentView<'a> {
        ConsentView {
            service_name: "kb-template",
            client_name: name,
            about: "kb-template hasn't reviewed this app.",
            warning: Some("Approve only if you started connecting this app yourself, just now."),
            redirect_uri: redirect,
            pending_id: PENDING,
        }
    }

    #[test]
    fn consent_page_names_client_and_redirect_host() {
        let p = render(&view("Example Client", "https://client.example.test/cb"));
        assert!(p.contains("<strong>Example Client</strong>"), "{p}");
        assert!(p.contains("<strong>client.example.test</strong>"), "{p}");
        assert!(p.contains("value=\"read\" checked"), "{p}");
        assert!(p.contains("value=\"write\""), "{p}");
        assert!(p.contains(PENDING), "{p}");
        let local = render(&view("x", "http://127.0.0.1:8791/callback"));
        assert!(local.contains("<strong>127.0.0.1:8791</strong>"), "{local}");
        assert_eq!(redirect_host("cursor://anysphere/cb"), "cursor://anysphere");
        assert_eq!(redirect_host("com.example.app:/oauth"), "com.example.app:");
    }

    /// A redirect URI of an app's own scheme names no web host: the page
    /// shows the scheme with the authority and says it is an app on this
    /// device, never the authority alone as if it were a site.
    #[test]
    fn consent_page_shows_app_scheme_for_custom_redirect() {
        let p = render(&view("Example Client", "evilapp://claude.ai/cb"));
        assert!(p.contains("<strong>evilapp://claude.ai</strong>"), "{p}");
        assert!(p.contains("an app on this device"), "{p}");
        assert!(!p.contains("<strong>claude.ai</strong>"), "{p}");
        assert!(!p.contains("the host"), "{p}");
        let web = render(&view("Example Client", "https://client.example.test/cb"));
        assert!(!web.contains("an app on this device"), "{web}");
        let bare = render(&view("x", "com.example.app:/oauth"));
        assert!(bare.contains("<strong>com.example.app:</strong>"), "{bare}");
        assert!(bare.contains("an app on this device"), "{bare}");
    }

    #[test]
    fn consent_page_escapes_client_name() {
        let p = render(&view("<img src=x onerror=alert(1)>", "https://a.test/cb"));
        assert!(!p.contains("<img"), "{p}");
        assert!(p.contains("&lt;img"), "{p}");
    }

    #[test]
    fn decision_scope_must_be_read_or_write() {
        let d = parse_decision(&format!("pending={PENDING}&scope=write&decision=approve")).unwrap();
        assert_eq!((d.approve, d.scope), (true, Scope::Write));
        let d = parse_decision(&format!("pending={PENDING}&scope=read&decision=approve")).unwrap();
        assert_eq!(d.scope, Scope::Read);
        for bad in ["admin", "Write", "read write"] {
            let body = format!("pending={PENDING}&scope={bad}&decision=approve");
            assert!(parse_decision(&body).is_err(), "{bad}");
        }
        assert!(parse_decision(&format!("pending={PENDING}&decision=approve")).is_err());
        let c = parse_decision(&format!("pending={PENDING}&decision=cancel")).unwrap();
        assert!(!c.approve);
        assert!(parse_decision("pending=short&scope=read&decision=approve").is_err());
        assert!(parse_decision(&format!("pending={PENDING}&scope=read")).is_err());
        let twice = format!("pending={PENDING}&scope=read&scope=write&decision=approve");
        assert!(parse_decision(&twice).is_err());
    }
}
