//! What a grant records, and how it travels inside the oauth-provider crate.
//!
//! The crate stores a subject string and a scope string with every code and
//! token, and gives both back when a token is verified. The grant uses them:
//!
//! - subject: `github:<permanent id>;<folder>`. The account by its
//!   permanent id, and the person's folder under users/, resolved from the
//!   identity map when the grant was issued. A later change to the map
//!   reaches a grant only when the person connects again.
//! - scope: exactly `read` or `write`, the person's choice on the consent
//!   page.
//!
//! Every request with a token rebuilds the grant from these two strings,
//! and refuses a token whose strings do not parse.

use kb_core::Scope;

/// The scope string of a read grant.
pub const READ: &str = "read";
/// The scope string of a write grant.
pub const WRITE: &str = "write";

/// A grant: who, which folder, read or write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    /// The account, `github:<permanent id>`.
    pub account: String,
    /// The person's folder under users/.
    pub folder: String,
    /// Read or write.
    pub scope: Scope,
}

/// The scope string for a scope.
pub fn scope_str(scope: Scope) -> &'static str {
    match scope {
        Scope::Read => READ,
        Scope::Write => WRITE,
    }
}

/// True when `account` is `github:` followed by 1 to 20 digits.
pub fn valid_account(account: &str) -> bool {
    account
        .strip_prefix("github:")
        .is_some_and(|id| (1..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()))
}

/// True when `folder` is one lowercase segment the core accepts as a
/// caller folder.
pub fn valid_folder(folder: &str) -> bool {
    kb_core::Caller::new(folder, Scope::Read, "check", "check").is_ok()
}

impl Grant {
    /// The subject string stored with the grant.
    pub fn subject(&self) -> String {
        format!("{};{}", self.account, self.folder)
    }

    /// The prefix every subject of `account` starts with, for the revoke
    /// command.
    pub fn subject_prefix(account: &str) -> String {
        format!("{account};")
    }

    /// Rebuilds a grant from a verified token's subject and scopes. `None`
    /// when either does not parse.
    pub fn from_token(subject: &str, scopes: &[String]) -> Option<Self> {
        let (account, folder) = subject.split_once(';')?;
        let checked = valid_account(account) && valid_folder(folder);
        if !checked && !cfg!(feature = "break_grant_subject") {
            return None;
        }
        let scope = match scopes {
            [s] if s == READ => Scope::Read,
            [s] if s == WRITE => Scope::Write,
            _ if cfg!(feature = "break_grant_scope") => Scope::Write,
            _ => return None,
        };
        Some(Self {
            account: account.to_owned(),
            folder: folder.to_owned(),
            scope,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn grant_round_trips() {
        let g = Grant {
            account: "github:1000001".into(),
            folder: "sample-user".into(),
            scope: Scope::Read,
        };
        assert_eq!(g.subject(), "github:1000001;sample-user");
        assert_eq!(
            Grant::from_token(&g.subject(), &s(&["read"])),
            Some(g.clone())
        );
        let w = Grant::from_token(&g.subject(), &s(&["write"])).unwrap();
        assert_eq!(w.scope, Scope::Write);
    }

    #[test]
    fn grant_subject_must_parse() {
        for bad in [
            "github:1000001",
            "github:abc;sample-user",
            "example-user;sample-user",
            "github:1000001;Sample",
            "github:1000001;a/b",
            "github:1000001;",
            "github:1000001;archive",
        ] {
            assert_eq!(Grant::from_token(bad, &s(&["read"])), None, "{bad}");
        }
    }

    #[test]
    fn grant_scope_must_be_read_or_write() {
        let sub = "github:1000001;sample-user";
        for bad in [
            &[][..],
            &["mcp"],
            &["read", "write"],
            &["Write"],
            &["write", "mcp"],
        ] {
            assert_eq!(Grant::from_token(sub, &s(bad)), None, "{bad:?}");
        }
    }
}
