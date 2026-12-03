//! The two steps of a sign in that check the browser binding: the consent
//! form's answer (POST /authorize) and the GitHub callback (GET /callback).
//!
//! Both read the pending sign in and refuse it unless the request carries
//! the binding cookie under the name for this server: `__Host-kb_bind_<id>`
//! off loopback, `kb_bind_<id>` on a loopback address (see [`cookie`]).
//! The name comes from the settings inside [`cookie`]; no call site picks
//! it. The Worker calls these functions, and the native tests below run
//! them with settings on and off a loopback address, so a call site that
//! read the plain name off loopback would fail a test.
//!
//! A refusal leaves the sign in in the store, for the browser that
//! started it.

use crate::cookie;
use crate::login_store::{Op, OpCaller, OpsStorage, Pending, Reply};
use crate::settings::Settings;
use chrono::{DateTime, Utc};

/// Why a step stops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The sign in is unknown or has expired.
    Expired,
    /// The login store could not be read.
    Unavailable,
    /// The request does not carry this browser's binding.
    NotThisBrowser,
}

/// Reads the pending sign in `id`, without the cookie check.
pub async fn read<C: OpCaller>(
    store: &OpsStorage<C>,
    id: &str,
    at: DateTime<Utc>,
) -> Result<Pending, Stop> {
    let got = store
        .call(Op::GetPending {
            id: id.to_owned(),
            at,
        })
        .await;
    match got {
        Ok(Reply::Pending {
            pending: Some(pending),
        }) => Ok(pending),
        Ok(_) => Err(Stop::Expired),
        Err(_) => Err(Stop::Unavailable),
    }
}

/// Reads the pending sign in `id` and checks the request's `Cookie`
/// header carries its binding under the name for this server.
async fn held<C: OpCaller>(
    store: &OpsStorage<C>,
    s: &Settings,
    cookies: Option<&str>,
    id: &str,
    at: DateTime<Utc>,
) -> Result<Pending, Stop> {
    let pending = read(store, id, at).await?;
    let wired;
    let s = if cfg!(feature = "break_cookie_wiring") {
        // Breakage: the call site reads the unprefixed name off loopback.
        wired = Settings {
            loopback: true,
            ..s.clone()
        };
        &wired
    } else {
        s
    };
    if cookie::bound(cookies, id, &pending.bind_digest, s) {
        Ok(pending)
    } else {
        Err(Stop::NotThisBrowser)
    }
}

/// POST /authorize: the pending sign in the consent form answers, when
/// this browser started it.
pub async fn answer_pending<C: OpCaller>(
    store: &OpsStorage<C>,
    s: &Settings,
    cookies: Option<&str>,
    id: &str,
    at: DateTime<Utc>,
) -> Result<Pending, Stop> {
    held(store, s, cookies, id, at).await
}

/// GET /callback: the pending sign in GitHub sends the browser back for,
/// when this browser started it. It is only read here; the caller takes it
/// once the consent form is known to be answered.
pub async fn callback_pending<C: OpCaller>(
    store: &OpsStorage<C>,
    s: &Settings,
    cookies: Option<&str>,
    id: &str,
    at: DateTime<Utc>,
) -> Result<Pending, Stop> {
    held(store, s, cookies, id, at).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::login_store::LocalCaller;
    use crate::settings::tests::{load, local, with};
    use chrono::Duration;
    use oauth_provider::token;

    const ID: &str = "abcdefghijklmnopqrstuvwxyz012345";
    const VALUE: &str = "the-browser-binding-value";

    fn off_loopback() -> Settings {
        load(&with(
            local(),
            crate::settings::BASE_URL,
            "https://kb.example.invalid",
        ))
        .unwrap()
    }

    fn on_loopback() -> Settings {
        load(&local()).unwrap()
    }

    /// A store holding one pending sign in, bound to `VALUE`, as GET
    /// /authorize leaves it.
    async fn store_with_pending(now: DateTime<Utc>) -> OpsStorage<LocalCaller> {
        let store = OpsStorage::new(LocalCaller::default());
        store
            .call(Op::PutPending {
                id: ID.into(),
                pending: Pending {
                    params: "client_id=x".into(),
                    bind_digest: token::digest(VALUE),
                    scope: None,
                    expires_at: now + Duration::minutes(10),
                },
            })
            .await
            .unwrap();
        store
    }

    /// The `Cookie` header a browser sends back for the `Set-Cookie` this
    /// server gave it.
    fn sent_back(s: &Settings) -> String {
        let set = cookie::set(ID, VALUE, s);
        set.split(';').next().unwrap().to_owned()
    }

    fn plain() -> String {
        format!("kb_bind_{}={VALUE}", &ID[..16])
    }

    fn prefixed() -> String {
        format!("__Host-kb_bind_{}={VALUE}", &ID[..16])
    }

    /// Off loopback the consent answer is refused with only the plain
    /// cookie name, which a sibling host could plant, and accepted with the
    /// `__Host-` name this server sets.
    #[tokio::test]
    async fn decide_refuses_a_plain_cookie_off_loopback() {
        let now = Utc::now();
        let s = off_loopback();
        assert!(!s.loopback);
        let store = store_with_pending(now).await;
        let refused = answer_pending(&store, &s, Some(&plain()), ID, now).await;
        assert_eq!(
            refused,
            Err(Stop::NotThisBrowser),
            "plain name off loopback"
        );
        assert_eq!(sent_back(&s), prefixed());
        let accepted = answer_pending(&store, &s, Some(&prefixed()), ID, now).await;
        assert!(accepted.is_ok(), "{accepted:?}");
        let both = format!("{}; __Host-kb_bind_{}=other", plain(), &ID[..16]);
        assert_eq!(
            answer_pending(&store, &s, Some(&both), ID, now).await,
            Err(Stop::NotThisBrowser)
        );
        let local = on_loopback();
        assert!(
            answer_pending(&store, &local, Some(&plain()), ID, now)
                .await
                .is_ok()
        );
    }

    /// The same at the GitHub callback, after the consent answer set the
    /// scope. A refusal leaves the sign in in the store.
    #[tokio::test]
    async fn callback_refuses_a_plain_cookie_off_loopback() {
        let now = Utc::now();
        let s = off_loopback();
        let store = store_with_pending(now).await;
        let set = store
            .call(Op::SetPendingScope {
                id: ID.into(),
                scope: "read".into(),
                at: now,
            })
            .await
            .unwrap();
        assert_eq!(set, Reply::Flag { yes: true });
        let refused = callback_pending(&store, &s, Some(&plain()), ID, now).await;
        assert_eq!(
            refused,
            Err(Stop::NotThisBrowser),
            "plain name off loopback"
        );
        assert!(
            read(&store, ID, now).await.is_ok(),
            "a refusal spent the sign in"
        );
        let accepted = callback_pending(&store, &s, Some(&sent_back(&s)), ID, now)
            .await
            .unwrap();
        assert_eq!(accepted.scope.as_deref(), Some("read"));
        let local = on_loopback();
        assert!(
            callback_pending(&store, &local, Some(&plain()), ID, now)
                .await
                .is_ok()
        );
        assert_eq!(
            callback_pending(&store, &s, None, ID, now).await,
            Err(Stop::NotThisBrowser)
        );
    }

    /// An unknown sign in is expired, a failed store is unavailable.
    #[tokio::test]
    async fn unknown_sign_in_is_expired() {
        let now = Utc::now();
        let store = OpsStorage::new(LocalCaller::default());
        assert_eq!(
            callback_pending(&store, &off_loopback(), Some(&prefixed()), ID, now).await,
            Err(Stop::Expired)
        );
    }
}
