//! The server's settings, read once per request from the platform's
//! variables and secrets.
//!
//! No mode without login: when a login setting is missing or wrong, the
//! Worker answers every request, discovery included, with 503 and the name
//! of the setting (never its value). That is how a Worker "refuses to
//! start": it has no start of its own, so it refuses to serve.
//!
//! Local only switches exist for the tests under `wrangler dev`: they send
//! a fetch to a local server instead of the real one, or open a route for
//! the native conformance run. Each is refused, and so the whole server is,
//! when `BASE_URL` is not a loopback address. A deploy that carried one by
//! mistake serves nothing.

use kb_core::{EncryptedFolders, FindPlan, MasterKey, Secret};
use std::fmt;
use url::{Host, Url};

/// The issuer, for example `https://kb.example.workers.dev`. Required.
pub const BASE_URL: &str = "BASE_URL";
/// The GitHub OAuth app's client id. Required.
pub const GITHUB_CLIENT_ID: &str = "GITHUB_CLIENT_ID";
/// The GitHub OAuth app's client secret. Required, a secret.
pub const GITHUB_CLIENT_SECRET: &str = "GITHUB_CLIENT_SECRET";
/// The accounts that may get a grant, by permanent id: `github:<number>`,
/// separated by commas. Required.
pub const ALLOWED_ACCOUNTS: &str = "ALLOWED_ACCOUNTS";
/// The notes repository, `owner/name`. Required.
pub const NOTES_REPOSITORY: &str = "NOTES_REPOSITORY";
/// The fine grained token for the notes repository. Required, a secret.
pub const NOTES_TOKEN: &str = "NOTES_TOKEN";
/// The branch of the notes. Optional, `main` when unset.
pub const NOTES_BRANCH: &str = "NOTES_BRANCH";
/// The commit author name. Optional, set together with the email.
pub const COMMIT_AUTHOR_NAME: &str = "COMMIT_AUTHOR_NAME";
/// The commit author email. Optional, set together with the name.
pub const COMMIT_AUTHOR_EMAIL: &str = "COMMIT_AUTHOR_EMAIL";
/// `on` turns dynamic client registration on. Off when unset.
pub const DYNAMIC_REGISTRATION: &str = "DYNAMIC_REGISTRATION";
/// The lowercase hex SHA-256 of the revoke key. Unset closes the revoke
/// route (404).
pub const REVOKE_KEY_SHA256: &str = "REVOKE_KEY_SHA256";
/// The master key of encrypted folders: `kbmk1_` and 43 base64url
/// characters. A secret. Optional, but required as soon as
/// KB_ENCRYPTED_FOLDERS lists a folder. It wraps each encrypted folder's
/// data key; without it those notes cannot be read again. When set, its
/// form is checked whether or not a folder is listed.
pub const KB_MASTER_KEY: &str = "KB_MASTER_KEY";
/// The owner's confirmation of a backup of the master key: the lowercase
/// hex SHA-256 of the key's text, computed from the backed up copy.
/// Optional: unset or wrong, every write into an encrypted folder is
/// refused (reads are not).
pub const KB_MASTER_KEY_BACKUP_SHA256: &str = "KB_MASTER_KEY_BACKUP_SHA256";
/// The encrypted folders: folder paths separated by commas, for example
/// `users/sample-user/personal`. Optional: unset or empty, no folder is
/// encrypted (encryption is off by default). Each listed folder needs its
/// `.sensitive` marker in git. A secret only (wrangler secret put), never
/// a variable and never in the repository's wrangler.toml: the list names
/// the private folders. The Worker cannot enforce this: a secret and a
/// `[vars]` value reach it as the same plain string (workers-rs reads both
/// the same way), so only the test of wrangler.toml
/// (`master_key_is_not_a_required_secret`) and docs/SETUP.md hold it.
pub const KB_ENCRYPTED_FOLDERS: &str = "KB_ENCRYPTED_FOLDERS";

/// How kb_find reads an area: `free` (the Workers Free plan: trees plus
/// blobs, small areas only) or `paid` (the Workers Paid plan: one archive
/// of the commit). Optional, `free` when unset. Set `paid` only on a
/// Worker that runs on the Paid plan: on the free plan the archive path
/// would pass the CPU limit and the platform would end the request.
pub const KB_FIND_PLAN: &str = "KB_FIND_PLAN";

/// Local only: `on` makes the cipher self test fail, so the scripted
/// client test can see the MCP endpoint refuse with 503.
pub const LOCAL_BREAK_SELF_TEST: &str = "LOCAL_BREAK_SELF_TEST";

/// Local only: `https://<origin>=http://127.0.0.1:<port>` sends metadata
/// documents of that https origin to a local http server.
pub const LOCAL_CIMD_MAP: &str = "LOCAL_CIMD_MAP";
/// Local only: `http://127.0.0.1:<port>`, a simulated GitHub standing in
/// for both https://github.com and https://api.github.com.
pub const LOCAL_GITHUB: &str = "LOCAL_GITHUB";
/// Local only: `on` opens the login store route for the native
/// conformance run.
pub const LOCAL_LOGIN_STORE_PROXY: &str = "LOCAL_LOGIN_STORE_PROXY";

/// Every setting the server refuses to run without.
pub const REQUIRED: [&str; 6] = [
    BASE_URL,
    GITHUB_CLIENT_ID,
    GITHUB_CLIENT_SECRET,
    ALLOWED_ACCOUNTS,
    NOTES_REPOSITORY,
    NOTES_TOKEN,
];

/// The settings worker/wrangler.toml declares under `[secrets] required`:
/// all of [`REQUIRED`], so a deploy fails early and names the missing one
/// (inbox 007, item 9).
pub const REQUIRED_SECRETS: [&str; 6] = REQUIRED;

/// Every local only switch.
pub const LOCAL_SWITCHES: [&str; 4] = [
    LOCAL_CIMD_MAP,
    LOCAL_GITHUB,
    LOCAL_LOGIN_STORE_PROXY,
    LOCAL_BREAK_SELF_TEST,
];

/// Why the settings were refused. Names the setting, never its value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsError {
    /// The setting.
    pub setting: &'static str,
    /// What is wrong with it.
    pub problem: &'static str,
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the setting {} {}", self.setting, self.problem)
    }
}

impl std::error::Error for SettingsError {}

fn refuse<T>(setting: &'static str, problem: &'static str) -> Result<T, SettingsError> {
    Err(SettingsError { setting, problem })
}

/// The local only switches that are on. All `None` and false in production.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalSwitches {
    /// An https origin and the local http server that serves its documents.
    pub cimd_map: Option<(String, String)>,
    /// The local server standing in for GitHub.
    pub github: Option<String>,
    /// The login store route for the native conformance run.
    pub login_store_proxy: bool,
    /// The cipher self test is made to fail.
    pub break_self_test: bool,
}

/// The accounts that may get a grant, by permanent id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowedAccounts(Vec<String>);

impl AllowedAccounts {
    /// True when the account `github:<id>` is on the list. The login name
    /// is never compared: it can change hands, the id cannot.
    pub fn permits(&self, account: &str) -> bool {
        self.0.iter().any(|a| a == account)
    }

    /// The accounts, in the order given.
    pub fn accounts(&self) -> &[String] {
        &self.0
    }
}

/// The settings, checked.
#[derive(Clone, Debug)]
pub struct Settings {
    /// The issuer, with no trailing slash.
    pub base_url: String,
    /// True when the issuer is a loopback address (a local run).
    pub loopback: bool,
    /// The GitHub OAuth app's client id.
    pub github_client_id: String,
    /// The GitHub OAuth app's client secret.
    pub github_client_secret: Secret,
    /// The accounts that may get a grant.
    pub allowed: AllowedAccounts,
    /// The owner of the notes repository.
    pub notes_owner: String,
    /// The name of the notes repository.
    pub notes_repo: String,
    /// The branch of the notes.
    pub notes_branch: String,
    /// The repository token.
    pub notes_token: Secret,
    /// The commit author, name and email, when set.
    pub author: Option<(String, String)>,
    /// True when dynamic client registration is on.
    pub dynamic_registration: bool,
    /// The SHA-256 of the revoke key, when the revoke route is open.
    pub revoke_key_sha256: Option<String>,
    /// The master key of encrypted folders, when set. Its `Debug` shows the
    /// length only.
    pub master_key: Option<MasterKey>,
    /// The folders listed in KB_ENCRYPTED_FOLDERS.
    pub encrypted_folders: EncryptedFolders,
    /// The backup digest the owner set, when set: 64 lowercase hex digits.
    /// Compared by the core ([`kb_core::KeyState`]).
    pub master_key_backup_sha256: Option<String>,
    /// How kb_find reads an area (KB_FIND_PLAN).
    pub find_plan: FindPlan,
    /// The local only switches.
    pub local: LocalSwitches,
}

/// True when `url` names this computer: localhost, 127.0.0.0/8 or ::1.
pub fn is_loopback_url(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// A local http server address: `http://<loopback>:<port>`, no path.
fn local_http(v: &str) -> Option<String> {
    let u = Url::parse(v).ok()?;
    let ok = u.scheme() == "http"
        && is_loopback_url(&u)
        && u.path() == "/"
        && u.query().is_none()
        && u.fragment().is_none()
        && u.username().is_empty();
    ok.then(|| v.trim_end_matches('/').to_owned())
}

impl Settings {
    /// Reads and checks every setting through `get`, which returns a
    /// variable or a secret by name. An empty value counts as missing.
    pub fn load(get: impl Fn(&str) -> Option<String>) -> Result<Self, SettingsError> {
        let get = |name: &str| {
            get(name)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        let mut required = std::collections::HashMap::new();
        for name in REQUIRED {
            match get(name) {
                Some(v) => {
                    required.insert(name, v);
                }
                None if cfg!(feature = "break_settings_required") => {
                    required.insert(name, String::from("unset"));
                }
                None => return refuse(name, "is missing"),
            }
        }
        let value = |name: &str| required.get(name).cloned().unwrap_or_default();

        let base = value(BASE_URL);
        let Ok(url) = Url::parse(&base) else {
            return refuse(BASE_URL, "is not a URL");
        };
        let loopback = is_loopback_url(&url);
        let scheme_ok = url.scheme() == "https" || (url.scheme() == "http" && loopback);
        if !scheme_ok && !cfg!(feature = "break_settings_base_url") {
            return refuse(BASE_URL, "must be https (http only on a loopback address)");
        }
        if url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
        {
            return refuse(
                BASE_URL,
                "must be an origin with no path, query or fragment",
            );
        }
        let base_url = url.as_str().trim_end_matches('/').to_owned();

        let mut local = LocalSwitches::default();
        for name in LOCAL_SWITCHES {
            if get(name).is_some() && !loopback && !cfg!(feature = "break_settings_local_switch") {
                return refuse(
                    name,
                    "is a local only switch and BASE_URL is not a loopback address",
                );
            }
        }
        if let Some(v) = get(LOCAL_CIMD_MAP) {
            let Some((from, to)) = v.split_once('=') else {
                return refuse(
                    LOCAL_CIMD_MAP,
                    "must be https://<origin>=http://127.0.0.1:<port>",
                );
            };
            let from_ok = Url::parse(from).is_ok_and(|u| u.scheme() == "https" && u.path() == "/");
            let Some(to) = local_http(to).filter(|_| from_ok) else {
                return refuse(
                    LOCAL_CIMD_MAP,
                    "must be https://<origin>=http://127.0.0.1:<port>",
                );
            };
            local.cimd_map = Some((from.trim_end_matches('/').to_owned(), to));
        }
        if let Some(v) = get(LOCAL_GITHUB) {
            let Some(to) = local_http(&v) else {
                return refuse(LOCAL_GITHUB, "must be http://127.0.0.1:<port>");
            };
            local.github = Some(to);
        }
        if let Some(v) = get(LOCAL_LOGIN_STORE_PROXY) {
            if v != "on" {
                return refuse(LOCAL_LOGIN_STORE_PROXY, "must be on or unset");
            }
            local.login_store_proxy = true;
        }
        if let Some(v) = get(LOCAL_BREAK_SELF_TEST) {
            if v != "on" {
                return refuse(LOCAL_BREAK_SELF_TEST, "must be on or unset");
            }
            local.break_self_test = true;
        }

        let mut allowed = Vec::new();
        for a in value(ALLOWED_ACCOUNTS)
            .split(',')
            .map(str::trim)
            .filter(|a| !a.is_empty())
        {
            let permanent = a.strip_prefix("github:").is_some_and(|id| {
                !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
            });
            if !permanent && !cfg!(feature = "break_settings_allowed_ids") {
                return refuse(
                    ALLOWED_ACCOUNTS,
                    "must hold permanent account ids such as github:1000001, not login names",
                );
            }
            allowed.push(a.to_owned());
        }
        if allowed.is_empty() {
            return refuse(ALLOWED_ACCOUNTS, "names no account");
        }

        let repository = value(NOTES_REPOSITORY);
        let Some((owner, repo)) = repository.split_once('/') else {
            return refuse(NOTES_REPOSITORY, "must be owner/name");
        };
        if owner.is_empty() || repo.is_empty() || repo.contains('/') {
            return refuse(NOTES_REPOSITORY, "must be owner/name");
        }
        let notes_branch = get(NOTES_BRANCH).unwrap_or_else(|| "main".to_owned());

        let author = match (get(COMMIT_AUTHOR_NAME), get(COMMIT_AUTHOR_EMAIL)) {
            (Some(n), Some(e)) => Some((n, e)),
            (None, None) => None,
            (Some(_), None) => {
                return refuse(COMMIT_AUTHOR_EMAIL, "is missing while the name is set");
            }
            (None, Some(_)) => {
                return refuse(COMMIT_AUTHOR_NAME, "is missing while the email is set");
            }
        };

        let dynamic_registration = match get(DYNAMIC_REGISTRATION).as_deref() {
            None => cfg!(feature = "break_settings_registration_default"),
            Some("on") => true,
            Some("off") => false,
            Some(_) => return refuse(DYNAMIC_REGISTRATION, "must be on, off or unset"),
        };

        let revoke_key_sha256 = match get(REVOKE_KEY_SHA256) {
            None => None,
            Some(h)
                if h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
            {
                Some(h)
            }
            Some(_) => return refuse(REVOKE_KEY_SHA256, "must be 64 lowercase hex digits"),
        };

        let encrypted_folders = match get(KB_ENCRYPTED_FOLDERS) {
            None => EncryptedFolders::none(),
            Some(v) => match EncryptedFolders::parse(&v) {
                Ok(f) => f,
                Err(e) => return refuse(KB_ENCRYPTED_FOLDERS, e.0),
            },
        };
        let master_key = match get(KB_MASTER_KEY).map(|v| MasterKey::parse(&v)) {
            None if !encrypted_folders.is_empty()
                && !cfg!(feature = "break_settings_master_key_needed") =>
            {
                return refuse(
                    KB_MASTER_KEY,
                    "is missing while KB_ENCRYPTED_FOLDERS lists folders",
                );
            }
            None => None,
            Some(Ok(k)) => Some(k),
            Some(Err(_)) if cfg!(feature = "break_settings_master_key_form") => {
                Some(MasterKey::from_bytes([0; 32]))
            }
            Some(Err(_)) => {
                return refuse(
                    KB_MASTER_KEY,
                    "is not a master key: kbmk1_ followed by 43 base64url characters",
                );
            }
        };
        let master_key_backup_sha256 = match get(KB_MASTER_KEY_BACKUP_SHA256) {
            None => None,
            Some(h)
                if h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
            {
                Some(h)
            }
            Some(_) if cfg!(feature = "break_settings_master_key_digest") => None,
            Some(_) => {
                return refuse(
                    KB_MASTER_KEY_BACKUP_SHA256,
                    "must be 64 lowercase hex digits",
                );
            }
        };

        let find_plan = match get(KB_FIND_PLAN).as_deref() {
            None => FindPlan::Free,
            Some(v) if cfg!(feature = "break_settings_find_plan") => {
                FindPlan::parse(v).unwrap_or(FindPlan::Paid)
            }
            Some(v) => match FindPlan::parse(v) {
                Some(p) => p,
                None => return refuse(KB_FIND_PLAN, "must be free, paid or unset"),
            },
        };

        Ok(Self {
            base_url,
            loopback,
            github_client_id: value(GITHUB_CLIENT_ID),
            github_client_secret: Secret::new(value(GITHUB_CLIENT_SECRET)),
            allowed: AllowedAccounts(allowed),
            notes_owner: owner.to_owned(),
            notes_repo: repo.to_owned(),
            notes_branch,
            notes_token: Secret::new(value(NOTES_TOKEN)),
            author,
            dynamic_registration,
            revoke_key_sha256,
            master_key,
            encrypted_folders,
            master_key_backup_sha256,
            find_plan,
            local,
        })
    }

    /// The MCP endpoint, the one resource tokens are issued for.
    pub fn mcp_resource(&self) -> String {
        format!("{}/mcp", self.base_url)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Complete local settings, with invented values.
    pub(crate) fn local() -> HashMap<&'static str, String> {
        HashMap::from([
            (BASE_URL, "http://127.0.0.1:8787".to_owned()),
            (GITHUB_CLIENT_ID, "Iv1.localtestclient".to_owned()),
            (GITHUB_CLIENT_SECRET, "local-test-client-secret".to_owned()),
            (ALLOWED_ACCOUNTS, "github:1000001".to_owned()),
            (NOTES_REPOSITORY, "example-owner/example-notes".to_owned()),
            (NOTES_TOKEN, "local-test-notes-token".to_owned()),
            (KB_MASTER_KEY, TEST_MASTER_KEY.to_owned()),
        ])
    }

    /// An invented master key for the tests only: 32 bytes, all zero.
    pub(crate) const TEST_MASTER_KEY: &str = "kbmk1_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    /// A listing of encrypted folders for the tests.
    const LISTED: &str = "users/sample-user/personal, users/sample-user/vault";

    // Review of slice 8, finding 10: the key's form and the digest's form
    // are two guards, each with its own test.
    #[test]
    fn master_key_setting_form_is_checked() {
        let s = load(&local()).unwrap();
        assert_eq!(
            s.master_key.as_ref().map(MasterKey::to_text).as_deref(),
            Some(TEST_MASTER_KEY)
        );
        assert_eq!(s.master_key_backup_sha256, None);
        let bad_keys = [
            "kbmk1_AAAA",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "kbmk1_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA+",
            "kbmk1_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB",
        ];
        for bad in bad_keys {
            for listed in ["", LISTED] {
                let m = with(
                    with(local(), KB_MASTER_KEY, bad),
                    KB_ENCRYPTED_FOLDERS,
                    listed,
                );
                let e = load(&m).unwrap_err();
                assert_eq!(e.setting, KB_MASTER_KEY, "{bad} listed {listed:?}");
                assert!(!e.to_string().contains(bad), "{e}");
            }
        }
    }

    #[test]
    fn backup_digest_setting_form_is_checked() {
        let digest = "0123456789abcdef".repeat(4);
        let s = load(&with(local(), KB_MASTER_KEY_BACKUP_SHA256, &digest)).unwrap();
        assert_eq!(s.master_key_backup_sha256.as_deref(), Some(digest.as_str()));
        for bad in ["0123", &digest.to_uppercase(), &format!("{digest}0")] {
            let e = load(&with(local(), KB_MASTER_KEY_BACKUP_SHA256, bad)).unwrap_err();
            assert_eq!(e.setting, KB_MASTER_KEY_BACKUP_SHA256, "{bad}");
        }
    }

    // Findings 2, 3 and 11: encryption is opted in through
    // KB_ENCRYPTED_FOLDERS, and the master key is needed only then.
    #[test]
    fn master_key_is_optional_without_encrypted_folders() {
        let mut m = local();
        m.remove(KB_MASTER_KEY);
        let s = load(&m).unwrap();
        assert!(s.master_key.is_none());
        assert!(s.encrypted_folders.is_empty());
        let s = load(&with(m, KB_ENCRYPTED_FOLDERS, "  ")).unwrap();
        assert!(s.encrypted_folders.is_empty());
    }

    #[test]
    fn encrypted_folders_need_a_master_key() {
        let mut m = with(local(), KB_ENCRYPTED_FOLDERS, LISTED);
        let s = load(&m).unwrap();
        assert_eq!(
            s.encrypted_folders.folders(),
            ["users/sample-user/personal", "users/sample-user/vault"]
        );
        assert!(s.master_key.is_some());
        m.remove(KB_MASTER_KEY);
        let e = load(&m).unwrap_err();
        assert_eq!(e.setting, KB_MASTER_KEY);
        assert!(e.to_string().contains(KB_ENCRYPTED_FOLDERS), "{e}");
    }

    #[test]
    fn encrypted_folders_setting_is_checked() {
        for bad in [
            "/users/x",
            "Users/Sample-Private-9f2e",
            "a,,b",
            "a,a/b",
            ".kb",
        ] {
            let e = load(&with(local(), KB_ENCRYPTED_FOLDERS, bad)).unwrap_err();
            assert_eq!(e.setting, KB_ENCRYPTED_FOLDERS, "{bad}");
            assert!(!e.to_string().contains("9f2e"), "{e}");
        }
    }

    #[test]
    fn master_key_is_not_a_required_secret() {
        assert!(!REQUIRED.contains(&KB_MASTER_KEY));
        assert!(!REQUIRED_SECRETS.contains(&KB_MASTER_KEY));
        let w: toml::Table = toml::from_str(include_str!("../worker/wrangler.toml")).unwrap();
        let declared = w["secrets"]["required"].as_array().unwrap();
        let vars = w["vars"].as_table().unwrap();
        for name in [
            KB_MASTER_KEY,
            KB_MASTER_KEY_BACKUP_SHA256,
            KB_ENCRYPTED_FOLDERS,
        ] {
            assert!(!declared.iter().any(|v| v.as_str() == Some(name)), "{name}");
            assert!(!vars.contains_key(name), "{name} is in [vars]");
        }
    }

    #[test]
    fn self_test_switch_must_be_on_or_unset() {
        let s = load(&with(local(), LOCAL_BREAK_SELF_TEST, "on")).unwrap();
        assert!(s.local.break_self_test);
        let e = load(&with(local(), LOCAL_BREAK_SELF_TEST, "yes")).unwrap_err();
        assert_eq!(e.setting, LOCAL_BREAK_SELF_TEST);
        assert!(!load(&local()).unwrap().local.break_self_test);
    }

    #[test]
    fn settings_give_the_core_the_key_and_the_backup_digest() {
        use kb_core::crypto::{RustCipher, block_on};
        use kb_core::encrypted::{Backup, KeyState, backup_digest};
        let c = RustCipher::counter(1);
        let s = load(&local()).unwrap();
        let d = block_on(backup_digest(&c, s.master_key.as_ref().unwrap())).unwrap();
        let state = |s: &Settings| {
            let k = block_on(KeyState::new(
                &c,
                s.master_key.clone(),
                s.master_key_backup_sha256.as_deref(),
            ))
            .unwrap();
            k.status().backup
        };
        assert_eq!(state(&s), Backup::NotSet);
        let s = load(&with(local(), KB_MASTER_KEY_BACKUP_SHA256, &d)).unwrap();
        assert_eq!(state(&s), Backup::Confirmed);
        let other = "ab".repeat(32);
        let s = load(&with(local(), KB_MASTER_KEY_BACKUP_SHA256, &other)).unwrap();
        assert_eq!(state(&s), Backup::Mismatch);
    }

    pub(crate) fn load(m: &HashMap<&'static str, String>) -> Result<Settings, SettingsError> {
        Settings::load(|n| m.get(n).cloned())
    }

    pub(crate) fn with(
        mut m: HashMap<&'static str, String>,
        k: &'static str,
        v: &str,
    ) -> HashMap<&'static str, String> {
        m.insert(k, v.to_owned());
        m
    }

    #[test]
    fn settings_refuse_missing_login_settings() {
        assert!(load(&local()).is_ok());
        for name in REQUIRED {
            let mut m = local();
            m.remove(name);
            assert_eq!(load(&m).unwrap_err().setting, name, "{name}");
            let m = with(local(), name, "   ");
            assert_eq!(load(&m).unwrap_err().setting, name, "{name} blank");
        }
    }

    #[test]
    fn settings_errors_never_hold_values() {
        let m = with(local(), NOTES_REPOSITORY, "no-slash-token-like-value");
        let e = load(&m).unwrap_err().to_string();
        assert!(!e.contains("no-slash-token-like-value"), "{e}");
        assert!(e.contains(NOTES_REPOSITORY), "{e}");
    }

    #[test]
    fn base_url_must_be_https_or_loopback() {
        assert!(load(&with(local(), BASE_URL, "https://kb.example.test")).is_ok());
        assert!(load(&with(local(), BASE_URL, "http://localhost:8787")).is_ok());
        let e = load(&with(local(), BASE_URL, "http://kb.example.test")).unwrap_err();
        assert_eq!(e.setting, BASE_URL);
        assert!(load(&with(local(), BASE_URL, "https://kb.example.test/sub")).is_err());
        assert!(load(&with(local(), BASE_URL, "https://kb.example.test/?a=1")).is_err());
    }

    #[test]
    fn local_switches_refused_off_loopback() {
        let values = [
            (
                LOCAL_CIMD_MAP,
                "https://client.kb-local.test=http://127.0.0.1:8790",
            ),
            (LOCAL_GITHUB, "http://127.0.0.1:8793"),
            (LOCAL_LOGIN_STORE_PROXY, "on"),
            (LOCAL_BREAK_SELF_TEST, "on"),
        ];
        for (name, v) in values {
            let on_loopback = with(local(), name, v);
            assert!(load(&on_loopback).is_ok(), "{name} on loopback");
            let remote = with(with(local(), name, v), BASE_URL, "https://kb.example.test");
            assert_eq!(
                load(&remote).unwrap_err().setting,
                name,
                "{name} off loopback"
            );
        }
        assert_eq!(values.len(), LOCAL_SWITCHES.len());
    }

    #[test]
    fn local_switches_must_point_at_loopback() {
        let m = with(local(), LOCAL_GITHUB, "http://api.example.test:8793");
        assert_eq!(load(&m).unwrap_err().setting, LOCAL_GITHUB);
        let m = with(
            local(),
            LOCAL_CIMD_MAP,
            "https://a.test=http://10.0.0.1:8790",
        );
        assert_eq!(load(&m).unwrap_err().setting, LOCAL_CIMD_MAP);
        let s = load(&local()).unwrap();
        assert_eq!(s.local, LocalSwitches::default());
    }

    #[test]
    fn find_plan_is_free_unless_set_to_paid() {
        assert_eq!(load(&local()).unwrap().find_plan, FindPlan::Free);
        let s = load(&with(local(), KB_FIND_PLAN, "paid")).unwrap();
        assert_eq!(s.find_plan, FindPlan::Paid);
        let s = load(&with(local(), KB_FIND_PLAN, "free")).unwrap();
        assert_eq!(s.find_plan, FindPlan::Free);
        for bad in ["Paid", "pro", "on", "paid plan"] {
            let e = load(&with(local(), KB_FIND_PLAN, bad)).unwrap_err();
            assert_eq!(e.setting, KB_FIND_PLAN, "{bad}");
        }
    }
    #[test]
    fn dynamic_registration_off_by_default() {
        assert!(!load(&local()).unwrap().dynamic_registration);
        assert!(
            load(&with(local(), DYNAMIC_REGISTRATION, "on"))
                .unwrap()
                .dynamic_registration
        );
        assert!(load(&with(local(), DYNAMIC_REGISTRATION, "yes")).is_err());
    }

    #[test]
    fn allowed_accounts_are_permanent_ids() {
        let s = load(&with(
            local(),
            ALLOWED_ACCOUNTS,
            "github:1000001, github:42",
        ))
        .unwrap();
        assert!(s.allowed.permits("github:42"));
        assert!(!s.allowed.permits("github:4"));
        let e = load(&with(local(), ALLOWED_ACCOUNTS, "example-user")).unwrap_err();
        assert_eq!(e.setting, ALLOWED_ACCOUNTS);
        assert!(load(&with(local(), ALLOWED_ACCOUNTS, "github:12a")).is_err());
        assert!(load(&with(local(), ALLOWED_ACCOUNTS, " , ")).is_err());
    }

    #[test]
    fn author_needs_name_and_email() {
        let m = with(local(), COMMIT_AUTHOR_NAME, "Example Author");
        assert_eq!(load(&m).unwrap_err().setting, COMMIT_AUTHOR_EMAIL);
        let m = with(m, COMMIT_AUTHOR_EMAIL, "author@example.test");
        assert!(load(&m).unwrap().author.is_some());
    }

    #[test]
    fn wrangler_declares_every_required_setting_as_a_secret() {
        let w: toml::Table = toml::from_str(include_str!("../worker/wrangler.toml")).unwrap();
        let declared: Vec<&str> = w["secrets"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        let mut want = REQUIRED_SECRETS.to_vec();
        let mut got = declared.clone();
        want.sort_unstable();
        got.sort_unstable();
        assert_eq!(got, want);
        let vars = w["vars"].as_table().unwrap();
        for name in REQUIRED.iter().chain(LOCAL_SWITCHES.iter()) {
            assert!(!vars.contains_key(*name), "{name} is in [vars]");
        }
    }

    #[test]
    fn settings_debug_hides_secrets() {
        let s = load(&local()).unwrap();
        let d = format!("{s:?}");
        assert!(!d.contains("local-test-client-secret"), "{d}");
        assert!(!d.contains("local-test-notes-token"), "{d}");
        assert!(!d.contains(&TEST_MASTER_KEY[6..]), "{d}");
    }
}
