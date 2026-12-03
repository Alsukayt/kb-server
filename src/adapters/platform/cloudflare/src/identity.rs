//! The identity map: which folder under users/ belongs to which account.
//!
//! Path: `.kb/identities.toml` in the notes repository. A folder whose name
//! starts with a dot is outside the read and write path rules of every
//! tool, so no tool can read or change the map; the platform reads it
//! through the storage adapter directly, once, when a grant is issued.
//!
//! Format:
//!
//! ```toml
//! version = 1
//!
//! [[person]]
//! account = "github:1000001"   # provider and permanent numeric id
//! folder = "sample-user"       # users/sample-user/
//! ```
//!
//! Keys by the permanent id, never the login name, so a renamed account
//! keeps its folder. Room for a second kind of identity: a later version
//! adds `[[agent_team]]` tables (an agent team signs in like a person, and
//! its folder lies outside users/). Version 1 reads `[[person]]` only and
//! ignores other tables, so a map written for version 2 still loads.

use crate::grant::{valid_account, valid_folder};
use serde::Deserialize;
use std::collections::HashSet;
use std::fmt;

/// Where the map lives in the notes repository.
pub const PATH: &str = ".kb/identities.toml";

/// The format version this code reads.
pub const VERSION: i64 = 1;

/// Why the map was refused. Never quotes the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MapError {
    /// Not TOML, or not the expected shape.
    Unreadable,
    /// A version this code does not read.
    Version,
    /// An account that is not `github:<digits>`.
    Account,
    /// A folder the core would not accept as a person's folder.
    Folder,
    /// One account listed twice.
    DuplicateAccount,
    /// One folder given to two accounts.
    DuplicateFolder,
}

impl fmt::Display for MapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            MapError::Unreadable => "the identity map is not readable TOML of the expected shape",
            MapError::Version => "the identity map has a version this server does not read",
            MapError::Account => "the identity map names an account that is not github:<number>",
            MapError::Folder => "the identity map names a folder that is not one lowercase name",
            MapError::DuplicateAccount => "the identity map lists one account twice",
            MapError::DuplicateFolder => "the identity map gives one folder to two accounts",
        })
    }
}

#[derive(Deserialize)]
struct Raw {
    version: i64,
    #[serde(default)]
    person: Vec<RawPerson>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPerson {
    account: String,
    folder: String,
}

/// The map, checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityMap {
    people: Vec<(String, String)>,
}

impl IdentityMap {
    /// Reads and checks the map.
    pub fn parse(text: &str) -> Result<Self, MapError> {
        let raw: Raw = toml::from_str(text).map_err(|_| MapError::Unreadable)?;
        if raw.version != VERSION {
            return Err(MapError::Version);
        }
        let mut accounts = HashSet::new();
        let mut folders = HashSet::new();
        let mut people = Vec::new();
        for p in raw.person {
            if !valid_account(&p.account) {
                return Err(MapError::Account);
            }
            if !valid_folder(&p.folder) && !cfg!(feature = "break_identity_folder") {
                return Err(MapError::Folder);
            }
            let dup_account = !accounts.insert(p.account.clone());
            let dup_folder = !folders.insert(p.folder.clone());
            if !cfg!(feature = "break_identity_duplicates") {
                if dup_account {
                    return Err(MapError::DuplicateAccount);
                }
                if dup_folder {
                    return Err(MapError::DuplicateFolder);
                }
            }
            people.push((p.account, p.folder));
        }
        Ok(Self { people })
    }

    /// The folder of `account` (`github:<id>`), or `None`.
    pub fn folder_of(&self, account: &str) -> Option<&str> {
        self.people
            .iter()
            .find(|(a, _)| a == account)
            .map(|(_, f)| f.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP: &str = r#"
version = 1

[[person]]
account = "github:1000001"
folder = "sample-user"

[[person]]
account = "github:1000002"
folder = "other-user"

# Version 2 tables are ignored by version 1.
[[agent_team]]
name = "ops"
folder = "teams/ops"
"#;

    #[test]
    fn identity_map_maps_permanent_ids_to_folders() {
        let m = IdentityMap::parse(MAP).unwrap();
        assert_eq!(m.folder_of("github:1000001"), Some("sample-user"));
        assert_eq!(m.folder_of("github:1000002"), Some("other-user"));
        assert_eq!(m.folder_of("github:1000003"), None);
        assert_eq!(m.folder_of("sample-user"), None);
    }

    #[test]
    fn identity_map_refuses_duplicates() {
        let two_accounts = "version = 1\n[[person]]\naccount = \"github:1\"\nfolder = \"a\"\n[[person]]\naccount = \"github:1\"\nfolder = \"b\"\n";
        assert_eq!(
            IdentityMap::parse(two_accounts),
            Err(MapError::DuplicateAccount)
        );
        let two_folders = "version = 1\n[[person]]\naccount = \"github:1\"\nfolder = \"a\"\n[[person]]\naccount = \"github:2\"\nfolder = \"a\"\n";
        assert_eq!(
            IdentityMap::parse(two_folders),
            Err(MapError::DuplicateFolder)
        );
    }

    #[test]
    fn identity_map_refuses_bad_entries() {
        let p = |a: &str, f: &str| {
            format!("version = 1\n[[person]]\naccount = \"{a}\"\nfolder = \"{f}\"\n")
        };
        assert_eq!(
            IdentityMap::parse(&p("example-user", "a")),
            Err(MapError::Account)
        );
        assert_eq!(
            IdentityMap::parse(&p("github:1", "Users/A")),
            Err(MapError::Folder)
        );
        assert_eq!(
            IdentityMap::parse(&p("github:1", "../x")),
            Err(MapError::Folder)
        );
        assert_eq!(
            IdentityMap::parse(&p("github:1", "archive")),
            Err(MapError::Folder)
        );
        assert_eq!(IdentityMap::parse("version = 2\n"), Err(MapError::Version));
        assert_eq!(IdentityMap::parse("not toml ["), Err(MapError::Unreadable));
        let extra =
            "version = 1\n[[person]]\naccount = \"github:1\"\nfolder = \"a\"\nlogin = \"x\"\n";
        assert_eq!(IdentityMap::parse(extra), Err(MapError::Unreadable));
    }
}
