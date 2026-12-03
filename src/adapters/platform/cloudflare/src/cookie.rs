//! The browser binding of a sign in.
//!
//! `/authorize` makes a pending sign in with a random id and a random
//! binding value. The id travels in the consent form and in the GitHub
//! `state`; the binding value goes only into a cookie, and only its digest
//! is stored. The consent form's answer and the GitHub callback are both
//! refused unless the same browser sends the cookie back.
//!
//! The cookie is HttpOnly (no script reads it), SameSite=Lax (a cross site
//! POST, such as a forged consent answer, does not carry it, while the
//! top level GET of the GitHub callback does), Secure except when the
//! server runs on a loopback address over http, scoped to the path / and
//! short lived. Its name carries part of the pending id, so two sign ins in
//! one browser do not overwrite each other.
//!
//! Off loopback its name starts with `__Host-`. A browser then accepts it
//! only with Secure, Path=/ and no Domain, set by this host itself, so a
//! sibling host on the same registrable domain cannot plant a binding of
//! its own and have the victim's code sent to the attacker's client. Only
//! the prefixed name is read there. On a loopback address over http the
//! prefix is left out, because browsers refuse a `__Host-` cookie without
//! Secure, and no sibling host shares a loopback address.

use crate::limits::PENDING_TTL_SECONDS;
use crate::settings::Settings;
use oauth_provider::token;

/// Characters of the pending id that go into the cookie name.
const NAME_ID_CHARS: usize = 16;

/// The cookie name for a pending sign in: `__Host-kb_bind_<id>`, or
/// `kb_bind_<id>` on a loopback address (see the module notes).
///
/// Every function here takes the settings and reads `loopback` from them,
/// so no caller chooses the name by hand.
pub fn name(pending_id: &str, s: &Settings) -> String {
    let loopback = s.loopback;
    let id: String = pending_id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(NAME_ID_CHARS)
        .collect();
    if loopback || cfg!(feature = "break_cookie_host_prefix") {
        format!("kb_bind_{id}")
    } else {
        format!("__Host-kb_bind_{id}")
    }
}

/// The `Set-Cookie` value that binds a pending sign in to this browser.
pub fn set(pending_id: &str, value: &str, s: &Settings) -> String {
    let mut c = format!(
        "{}={value}; Path=/; Max-Age={PENDING_TTL_SECONDS}",
        name(pending_id, s)
    );
    if !cfg!(feature = "break_cookie_flags") {
        c.push_str("; HttpOnly; SameSite=Lax");
        if !s.loopback {
            c.push_str("; Secure");
        }
    }
    c
}

/// The `Set-Cookie` value that removes the binding.
pub fn clear(pending_id: &str, s: &Settings) -> String {
    let secure = if s.loopback { "" } else { "; Secure" };
    format!(
        "{}=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax{secure}",
        name(pending_id, s)
    )
}

/// The value of cookie `name` in a `Cookie` header.
pub fn read<'a>(header: Option<&'a str>, name: &str) -> Option<&'a str> {
    header?
        .split(';')
        .filter_map(|p| p.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.trim())
}

/// True when the request's `Cookie` header carries the binding whose
/// digest was stored with the pending sign in, under the name for this
/// server (`__Host-` off loopback).
pub fn bound(header: Option<&str>, pending_id: &str, stored_digest: &str, s: &Settings) -> bool {
    if cfg!(feature = "break_cookie_binding") {
        return true;
    }
    match read(header, &name(pending_id, s)) {
        Some(v) if !v.is_empty() => token::digests_match(&token::digest(v), stored_digest),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::{load, local, with};

    /// Settings on a loopback address (`true`) or on an https host.
    fn site(loopback: bool) -> Settings {
        if loopback {
            load(&local()).unwrap()
        } else {
            load(&with(
                local(),
                crate::settings::BASE_URL,
                "https://kb.example.invalid",
            ))
            .unwrap()
        }
    }

    #[test]
    fn cookie_header_has_flags() {
        let c = set("Pend1ngId0123456789abcdef", "v4lue", &site(false));
        assert!(
            c.starts_with("__Host-kb_bind_Pend1ngId0123456=v4lue; "),
            "{c}"
        );
        for flag in [
            "HttpOnly",
            "SameSite=Lax",
            "Secure",
            "Path=/",
            "Max-Age=600",
        ] {
            assert!(c.split("; ").any(|p| p == flag), "{flag} missing in {c}");
        }
        assert!(!c.contains("Domain"), "{c}");
        let local = set("p", "v", &site(true));
        assert!(local.starts_with("kb_bind_p=v; "), "{local}");
        assert!(
            local.contains("HttpOnly") && local.contains("SameSite=Lax"),
            "{local}"
        );
        assert!(!local.contains("Secure"), "{local}");
        let gone = clear("p", &site(false));
        assert!(gone.starts_with("__Host-kb_bind_p=; "), "{gone}");
        assert!(
            gone.contains("Max-Age=0") && gone.contains("Secure"),
            "{gone}"
        );
        assert!(clear("p", &site(true)).starts_with("kb_bind_p=; "));
    }

    #[test]
    fn binding_must_match() {
        let id = "abcdefghijklmnopqrstuvwxyz012345";
        let digest = token::digest("the-browser-value");
        let n = "kb_bind_abcdefghijklmnop";
        let good = format!("other=1; {n}=the-browser-value");
        assert!(bound(Some(&good), id, &digest, &site(true)));
        assert!(!bound(
            Some(&format!("{n}=another-value")),
            id,
            &digest,
            &site(true)
        ));
        assert!(!bound(Some("other=1"), id, &digest, &site(true)));
        assert!(!bound(None, id, &digest, &site(true)));
        assert!(!bound(Some(&format!("{n}=")), id, &digest, &site(true)));
        let other_flow = "kb_bind_zzzzzzzzzzzzzzzz=the-browser-value";
        assert!(!bound(Some(other_flow), id, &digest, &site(true)));
    }

    /// Off loopback the binding counts only under the __Host- name, which a
    /// sibling host on the same registrable domain cannot set.
    #[test]
    fn cookie_without_host_prefix_is_refused_off_loopback() {
        let id = "abcdefghijklmnopqrstuvwxyz012345";
        let digest = token::digest("the-browser-value");
        let plain = "kb_bind_abcdefghijklmnop=the-browser-value";
        let prefixed = "__Host-kb_bind_abcdefghijklmnop=the-browser-value";
        assert!(
            !bound(Some(plain), id, &digest, &site(false)),
            "planted plain name"
        );
        assert!(bound(Some(prefixed), id, &digest, &site(false)));
        assert!(!bound(Some(prefixed), id, &digest, &site(true)));
        assert!(bound(Some(plain), id, &digest, &site(true)));
        let both = format!("{plain}; __Host-kb_bind_abcdefghijklmnop=other");
        assert!(!bound(Some(&both), id, &digest, &site(false)));
    }
}
