//! Identifiers and time.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Every timestamp in pabrica is UTC.
pub type Timestamp = chrono::DateTime<chrono::Utc>;

macro_rules! string_id {
    ($(#[$meta:meta])* $name:ident, $prefix:literal) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            pub const PREFIX: &'static str = $prefix;

            /// A fresh, time-ordered id such as `row_0193...`.
            pub fn new() -> Self {
                Self(format!("{}_{}", $prefix, uuid::Uuid::now_v7().simple()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                Self(s.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(s: String) -> Self {
                Self(s)
            }
        }
    };
}

string_id!(RowId, "row");
string_id!(TaskId, "task");
string_id!(
    /// Agent ids are short names from the roster, e.g. `developer` or `me`.
    AgentId,
    "agent"
);
string_id!(SessionId, "ses");
string_id!(ArtifactId, "art");
string_id!(DecisionId, "dec");
string_id!(TodoId, "todo");
string_id!(ReminderId, "rem");
string_id!(HistoryId, "hist");
string_id!(NotificationId, "ntf");
string_id!(ChatId, "chat");
string_id!(MessageId, "msg");
string_id!(
    /// A configured repository, e.g. `pabrica`.
    RepoId,
    "repo"
);
string_id!(
    /// An integration account, e.g. `github:github.com` or `ado:work`.
    ProviderId,
    "prov"
);
string_id!(
    /// A keystore entry name; the integration id it belongs to.
    SecretKey,
    "secret"
);

impl AgentId {
    /// The human user. Always present in the roster.
    pub fn me() -> Self {
        Self("me".into())
    }

    pub fn is_me(&self) -> bool {
        self.0 == "me"
    }
}

/// Terminals are process-local and short lived, so a counter is enough.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TerminalId(pub u64);

impl fmt::Display for TerminalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "term_{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_carry_their_prefix_and_are_unique() {
        let a = RowId::new();
        let b = RowId::new();
        assert!(a.as_str().starts_with("row_"));
        assert_ne!(a, b);
    }

    #[test]
    fn ids_serialize_as_plain_strings() {
        let id = TaskId::from("task_1");
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"task_1\"");
    }
}
