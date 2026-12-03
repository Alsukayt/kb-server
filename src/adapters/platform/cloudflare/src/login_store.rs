//! The login store: the oauth-provider crate's `Storage`, plus the pending
//! sign ins and the memory of failed metadata document fetches.
//!
//! In the Worker the store is one Durable Object with SQLite storage. Every
//! call is one [`Op`], sent to the object as JSON, applied by [`apply`] on
//! the object's [`Tables`], answered with one [`Reply`]. [`apply`] is
//! synchronous and a Durable Object runs one request at a time, and the
//! SQLite calls inside it are synchronous too, so each operation is atomic:
//! a code is spent once and a refresh token rotates once, even when
//! requests race. That is what Workers KV could not give (inbox 005).
//!
//! [`OpsStorage`] implements the crate's `Storage` trait by sending ops
//! through an [`OpCaller`]. The Worker's caller is a fetch to the Durable
//! Object. The native tests use [`LocalCaller`], which applies the same ops
//! to [`MemoryTables`] through the same JSON encoding, so the crate's
//! conformance suite runs on this code on the host.
//!
//! Keys (every hash is lowercase hex SHA-256):
//! - `c/<sha256(client_id)>`: a client
//! - `k/<code_hash>`: an authorization code
//! - `t/<refresh_hash>`: a token pair, found by its refresh token
//! - `a/<access_hash>`: the refresh hash of the pair holding an access token
//! - `rf/<family_id>`: a revoked family
//! - `f/<family_id>/<refresh_hash>`: membership of a pair in a family
//! - `p/<pending id>`: a pending sign in
//! - `x/<sha256(url)>`: when a metadata document fetch last failed

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use oauth_provider::clients::{Client, Registration};
use oauth_provider::storage::{
    Access, Code, Connection, Exchange, NewCode, NewTokens, Result as SResult, Rotation, Storage,
    StorageError, Swept, Tokens,
};
use oauth_provider::token;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// The smallest table interface the store needs. In the Durable Object it
/// is one SQLite table of keys and values; natively, a map.
pub trait Tables {
    /// A value.
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    /// Sets a value.
    fn put(&self, key: &str, value: &str) -> Result<(), String>;
    /// Removes a value.
    fn delete(&self, key: &str) -> Result<(), String>;
    /// Every key starting with `prefix`, sorted.
    fn list(&self, prefix: &str) -> Result<Vec<String>, String>;
}

/// Tables in memory.
#[derive(Default, Debug)]
pub struct MemoryTables(std::sync::Mutex<std::collections::BTreeMap<String, String>>);

impl MemoryTables {
    fn map(&self) -> std::sync::MutexGuard<'_, std::collections::BTreeMap<String, String>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Tables for MemoryTables {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.map().get(key).cloned())
    }
    fn put(&self, key: &str, value: &str) -> Result<(), String> {
        self.map().insert(key.to_owned(), value.to_owned());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), String> {
        self.map().remove(key);
        Ok(())
    }
    fn list(&self, prefix: &str) -> Result<Vec<String>, String> {
        Ok(self
            .map()
            .range(prefix.to_owned()..)
            .take_while(|(k, _)| k.starts_with(prefix))
            .map(|(k, _)| k.clone())
            .collect())
    }
}

// ---------------------------------------------------------------------------
// Wire forms of the crate's types.

/// A client, as stored and sent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WClient {
    client_id: String,
    registration: String,
    name: String,
    client_uri: Option<String>,
    redirect_uris: Vec<String>,
    secret_hash: Option<String>,
    metadata_fetched_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    last_connected_at: Option<DateTime<Utc>>,
}

impl From<&Client> for WClient {
    fn from(c: &Client) -> Self {
        Self {
            client_id: c.client_id.clone(),
            registration: c.registration.as_str().to_owned(),
            name: c.name.clone(),
            client_uri: c.client_uri.clone(),
            redirect_uris: c.redirect_uris.clone(),
            secret_hash: c.secret_hash.clone(),
            metadata_fetched_at: c.metadata_fetched_at,
            created_at: c.created_at,
            last_connected_at: c.last_connected_at,
        }
    }
}

impl WClient {
    fn into_client(self) -> Result<Client, String> {
        let registration = Registration::parse(&self.registration)
            .ok_or_else(|| "a stored client has an unknown registration".to_owned())?;
        Ok(Client {
            client_id: self.client_id,
            registration,
            name: self.name,
            client_uri: self.client_uri,
            redirect_uris: self.redirect_uris,
            secret_hash: self.secret_hash,
            metadata_fetched_at: self.metadata_fetched_at,
            created_at: self.created_at,
            last_connected_at: self.last_connected_at,
        })
    }
}

/// An authorization code, as stored and sent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WCode {
    code_hash: String,
    family_id: String,
    client_id: String,
    subject: String,
    redirect_uri: String,
    code_challenge: String,
    resource: String,
    scope: String,
    expires_at: DateTime<Utc>,
    used: bool,
}

impl From<&NewCode> for WCode {
    fn from(c: &NewCode) -> Self {
        Self {
            code_hash: c.code_hash.clone(),
            family_id: c.family_id.clone(),
            client_id: c.client_id.clone(),
            subject: c.subject.clone(),
            redirect_uri: c.redirect_uri.clone(),
            code_challenge: c.code_challenge.clone(),
            resource: c.resource.clone(),
            scope: c.scope.clone(),
            expires_at: c.expires_at,
            used: false,
        }
    }
}

impl WCode {
    fn into_code(self) -> Code {
        Code {
            code_hash: self.code_hash,
            family_id: self.family_id,
            client_id: self.client_id,
            subject: self.subject,
            redirect_uri: self.redirect_uri,
            code_challenge: self.code_challenge,
            resource: self.resource,
            scope: self.scope,
            expires_at: self.expires_at,
            used: self.used,
        }
    }
}

/// New tokens, as sent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WNewTokens {
    family_id: String,
    client_id: String,
    subject: String,
    access_hash: String,
    refresh_hash: String,
    resource: String,
    scope: String,
    created_at: DateTime<Utc>,
    access_expires_at: DateTime<Utc>,
    refresh_expires_at: DateTime<Utc>,
}

impl From<&NewTokens> for WNewTokens {
    fn from(t: &NewTokens) -> Self {
        Self {
            family_id: t.family_id.clone(),
            client_id: t.client_id.clone(),
            subject: t.subject.clone(),
            access_hash: t.access_hash.clone(),
            refresh_hash: t.refresh_hash.clone(),
            resource: t.resource.clone(),
            scope: t.scope.clone(),
            created_at: t.created_at,
            access_expires_at: t.access_expires_at,
            refresh_expires_at: t.refresh_expires_at,
        }
    }
}

/// A stored token pair.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct TokRec {
    family_id: String,
    client_id: String,
    subject: String,
    access_hash: String,
    refresh_hash: String,
    resource: String,
    scope: String,
    created_at: DateTime<Utc>,
    access_expires_at: DateTime<Utc>,
    refresh_expires_at: DateTime<Utc>,
    code_hash: Option<String>,
    refreshed_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
    last_used_at: Option<DateTime<Utc>>,
}

impl TokRec {
    fn new(t: &WNewTokens, family_id: &str, code_hash: Option<String>) -> Self {
        Self {
            family_id: family_id.to_owned(),
            client_id: t.client_id.clone(),
            subject: t.subject.clone(),
            access_hash: t.access_hash.clone(),
            refresh_hash: t.refresh_hash.clone(),
            resource: t.resource.clone(),
            scope: t.scope.clone(),
            created_at: t.created_at,
            access_expires_at: t.access_expires_at,
            refresh_expires_at: t.refresh_expires_at,
            code_hash,
            refreshed_at: None,
            revoked_at: None,
            last_used_at: None,
        }
    }
}

/// Tokens found by a refresh token, as sent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WTokens {
    family_id: String,
    client_id: String,
    subject: String,
    resource: String,
    scope: String,
    refresh_expires_at: DateTime<Utc>,
    refreshed_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
}

/// A live access token, as sent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WAccess {
    family_id: String,
    client_id: String,
    subject: String,
    resource: String,
    scope: String,
    expires_at: DateTime<Utc>,
}

/// A connection, as sent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WConnection {
    /// The subject, for the revoke command's listing.
    pub subject: String,
    /// The client.
    pub client_id: String,
    /// The client's name.
    pub name: String,
    /// When first connected.
    pub connected_at: DateTime<Utc>,
    /// When last used, best effort.
    pub last_used_at: Option<DateTime<Utc>>,
}

/// A pending sign in: the checked authorization request, the digest of
/// the browser binding, and the scope once chosen.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    /// The authorization request's query string.
    pub params: String,
    /// The digest of the binding cookie's value.
    pub bind_digest: String,
    /// `read` or `write`, set by the consent form.
    pub scope: Option<String>,
    /// When it stops being usable.
    pub expires_at: DateTime<Utc>,
}

/// The pending record type, named apart from the reply variant.
type PendingRecord = Pending;

/// One operation on the store.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "op", rename_all = "snake_case")]
#[allow(missing_docs)]
pub enum Op {
    Client {
        client_id: String,
    },
    InsertClient {
        client: WClient,
    },
    UpsertClient {
        client: WClient,
    },
    ClientConnected {
        client_id: String,
        at: DateTime<Utc>,
    },
    InsertCode {
        code: WCode,
    },
    Code {
        code_hash: String,
    },
    ExchangeCode {
        code_hash: String,
        at: DateTime<Utc>,
        tokens: WNewTokens,
    },
    RefreshTokens {
        refresh_hash: String,
    },
    Rotate {
        refresh_hash: String,
        at: DateTime<Utc>,
        successor: WNewTokens,
    },
    RevokeFamily {
        family_id: String,
        at: DateTime<Utc>,
    },
    FamilyOf {
        token_hash: String,
        client_id: String,
    },
    Access {
        access_hash: String,
        at: DateTime<Utc>,
    },
    Connections {
        subject: String,
        at: DateTime<Utc>,
    },
    Disconnect {
        subject: String,
        client_id: String,
        at: DateTime<Utc>,
    },
    DisconnectAll {
        subject: String,
        at: DateTime<Utc>,
    },
    Sweep {
        before: DateTime<Utc>,
    },
    PutPending {
        id: String,
        pending: Pending,
    },
    GetPending {
        id: String,
        at: DateTime<Utc>,
    },
    SetPendingScope {
        id: String,
        scope: String,
        at: DateTime<Utc>,
    },
    TakePending {
        id: String,
        at: DateTime<Utc>,
    },
    CimdFailed {
        url: String,
        at: DateTime<Utc>,
    },
    CimdRecentFailure {
        url: String,
        at: DateTime<Utc>,
        within_seconds: i64,
    },
    AccountConnections {
        prefix: String,
        at: DateTime<Utc>,
    },
    RevokeAccount {
        prefix: String,
        client_id: Option<String>,
        at: DateTime<Utc>,
    },
}

/// The answer to one operation.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "reply", rename_all = "snake_case")]
#[allow(missing_docs)]
pub enum Reply {
    Done,
    Refused {
        why: String,
    },
    Client {
        client: Option<WClient>,
    },
    Code {
        code: Option<WCode>,
    },
    Exchange {
        outcome: String,
    },
    Tokens {
        tokens: Option<WTokens>,
    },
    Rotation {
        outcome: String,
    },
    Count {
        n: u64,
    },
    Family {
        family_id: Option<String>,
    },
    Access {
        access: Option<WAccess>,
    },
    Connections {
        connections: Vec<WConnection>,
    },
    Swept {
        codes: u64,
        tokens: u64,
        clients: u64,
    },
    Pending {
        pending: Option<Pending>,
    },
    Flag {
        yes: bool,
    },
}

// ---------------------------------------------------------------------------
// The logic, synchronous, on any Tables.

fn hex_sha256(s: &str) -> String {
    token::digest(s)
}

fn get_json<T: for<'de> Deserialize<'de>>(t: &impl Tables, key: &str) -> Result<Option<T>, String> {
    match t.get(key)? {
        Some(s) => serde_json::from_str(&s)
            .map(Some)
            .map_err(|_| "a stored record is unreadable".to_owned()),
        None => Ok(None),
    }
}

fn put_json<T: Serialize>(t: &impl Tables, key: &str, v: &T) -> Result<(), String> {
    let s = serde_json::to_string(v).map_err(|_| "a record could not be written".to_owned())?;
    t.put(key, &s)
}

fn family_revoked(t: &impl Tables, family: &str) -> Result<bool, String> {
    Ok(t.get(&format!("rf/{family}"))?.is_some())
}

fn push_tokens(t: &impl Tables, rec: &TokRec) -> Result<(), String> {
    put_json(t, &format!("t/{}", rec.refresh_hash), rec)?;
    t.put(&format!("a/{}", rec.access_hash), &rec.refresh_hash)?;
    t.put(&format!("f/{}/{}", rec.family_id, rec.refresh_hash), "")
}

fn revoke_family(t: &impl Tables, family: &str, at: DateTime<Utc>) -> Result<u64, String> {
    t.put(&format!("rf/{family}"), &at.to_rfc3339())?;
    let prefix = format!("f/{family}/");
    let mut n = 0;
    for key in t.list(&prefix)? {
        let tkey = format!("t/{}", &key[prefix.len()..]);
        if let Some(mut r) = get_json::<TokRec>(t, &tkey)?
            && r.revoked_at.is_none()
        {
            r.revoked_at = Some(at);
            put_json(t, &tkey, &r)?;
            n += 1;
        }
    }
    Ok(n)
}

fn all<T: for<'de> Deserialize<'de>>(t: &impl Tables, prefix: &str) -> Result<Vec<T>, String> {
    let mut out = vec![];
    for key in t.list(prefix)? {
        if let Some(r) = get_json::<T>(t, &key)? {
            out.push(r);
        }
    }
    Ok(out)
}

fn disconnect(
    t: &impl Tables,
    at: DateTime<Utc>,
    pick: impl Fn(&str, &str) -> bool,
) -> Result<u64, String> {
    let mut families: HashSet<String> = HashSet::new();
    for mut c in all::<WCode>(t, "k/")? {
        if pick(&c.subject, &c.client_id) {
            families.insert(c.family_id.clone());
            if !c.used {
                c.used = true;
                put_json(t, &format!("k/{}", c.code_hash), &c)?;
            }
        }
    }
    for r in all::<TokRec>(t, "t/")? {
        if pick(&r.subject, &r.client_id) {
            families.insert(r.family_id.clone());
        }
    }
    let mut n = 0;
    for f in families {
        n += revoke_family(t, &f, at)?;
    }
    Ok(n)
}

fn connections(
    t: &impl Tables,
    at: DateTime<Utc>,
    pick: impl Fn(&str) -> bool,
) -> Result<Vec<WConnection>, String> {
    let tokens: Vec<TokRec> = all::<TokRec>(t, "t/")?
        .into_iter()
        .filter(|r| pick(&r.subject))
        .collect();
    let live: HashSet<String> = tokens
        .iter()
        .filter(|r| r.revoked_at.is_none() && r.refresh_expires_at > at)
        .map(|r| r.family_id.clone())
        .collect();
    type Agg = (DateTime<Utc>, DateTime<Utc>, Option<DateTime<Utc>>);
    let mut by: HashMap<(String, String), Agg> = HashMap::new();
    for r in tokens.iter().filter(|r| live.contains(&r.family_id)) {
        let e = by
            .entry((r.subject.clone(), r.client_id.clone()))
            .or_insert((r.created_at, r.created_at, None));
        e.0 = e.0.min(r.created_at);
        e.1 = e.1.max(r.created_at);
        e.2 = e.2.max(r.last_used_at);
    }
    let mut out: Vec<(DateTime<Utc>, WConnection)> = vec![];
    for ((subject, client_id), (first, latest, used)) in by {
        let name = match get_json::<WClient>(t, &format!("c/{}", hex_sha256(&client_id)))? {
            Some(c) => c.name,
            None => client_id.clone(),
        };
        out.push((
            latest,
            WConnection {
                subject,
                client_id,
                name,
                connected_at: first,
                last_used_at: used,
            },
        ));
    }
    out.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.client_id.cmp(&b.1.client_id))
    });
    Ok(out.into_iter().map(|(_, c)| c).collect())
}

fn live_pending(t: &impl Tables, id: &str, at: DateTime<Utc>) -> Result<Option<Pending>, String> {
    Ok(get_json::<Pending>(t, &format!("p/{id}"))?.filter(|p| p.expires_at > at))
}

/// The op the Worker's cron trigger sends: a sweep of what expired more
/// than [`SWEEP_MARGIN_SECONDS`](crate::limits::SWEEP_MARGIN_SECONDS)
/// before `now`. Pending sign ins and failure records go with it.
pub fn scheduled_sweep(now: DateTime<Utc>) -> Op {
    Op::Sweep {
        before: now - Duration::seconds(crate::limits::SWEEP_MARGIN_SECONDS),
    }
}

/// Applies one operation. Synchronous, so atomic inside a Durable Object.
pub fn apply(t: &impl Tables, op: Op) -> Result<Reply, String> {
    use Reply::*;
    Ok(match op {
        Op::Client { client_id } => Client {
            client: get_json(t, &format!("c/{}", hex_sha256(&client_id)))?,
        },
        Op::InsertClient { client } => {
            let key = format!("c/{}", hex_sha256(&client.client_id));
            if t.get(&key)?.is_some() {
                Refused {
                    why: "the client exists".into(),
                }
            } else {
                put_json(t, &key, &client)?;
                Done
            }
        }
        Op::UpsertClient { client } => {
            let key = format!("c/{}", hex_sha256(&client.client_id));
            let stored = match get_json::<WClient>(t, &key)? {
                Some(old) => WClient {
                    created_at: old.created_at,
                    last_connected_at: old.last_connected_at,
                    ..client
                },
                None => client,
            };
            put_json(t, &key, &stored)?;
            Client {
                client: Some(stored),
            }
        }
        Op::ClientConnected { client_id, at } => {
            let key = format!("c/{}", hex_sha256(&client_id));
            if let Some(mut c) = get_json::<WClient>(t, &key)? {
                c.last_connected_at = Some(at);
                put_json(t, &key, &c)?;
            }
            Done
        }
        Op::InsertCode { code } => {
            put_json(t, &format!("k/{}", code.code_hash), &code)?;
            Done
        }
        Op::Code { code_hash } => {
            let mut code = get_json::<WCode>(t, &format!("k/{code_hash}"))?;
            if cfg!(feature = "break_store_code_replay")
                && let Some(c) = code.as_mut()
            {
                c.used = false;
            }
            Code { code }
        }
        Op::ExchangeCode {
            code_hash,
            at,
            tokens,
        } => {
            let key = format!("k/{code_hash}");
            let Some(mut code) = get_json::<WCode>(t, &key)? else {
                return Ok(Exchange {
                    outcome: "unknown".into(),
                });
            };
            let was_used = code.used && !cfg!(feature = "break_store_code_replay");
            code.used = true;
            put_json(t, &key, &code)?;
            if was_used || family_revoked(t, &code.family_id)? {
                revoke_family(t, &code.family_id, at)?;
                return Ok(Exchange {
                    outcome: "replayed".into(),
                });
            }
            push_tokens(t, &TokRec::new(&tokens, &code.family_id, Some(code_hash)))?;
            Exchange {
                outcome: "issued".into(),
            }
        }
        Op::RefreshTokens { refresh_hash } => Tokens {
            tokens: get_json::<TokRec>(t, &format!("t/{refresh_hash}"))?.map(|r| WTokens {
                family_id: r.family_id,
                client_id: r.client_id,
                subject: r.subject,
                resource: r.resource,
                scope: r.scope,
                refresh_expires_at: r.refresh_expires_at,
                refreshed_at: r.refreshed_at,
                revoked_at: r.revoked_at,
            }),
        },
        Op::Rotate {
            refresh_hash,
            at,
            successor,
        } => {
            let key = format!("t/{refresh_hash}");
            let Some(mut r) = get_json::<TokRec>(t, &key)? else {
                return Ok(Rotation {
                    outcome: "unknown".into(),
                });
            };
            let family = r.family_id.clone();
            if r.refreshed_at.is_some() {
                if cfg!(feature = "break_store_refresh_reuse") {
                    return Ok(Rotation {
                        outcome: "dead".into(),
                    });
                }
                revoke_family(t, &family, at)?;
                return Ok(Rotation {
                    outcome: "reused".into(),
                });
            }
            if r.revoked_at.is_some() || r.refresh_expires_at <= at || family_revoked(t, &family)? {
                return Ok(Rotation {
                    outcome: "dead".into(),
                });
            }
            r.refreshed_at = Some(at);
            r.revoked_at = Some(at);
            put_json(t, &key, &r)?;
            push_tokens(t, &TokRec::new(&successor, &family, None))?;
            Rotation {
                outcome: "rotated".into(),
            }
        }
        Op::RevokeFamily { family_id, at } => Count {
            n: revoke_family(t, &family_id, at)?,
        },
        Op::FamilyOf {
            token_hash,
            client_id,
        } => {
            let refresh_hash = t.get(&format!("a/{token_hash}"))?.unwrap_or(token_hash);
            Family {
                family_id: get_json::<TokRec>(t, &format!("t/{refresh_hash}"))?
                    .filter(|r| r.client_id == client_id)
                    .map(|r| r.family_id),
            }
        }
        Op::Access { access_hash, at } => {
            let Some(refresh_hash) = t.get(&format!("a/{access_hash}"))? else {
                return Ok(Access { access: None });
            };
            let key = format!("t/{refresh_hash}");
            let Some(mut r) = get_json::<TokRec>(t, &key)? else {
                return Ok(Access { access: None });
            };
            if r.access_hash != access_hash || r.revoked_at.is_some() || r.access_expires_at <= at {
                return Ok(Access { access: None });
            }
            if r.last_used_at.is_none_or(|u| u < at - Duration::minutes(1)) {
                r.last_used_at = Some(at);
                // Best effort: a failed write of last_used_at never refuses a token.
                let _ = put_json(t, &key, &r);
            }
            Access {
                access: Some(WAccess {
                    family_id: r.family_id,
                    client_id: r.client_id,
                    subject: r.subject,
                    resource: r.resource,
                    scope: r.scope,
                    expires_at: r.access_expires_at,
                }),
            }
        }
        Op::Connections { subject, at } => Connections {
            connections: connections(t, at, |s| s == subject)?,
        },
        Op::Disconnect {
            subject,
            client_id,
            at,
        } => Count {
            n: disconnect(t, at, |s, c| s == subject && c == client_id)?,
        },
        Op::DisconnectAll { subject, at } => Count {
            n: disconnect(t, at, |s, _| s == subject)?,
        },
        Op::Sweep { before } => sweep(t, before)?,
        Op::PutPending { id, pending } => {
            put_json(t, &format!("p/{id}"), &pending)?;
            Done
        }
        Op::GetPending { id, at } => Pending {
            pending: live_pending(t, &id, at)?,
        },
        Op::SetPendingScope { id, scope, at } => match live_pending(t, &id, at)? {
            Some(mut p) if p.scope.is_none() || cfg!(feature = "break_store_scope_once") => {
                p.scope = Some(scope);
                put_json(t, &format!("p/{id}"), &p)?;
                Flag { yes: true }
            }
            _ => Flag { yes: false },
        },
        Op::TakePending { id, at } => {
            let found = get_json::<PendingRecord>(t, &format!("p/{id}"))?;
            if !cfg!(feature = "break_store_pending_once") {
                t.delete(&format!("p/{id}"))?;
            }
            Pending {
                pending: found.filter(|p| p.expires_at > at),
            }
        }
        Op::CimdFailed { url, at } => {
            if !cfg!(feature = "break_cimd_failure_cache") {
                t.put(&format!("x/{}", hex_sha256(&url)), &at.to_rfc3339())?;
            }
            Done
        }
        Op::CimdRecentFailure {
            url,
            at,
            within_seconds,
        } => {
            let when = t
                .get(&format!("x/{}", hex_sha256(&url)))?
                .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                .map(|d| d.with_timezone(&Utc));
            Flag {
                yes: when.is_some_and(|w| at - w < Duration::seconds(within_seconds)),
            }
        }
        Op::AccountConnections { prefix, at } => Connections {
            connections: connections(t, at, |s| s.starts_with(&prefix))?,
        },
        Op::RevokeAccount {
            prefix,
            client_id,
            at,
        } => Count {
            n: disconnect(t, at, |s, c| {
                s.starts_with(&prefix) && client_id.as_deref().is_none_or(|w| w == c)
            })?,
        },
    })
}

fn sweep(t: &impl Tables, before: DateTime<Utc>) -> Result<Reply, String> {
    let (mut codes, mut tokens, mut clients) = (0, 0, 0);
    let mut kept: Vec<TokRec> = vec![];
    for r in all::<TokRec>(t, "t/")? {
        if r.refresh_expires_at < before {
            t.delete(&format!("t/{}", r.refresh_hash))?;
            t.delete(&format!("a/{}", r.access_hash))?;
            t.delete(&format!("f/{}/{}", r.family_id, r.refresh_hash))?;
            tokens += 1;
        } else {
            kept.push(r);
        }
    }
    let live_codes: HashSet<String> = kept
        .iter()
        .filter(|r| r.revoked_at.is_none())
        .filter_map(|r| r.code_hash.clone())
        .collect();
    let mut families: HashSet<String> = kept.iter().map(|r| r.family_id.clone()).collect();
    for c in all::<WCode>(t, "k/")? {
        if c.expires_at < before && !live_codes.contains(&c.code_hash) {
            t.delete(&format!("k/{}", c.code_hash))?;
            codes += 1;
        } else {
            families.insert(c.family_id.clone());
        }
    }
    // A client that a pending sign in still kept by this sweep names stays,
    // so a slow sign in does not lose its client before the callback.
    let mut waiting: HashSet<String> = HashSet::new();
    for key in t.list("p/")? {
        if let Some(p) = get_json::<Pending>(t, &key)?
            && p.expires_at >= before
            && let Some((_, id)) =
                url::form_urlencoded::parse(p.params.as_bytes()).find(|(k, _)| k == "client_id")
        {
            waiting.insert(format!("c/{}", hex_sha256(&id)));
        }
    }
    if cfg!(feature = "break_store_sweep_client") {
        waiting.clear();
    }
    for key in t.list("c/")? {
        if let Some(c) = get_json::<WClient>(t, &key)?
            && c.last_connected_at.is_none()
            && c.created_at < before
            && !waiting.contains(&key)
        {
            t.delete(&key)?;
            clients += 1;
        }
    }
    for key in t.list("rf/")? {
        if !families.contains(&key["rf/".len()..]) {
            t.delete(&key)?;
        }
    }
    for key in t.list("p/")? {
        let expired = get_json::<Pending>(t, &key)?.is_none_or(|p| p.expires_at < before);
        if expired && !cfg!(feature = "break_store_sweep") {
            t.delete(&key)?;
        }
    }
    for key in t.list("x/")? {
        let failed_at = t
            .get(&key)?
            .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
            .map(|d| d.with_timezone(&Utc));
        if failed_at.is_none_or(|w| w < before) {
            t.delete(&key)?;
        }
    }
    Ok(Reply::Swept {
        codes,
        tokens,
        clients,
    })
}

// ---------------------------------------------------------------------------
// The crate's Storage trait, through ops.

/// Sends one op to wherever the store lives and returns its reply.
#[async_trait]
pub trait OpCaller: Send + Sync + 'static {
    /// One op, one reply. An error is a transport or storage failure.
    async fn call(&self, op: Op) -> Result<Reply, String>;
}

/// The store through an [`OpCaller`].
pub struct OpsStorage<C> {
    caller: C,
}

impl<C: OpCaller> OpsStorage<C> {
    /// A store sending its ops through `caller`.
    pub fn new(caller: C) -> Self {
        Self { caller }
    }

    /// Sends one op.
    pub async fn call(&self, op: Op) -> Result<Reply, String> {
        self.caller.call(op).await
    }
}

fn wrong() -> StorageError {
    StorageError::msg("the login store sent an unexpected reply")
}

fn se(e: String) -> StorageError {
    StorageError::msg(e)
}

#[async_trait]
impl<C: OpCaller> Storage for OpsStorage<C> {
    async fn client(&self, client_id: &str) -> SResult<Option<Client>> {
        match self
            .call(Op::Client {
                client_id: client_id.into(),
            })
            .await
            .map_err(se)?
        {
            Reply::Client { client } => client.map(WClient::into_client).transpose().map_err(se),
            _ => Err(wrong()),
        }
    }

    async fn insert_client(&self, client: &Client) -> SResult<()> {
        match self
            .call(Op::InsertClient {
                client: client.into(),
            })
            .await
            .map_err(se)?
        {
            Reply::Done => Ok(()),
            Reply::Refused { why } => Err(se(why)),
            _ => Err(wrong()),
        }
    }

    async fn upsert_client(&self, client: &Client) -> SResult<Client> {
        match self
            .call(Op::UpsertClient {
                client: client.into(),
            })
            .await
            .map_err(se)?
        {
            Reply::Client { client: Some(c) } => c.into_client().map_err(se),
            _ => Err(wrong()),
        }
    }

    async fn client_connected(&self, client_id: &str, at: DateTime<Utc>) -> SResult<()> {
        match self
            .call(Op::ClientConnected {
                client_id: client_id.into(),
                at,
            })
            .await
            .map_err(se)?
        {
            Reply::Done => Ok(()),
            _ => Err(wrong()),
        }
    }

    async fn insert_code(&self, code: &NewCode) -> SResult<()> {
        match self
            .call(Op::InsertCode { code: code.into() })
            .await
            .map_err(se)?
        {
            Reply::Done => Ok(()),
            _ => Err(wrong()),
        }
    }

    async fn code(&self, code_hash: &str) -> SResult<Option<Code>> {
        match self
            .call(Op::Code {
                code_hash: code_hash.into(),
            })
            .await
            .map_err(se)?
        {
            Reply::Code { code } => Ok(code.map(WCode::into_code)),
            _ => Err(wrong()),
        }
    }

    async fn exchange_code(
        &self,
        code_hash: &str,
        at: DateTime<Utc>,
        tokens: &NewTokens,
    ) -> SResult<Exchange> {
        let op = Op::ExchangeCode {
            code_hash: code_hash.into(),
            at,
            tokens: tokens.into(),
        };
        match self.call(op).await.map_err(se)? {
            Reply::Exchange { outcome } => match outcome.as_str() {
                "issued" => Ok(Exchange::Issued),
                "replayed" => Ok(Exchange::Replayed),
                "unknown" => Ok(Exchange::Unknown),
                _ => Err(wrong()),
            },
            _ => Err(wrong()),
        }
    }

    async fn refresh_tokens(&self, refresh_hash: &str) -> SResult<Option<Tokens>> {
        match self
            .call(Op::RefreshTokens {
                refresh_hash: refresh_hash.into(),
            })
            .await
            .map_err(se)?
        {
            Reply::Tokens { tokens } => Ok(tokens.map(|r| Tokens {
                family_id: r.family_id,
                client_id: r.client_id,
                subject: r.subject,
                resource: r.resource,
                scope: r.scope,
                refresh_expires_at: r.refresh_expires_at,
                refreshed_at: r.refreshed_at,
                revoked_at: r.revoked_at,
            })),
            _ => Err(wrong()),
        }
    }

    async fn rotate(
        &self,
        refresh_hash: &str,
        at: DateTime<Utc>,
        successor: &NewTokens,
    ) -> SResult<Rotation> {
        let op = Op::Rotate {
            refresh_hash: refresh_hash.into(),
            at,
            successor: successor.into(),
        };
        match self.call(op).await.map_err(se)? {
            Reply::Rotation { outcome } => match outcome.as_str() {
                "rotated" => Ok(Rotation::Rotated),
                "reused" => Ok(Rotation::Reused),
                "dead" => Ok(Rotation::Dead),
                "unknown" => Ok(Rotation::Unknown),
                _ => Err(wrong()),
            },
            _ => Err(wrong()),
        }
    }

    async fn revoke_family(&self, family_id: &str, at: DateTime<Utc>) -> SResult<u64> {
        match self
            .call(Op::RevokeFamily {
                family_id: family_id.into(),
                at,
            })
            .await
            .map_err(se)?
        {
            Reply::Count { n } => Ok(n),
            _ => Err(wrong()),
        }
    }

    async fn family_of(&self, token_hash: &str, client_id: &str) -> SResult<Option<String>> {
        let op = Op::FamilyOf {
            token_hash: token_hash.into(),
            client_id: client_id.into(),
        };
        match self.call(op).await.map_err(se)? {
            Reply::Family { family_id } => Ok(family_id),
            _ => Err(wrong()),
        }
    }

    async fn access(&self, access_hash: &str, at: DateTime<Utc>) -> SResult<Option<Access>> {
        match self
            .call(Op::Access {
                access_hash: access_hash.into(),
                at,
            })
            .await
            .map_err(se)?
        {
            Reply::Access { access } => Ok(access.map(|a| Access {
                family_id: a.family_id,
                client_id: a.client_id,
                subject: a.subject,
                resource: a.resource,
                scope: a.scope,
                expires_at: a.expires_at,
            })),
            _ => Err(wrong()),
        }
    }

    async fn connections(&self, subject: &str, at: DateTime<Utc>) -> SResult<Vec<Connection>> {
        match self
            .call(Op::Connections {
                subject: subject.into(),
                at,
            })
            .await
            .map_err(se)?
        {
            Reply::Connections { connections } => Ok(connections
                .into_iter()
                .map(|c| Connection {
                    client_id: c.client_id,
                    name: c.name,
                    connected_at: c.connected_at,
                    last_used_at: c.last_used_at,
                })
                .collect()),
            _ => Err(wrong()),
        }
    }

    async fn disconnect(&self, subject: &str, client_id: &str, at: DateTime<Utc>) -> SResult<u64> {
        let op = Op::Disconnect {
            subject: subject.into(),
            client_id: client_id.into(),
            at,
        };
        match self.call(op).await.map_err(se)? {
            Reply::Count { n } => Ok(n),
            _ => Err(wrong()),
        }
    }

    async fn disconnect_all(&self, subject: &str, at: DateTime<Utc>) -> SResult<u64> {
        match self
            .call(Op::DisconnectAll {
                subject: subject.into(),
                at,
            })
            .await
            .map_err(se)?
        {
            Reply::Count { n } => Ok(n),
            _ => Err(wrong()),
        }
    }

    async fn sweep(&self, before: DateTime<Utc>) -> SResult<Swept> {
        match self.call(Op::Sweep { before }).await.map_err(se)? {
            Reply::Swept {
                codes,
                tokens,
                clients,
            } => Ok(Swept {
                codes,
                tokens,
                clients,
            }),
            _ => Err(wrong()),
        }
    }
}

/// Answers one op given as JSON with a reply as JSON: what the Durable
/// Object does with each request body.
pub fn apply_json(t: &impl Tables, body: &[u8]) -> Result<String, String> {
    let op: Op = serde_json::from_slice(body).map_err(|_| "the op is unreadable".to_owned())?;
    let reply = apply(t, op)?;
    serde_json::to_string(&reply).map_err(|_| "the reply could not be written".to_owned())
}

/// Reads a reply sent as JSON.
pub fn reply_from_json(body: &str) -> Result<Reply, String> {
    serde_json::from_str(body).map_err(|_| "the login store reply is unreadable".to_owned())
}

/// The ops applied in this process to tables in memory, through the same
/// JSON encoding as the Durable Object, one at a time as the object would.
#[derive(Default)]
pub struct LocalCaller {
    tables: std::sync::Mutex<MemoryTables>,
}

#[async_trait]
impl OpCaller for LocalCaller {
    async fn call(&self, op: Op) -> Result<Reply, String> {
        let body = serde_json::to_vec(&op).map_err(|_| "the op could not be written".to_owned())?;
        let answer = {
            let t = self
                .tables
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            apply_json(&*t, &body)?
        };
        reply_from_json(&answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> OpsStorage<LocalCaller> {
        OpsStorage::new(LocalCaller::default())
    }

    /// The same suite on the real Durable Object of a running `wrangler dev`,
    /// through its local only route. Runs only when KB_LOGIN_STORE_URL is
    /// set (scripts/run-worker-test.ps1 sets it); each store is a fresh
    /// object.
    #[tokio::test(flavor = "multi_thread")]
    async fn login_store_conforms_on_local_durable_object() {
        let Ok(url) = std::env::var("KB_LOGIN_STORE_URL") else {
            eprintln!("SKIPPED: KB_LOGIN_STORE_URL is not set, no local Durable Object to test");
            return;
        };
        oauth_provider_storage_tests::run(|| {
            let url = url.clone();
            async move { OpsStorage::new(http::HttpCaller::new(&url)) }
        })
        .await;
        eprintln!("RAN: conformance on the local Durable Object at {url}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn login_store_conforms() {
        oauth_provider_storage_tests::run(|| async { store() }).await;
    }

    fn pending(at: DateTime<Utc>) -> Pending {
        Pending {
            params: "client_id=x".into(),
            bind_digest: token::digest("b"),
            scope: None,
            expires_at: at + Duration::minutes(10),
        }
    }

    #[tokio::test]
    async fn pending_sign_in_is_taken_once() {
        let s = store();
        let now = Utc::now();
        s.call(Op::PutPending {
            id: "p1".into(),
            pending: pending(now),
        })
        .await
        .unwrap();
        let first = s
            .call(Op::TakePending {
                id: "p1".into(),
                at: now,
            })
            .await
            .unwrap();
        assert!(matches!(first, Reply::Pending { pending: Some(_) }));
        let again = s
            .call(Op::TakePending {
                id: "p1".into(),
                at: now,
            })
            .await
            .unwrap();
        assert_eq!(again, Reply::Pending { pending: None });
    }

    #[tokio::test]
    async fn pending_sign_in_expires_and_scope_is_set_once() {
        let s = store();
        let now = Utc::now();
        s.call(Op::PutPending {
            id: "p2".into(),
            pending: pending(now),
        })
        .await
        .unwrap();
        let late = now + Duration::minutes(11);
        assert_eq!(
            s.call(Op::GetPending {
                id: "p2".into(),
                at: late
            })
            .await
            .unwrap(),
            Reply::Pending { pending: None }
        );
        let set = |scope: &str| Op::SetPendingScope {
            id: "p2".into(),
            scope: scope.into(),
            at: now,
        };
        assert_eq!(
            s.call(set("read")).await.unwrap(),
            Reply::Flag { yes: true }
        );
        assert_eq!(
            s.call(set("write")).await.unwrap(),
            Reply::Flag { yes: false }
        );
        match s
            .call(Op::TakePending {
                id: "p2".into(),
                at: now,
            })
            .await
            .unwrap()
        {
            Reply::Pending { pending: Some(p) } => assert_eq!(p.scope.as_deref(), Some("read")),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn cimd_failure_is_remembered() {
        let s = store();
        let now = Utc::now();
        let url = "https://client.example.test/c.json".to_owned();
        let recent = |at| Op::CimdRecentFailure {
            url: url.clone(),
            at,
            within_seconds: 300,
        };
        assert_eq!(
            s.call(recent(now)).await.unwrap(),
            Reply::Flag { yes: false }
        );
        s.call(Op::CimdFailed {
            url: url.clone(),
            at: now,
        })
        .await
        .unwrap();
        assert_eq!(
            s.call(recent(now + Duration::seconds(10))).await.unwrap(),
            Reply::Flag { yes: true }
        );
        assert_eq!(
            s.call(recent(now + Duration::seconds(301))).await.unwrap(),
            Reply::Flag { yes: false }
        );
    }

    /// The sweep removes pending sign ins that expired before its time and
    /// failure records older than it, and keeps what is still in use.
    #[tokio::test]
    async fn sweep_removes_expired_sign_ins_and_old_fetch_failures() {
        let t = MemoryTables::default();
        let now = Utc::now();
        let before = now - Duration::hours(1);
        let mut old = pending(now);
        old.expires_at = now - Duration::hours(2);
        apply(
            &t,
            Op::PutPending {
                id: "old".into(),
                pending: old,
            },
        )
        .unwrap();
        apply(
            &t,
            Op::PutPending {
                id: "live".into(),
                pending: pending(now),
            },
        )
        .unwrap();
        let (stale, fresh) = (
            "https://a.example.test/c.json",
            "https://b.example.test/c.json",
        );
        apply(
            &t,
            Op::CimdFailed {
                url: stale.into(),
                at: now - Duration::hours(2),
            },
        )
        .unwrap();
        apply(
            &t,
            Op::CimdFailed {
                url: fresh.into(),
                at: now,
            },
        )
        .unwrap();
        apply(&t, Op::Sweep { before }).unwrap();
        assert!(
            t.get("p/old").unwrap().is_none(),
            "an expired sign in was kept"
        );
        assert!(
            t.get("p/live").unwrap().is_some(),
            "a live sign in was swept"
        );
        let recent = |url: &str| Op::CimdRecentFailure {
            url: url.into(),
            at: now,
            within_seconds: 300,
        };
        assert_eq!(apply(&t, recent(fresh)).unwrap(), Reply::Flag { yes: true });
        match scheduled_sweep(now) {
            Op::Sweep { before: b } => assert_eq!(b, before),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            t.list("x/").unwrap().len(),
            1,
            "the old failure record was kept"
        );
    }

    /// The sweep removes a client that never connected and was made more
    /// than an hour ago, but not one a live pending sign in names: a slow
    /// sign in must not lose its client between the consent page and the
    /// GitHub callback.
    #[tokio::test]
    async fn sweep_keeps_a_client_a_live_sign_in_names() {
        let t = MemoryTables::default();
        let now = Utc::now();
        let before = now - Duration::hours(1);
        let client = |id: &str| WClient {
            client_id: id.into(),
            registration: "metadata_document".into(),
            name: "Test client".into(),
            client_uri: None,
            redirect_uris: vec!["http://127.0.0.1:1/cb".into()],
            secret_hash: None,
            metadata_fetched_at: None,
            created_at: now - Duration::hours(2),
            last_connected_at: None,
        };
        let (waiting, idle, gone) = (
            "https://waiting.example.test/c.json",
            "https://idle.example.test/c.json",
            "https://gone.example.test/c.json",
        );
        for id in [waiting, idle, gone] {
            apply(&t, Op::InsertClient { client: client(id) }).unwrap();
        }
        let named = |id: &str, expires_at: DateTime<Utc>| Pending {
            params: format!(
                "response_type=code&client_id={}&state=s",
                url::form_urlencoded::byte_serialize(id.as_bytes()).collect::<String>()
            ),
            bind_digest: token::digest("b"),
            scope: Some("read".into()),
            expires_at,
        };
        apply(
            &t,
            Op::PutPending {
                id: "slow".into(),
                pending: named(waiting, now + Duration::minutes(5)),
            },
        )
        .unwrap();
        apply(
            &t,
            Op::PutPending {
                id: "old".into(),
                pending: named(gone, now - Duration::hours(2)),
            },
        )
        .unwrap();
        let swept = apply(&t, Op::Sweep { before }).unwrap();
        let kept = |id: &str| t.get(&format!("c/{}", hex_sha256(id))).unwrap().is_some();
        assert!(kept(waiting), "the client of a live sign in was swept");
        assert!(!kept(idle), "an idle client was kept");
        assert!(!kept(gone), "the client of an expired sign in was kept");
        assert_eq!(
            swept,
            Reply::Swept {
                codes: 0,
                tokens: 0,
                clients: 2
            }
        );
        assert!(t.get("p/slow").unwrap().is_some());
    }

    #[tokio::test]
    async fn store_refuses_unreadable_ops() {
        let t = MemoryTables::default();
        assert!(apply_json(&t, b"{\"op\":\"drop_everything\"}").is_err());
        assert!(apply_json(&t, b"not json").is_err());
    }

    /// A plain HTTP client for the local only route, with no dependency.
    mod http {
        use super::super::{Op, OpCaller, Reply, reply_from_json};
        use async_trait::async_trait;
        use std::io::{Read, Write};
        use std::net::TcpStream;
        use std::sync::atomic::{AtomicU64, Ordering};

        static N: AtomicU64 = AtomicU64::new(0);
        const CRLF: &str = "\r\n";

        pub struct HttpCaller {
            addr: String,
            path: String,
        }

        impl HttpCaller {
            pub fn new(url: &str) -> Self {
                let rest = url.strip_prefix("http://").expect("an http url");
                let (addr, path) = rest.split_once('/').unwrap_or((rest, ""));
                let object = format!(
                    "ct{}x{}",
                    std::process::id(),
                    N.fetch_add(1, Ordering::SeqCst)
                );
                Self {
                    addr: addr.to_owned(),
                    path: format!("/{path}?object={object}"),
                }
            }
        }

        fn post(addr: &str, path: &str, body: &str) -> Result<String, String> {
            let mut s = TcpStream::connect(addr).map_err(|e| e.to_string())?;
            let req = format!(
                "POST {path} HTTP/1.1{CRLF}Host: {addr}{CRLF}Content-Type: application/json{CRLF}Content-Length: {}{CRLF}Connection: close{CRLF}{CRLF}{body}",
                body.len()
            );
            s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
            let mut raw = vec![];
            s.read_to_end(&mut raw).map_err(|e| e.to_string())?;
            let text = String::from_utf8(raw).map_err(|e| e.to_string())?;
            let (head, rest) = text
                .split_once(&format!("{CRLF}{CRLF}"))
                .ok_or("no header end")?;
            if !head.starts_with("HTTP/1.1 200") {
                return Err(head.lines().next().unwrap_or("").to_owned());
            }
            if !head
                .to_ascii_lowercase()
                .contains("transfer-encoding: chunked")
            {
                return Ok(rest.to_owned());
            }
            let mut out = String::new();
            let mut s = rest;
            loop {
                let (len, after) = s.split_once(CRLF).ok_or("bad chunk")?;
                let n = usize::from_str_radix(len.trim(), 16).map_err(|e| e.to_string())?;
                if n == 0 {
                    return Ok(out);
                }
                out.push_str(&after[..n]);
                s = &after[n + 2..];
            }
        }

        #[async_trait]
        impl OpCaller for HttpCaller {
            async fn call(&self, op: Op) -> Result<Reply, String> {
                let body = serde_json::to_string(&op).map_err(|e| e.to_string())?;
                let (addr, path) = (self.addr.clone(), self.path.clone());
                let text = tokio::task::spawn_blocking(move || post(&addr, &path, &body))
                    .await
                    .map_err(|e| e.to_string())??;
                reply_from_json(&text)
            }
        }
    }
}
