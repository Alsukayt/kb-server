//! The OAuth client towards GitHub: who is signing in.
//!
//! The server sends the browser to GitHub's authorize page with no scope
//! (public profile only), exchanges the code at the callback for a user
//! token, reads `GET /user` once with it, and drops it. Only the permanent
//! numeric id and the login are kept, and only the id decides anything:
//! the allowed list and the identity map are keyed on it.
//!
//! The requests are built here and sent by the Worker. Under `wrangler dev`
//! a local only switch sends them to a simulated GitHub instead.

use crate::settings::Settings;
use serde_json::Value;

/// GitHub's web origin, for the authorize page and the token exchange.
pub const WEB: &str = "https://github.com";
/// GitHub's API origin, for reading the user.
pub const API: &str = "https://api.github.com";

/// The web origin to use: the local simulator when the switch is on.
pub fn web_base(s: &Settings) -> &str {
    s.local.github.as_deref().unwrap_or(WEB)
}

/// The API origin to use: the local simulator when the switch is on.
pub fn api_base(s: &Settings) -> &str {
    s.local.github.as_deref().unwrap_or(API)
}

/// GitHub's download host, where archive links point.
pub const DOWNLOAD: &str = "https://codeload.github.com/";

/// The URL an archive link is fetched from. Only a local run, with the
/// local only switch on, maps GitHub's download host to the simulator's
/// `/codeload/`; every other run fetches the link as GitHub gave it.
pub fn download_url(s: &Settings, url: &str) -> String {
    match download_map(s) {
        Some(to) => url.replacen(DOWNLOAD, &to, 1),
        None => url.to_owned(),
    }
}

/// What [`DOWNLOAD`] maps to: `<LOCAL_GITHUB>/codeload/` on a local run
/// with the switch on, else nothing. The switch is already refused off
/// loopback when the settings load; this checks again.
pub fn download_map(s: &Settings) -> Option<String> {
    let local = s.loopback || cfg!(feature = "break_github_download_local");
    let base = s.local.github.as_deref().filter(|_| local)?;
    Some(format!("{base}/codeload/"))
}

/// The callback GitHub sends the browser back to.
pub fn callback_url(s: &Settings) -> String {
    format!("{}/callback", s.base_url)
}

/// GitHub's authorize page for a pending sign in.
pub fn authorize_url(s: &Settings, state: &str) -> String {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.append_pair("client_id", &s.github_client_id)
        .append_pair("redirect_uri", &callback_url(s))
        .append_pair("state", state)
        .append_pair("allow_signup", "false");
    format!("{}/login/oauth/authorize?{}", web_base(s), q.finish())
}

/// The token exchange: URL and form body. The body holds the client
/// secret and the code; it is sent and never logged.
pub fn token_request(s: &Settings, code: &str) -> (String, String) {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.append_pair("client_id", &s.github_client_id)
        .append_pair("client_secret", s.github_client_secret.expose())
        .append_pair("code", code)
        .append_pair("redirect_uri", &callback_url(s));
    (
        format!("{}/login/oauth/access_token", web_base(s)),
        q.finish(),
    )
}

/// The user token from the token exchange's JSON answer.
pub fn token_from_answer(status: u16, body: &str) -> Option<String> {
    if status != 200 {
        return None;
    }
    let v: Value = serde_json::from_str(body).ok()?;
    let t = v.get("access_token")?.as_str()?;
    (!t.is_empty() && t.len() <= 255 && t.bytes().all(|b| b.is_ascii_graphic()))
        .then(|| t.to_owned())
}

/// The URL that answers who the user is.
pub fn user_url(s: &Settings) -> String {
    format!("{}/user", api_base(s))
}

/// Who signed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubUser {
    /// The permanent numeric id.
    pub id: u64,
    /// The login, for display only. It can change.
    pub login: String,
}

impl GitHubUser {
    /// The account string, `github:<id>`: what the allowed list and the
    /// identity map hold.
    pub fn account(&self) -> String {
        if cfg!(feature = "break_github_user_id") {
            return format!("github:{}", self.login);
        }
        format!("github:{}", self.id)
    }
}

/// True when the user may get a grant: the allowed list holds their
/// permanent id. Checked once, when the grant is issued.
pub fn allowed(s: &Settings, user: &GitHubUser) -> bool {
    cfg!(feature = "break_allowlist_id") || s.allowed.permits(&user.account())
}

/// The user from `GET /user`. The id must be a JSON number.
pub fn user_from_answer(status: u16, body: &str) -> Option<GitHubUser> {
    if status != 200 {
        return None;
    }
    let v: Value = serde_json::from_str(body).ok()?;
    let id = v.get("id")?.as_u64().filter(|i| *i > 0)?;
    let login = v.get("login")?.as_str()?.to_owned();
    Some(GitHubUser { id, login })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::{load, local};

    #[test]
    fn download_url_is_mapped_only_on_a_local_run() {
        let link = "https://codeload.github.com/o/r/legacy.tar.gz/abc?token=t";
        let mut m = local();
        m.insert(
            crate::settings::LOCAL_GITHUB,
            "http://127.0.0.1:8793".to_owned(),
        );
        let s = load(&m).unwrap();
        assert_eq!(
            download_url(&s, link),
            "http://127.0.0.1:8793/codeload/o/r/legacy.tar.gz/abc?token=t"
        );
        // Without the switch, the link is fetched as given.
        let s = load(&local()).unwrap();
        assert_eq!(download_url(&s, link), link);
        // A switch that reached settings off loopback never maps the link.
        let mut s = load(&m).unwrap();
        s.loopback = false;
        assert_eq!(download_url(&s, link), link);
    }

    #[test]
    fn authorize_url_carries_state_and_callback() {
        let s = load(&local()).unwrap();
        let u = authorize_url(&s, "st4te");
        assert!(
            u.starts_with("https://github.com/login/oauth/authorize?"),
            "{u}"
        );
        assert!(u.contains("state=st4te"), "{u}");
        assert!(
            u.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A8787%2Fcallback"),
            "{u}"
        );
        assert!(!u.contains("scope="), "{u}");
        assert!(!u.contains("local-test-client-secret"), "{u}");
    }

    #[test]
    fn user_is_read_by_permanent_id() {
        let u = user_from_answer(200, r#"{"login":"example-user","id":1000001}"#).unwrap();
        assert_eq!(u.account(), "github:1000001");
        assert_eq!(
            user_from_answer(200, r#"{"login":"x","id":"1000001"}"#),
            None
        );
        assert_eq!(user_from_answer(200, r#"{"login":"x"}"#), None);
        assert_eq!(user_from_answer(401, r#"{"login":"x","id":1}"#), None);
    }

    #[test]
    fn allowed_list_checks_permanent_id() {
        let s = load(&local()).unwrap();
        let ok = GitHubUser {
            id: 1_000_001,
            login: "renamed-user".into(),
        };
        assert!(allowed(&s, &ok));
        let other = GitHubUser {
            id: 1_000_002,
            login: "example-user".into(),
        };
        assert!(!allowed(&s, &other));
    }

    #[test]
    fn token_answer_is_checked() {
        assert_eq!(
            token_from_answer(200, r#"{"access_token":"gho_abc"}"#).as_deref(),
            Some("gho_abc")
        );
        assert_eq!(
            token_from_answer(200, r#"{"error":"bad_verification_code"}"#),
            None
        );
        assert_eq!(token_from_answer(200, r#"{"access_token":"a b"}"#), None);
        assert_eq!(token_from_answer(500, r#"{"access_token":"x"}"#), None);
    }
}
