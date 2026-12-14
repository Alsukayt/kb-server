//! What the platform tells the core about the server itself, for
//! kb_status: the build marker and the repository credential.

use std::fmt;

/// A secret value, such as the repository token. It has no `Display`, and
/// its `Debug` output shows only its length, so no format string can print
/// it by mistake. [`Secret::expose`] is the one way to read it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps a secret read from the platform's secret store.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The value, for the one place that must send it, such as the storage
    /// adapter's request header.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The length in bytes.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// True when the value is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if cfg!(feature = "break_debug_redaction") {
            return f.debug_tuple("Secret").field(&self.0).finish();
        }
        write!(f, "Secret({} bytes)", self.0.len())
    }
}

/// Facts about the running server, given by the platform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerInfo {
    /// The build marker, for example the release number and the commit the
    /// Worker was built from.
    pub build: String,
    /// The repository credential, or `None` when it is not set.
    pub credential: Option<Secret>,
    /// How kb_find reads an area: the setting KB_FIND_PLAN.
    pub find_plan: crate::find::FindPlan,
    /// Today as `YYYY-MM-DD` in UTC, from the platform's clock, or `None`
    /// when the platform has none. kb_propose files a proposal under this
    /// month and refuses without it.
    pub today: Option<String>,
}
