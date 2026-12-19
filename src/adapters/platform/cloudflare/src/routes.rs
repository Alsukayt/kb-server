//! The route table. Every path the Worker serves is listed here; any other
//! path answers 404, never a catch all success page.

/// What a request is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// RFC 8414 authorization server metadata.
    ServerMetadata,
    /// RFC 9728 protected resource metadata of the MCP endpoint.
    ResourceMetadata,
    /// Dynamic client registration (RFC 7591), only when turned on.
    Register,
    /// The authorization request: checks it and shows the consent page.
    Authorize,
    /// The consent form's answer.
    Decide,
    /// GitHub sends the browser back here.
    Callback,
    /// The token endpoint.
    Token,
    /// RFC 7009 revocation, for a client that holds a token.
    Revoke,
    /// The MCP endpoint (Streamable HTTP).
    Mcp,
    /// The revoke command: list an account's grants. Only with a revoke key.
    AdminConnections,
    /// The revoke command: delete an account's grants. Only with a revoke key.
    AdminRevoke,
    /// Local only: the login store for the native conformance run.
    LocalLoginStore,
    /// Local only: runs the embedder against a stand in Workers AI binding
    /// and reports what the binding received.
    LocalEmbedCheck,
    /// A known path with another method.
    MethodNotAllowed,
    /// Anything else.
    NotFound,
}

/// The routes that exist only when a setting opens them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Open {
    /// Dynamic client registration is on.
    pub registration: bool,
    /// A revoke key is set.
    pub revoke_command: bool,
    /// The local only login store route is on (loopback only, see settings).
    pub local_login_store: bool,
}

/// The route for a method and a path (no query string).
pub fn route(method: &str, path: &str, open: Open) -> Route {
    use Route::*;
    let (wanted, found) = match path {
        "/.well-known/oauth-authorization-server" => ("GET", ServerMetadata),
        "/.well-known/oauth-protected-resource" | "/.well-known/oauth-protected-resource/mcp" => {
            ("GET", ResourceMetadata)
        }
        "/oauth/register" if open.registration => ("POST", Register),
        "/authorize" if method == "POST" => ("POST", Decide),
        "/authorize" => ("GET", Authorize),
        "/callback" => ("GET", Callback),
        "/oauth/token" => ("POST", Token),
        "/oauth/revoke" => ("POST", Revoke),
        "/mcp" => return Mcp,
        "/admin/connections" if open.revoke_command => ("POST", AdminConnections),
        "/admin/revoke" if open.revoke_command => ("POST", AdminRevoke),
        "/__local/login-store" if open.local_login_store => ("POST", LocalLoginStore),
        "/__local/embed-check" if open.local_login_store => ("POST", LocalEmbedCheck),
        _ if cfg!(feature = "break_routes_404") => return Mcp,
        _ => return NotFound,
    };
    // A HEAD of a GET route answers as the GET would, except on the sign in
    // routes, which write (a pending sign in) or spend (the callback): a
    // link preview or a prefetch must not reach them.
    let changes_state =
        matches!(found, Authorize | Callback) && !cfg!(feature = "break_routes_get_only");
    let head_of_get = wanted == "GET" && method == "HEAD" && !changes_state;
    if method == wanted || head_of_get {
        found
    } else {
        MethodNotAllowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_paths_are_404() {
        let all = Open {
            registration: true,
            revoke_command: true,
            local_login_store: true,
        };
        for p in [
            "/",
            "/no-such-path",
            "/mcp/x",
            "/.well-known/other",
            "/oauth",
            "/admin",
            "/__local",
        ] {
            assert_eq!(route("GET", p, all), Route::NotFound, "{p}");
            assert_eq!(route("POST", p, all), Route::NotFound, "{p}");
        }
    }

    #[test]
    fn closed_routes_are_404() {
        let shut = Open::default();
        assert_eq!(route("POST", "/oauth/register", shut), Route::NotFound);
        assert_eq!(route("POST", "/admin/revoke", shut), Route::NotFound);
        assert_eq!(route("POST", "/admin/connections", shut), Route::NotFound);
        assert_eq!(route("POST", "/__local/login-store", shut), Route::NotFound);
        assert_eq!(route("POST", "/__local/embed-check", shut), Route::NotFound);
        let open = Open {
            registration: true,
            revoke_command: true,
            local_login_store: true,
        };
        assert_eq!(route("POST", "/oauth/register", open), Route::Register);
        assert_eq!(route("POST", "/admin/revoke", open), Route::AdminRevoke);
        assert_eq!(
            route("POST", "/__local/login-store", open),
            Route::LocalLoginStore
        );
    }

    #[test]
    fn known_paths_route() {
        let o = Open::default();
        assert_eq!(
            route("GET", "/.well-known/oauth-authorization-server", o),
            Route::ServerMetadata
        );
        assert_eq!(
            route("GET", "/.well-known/oauth-protected-resource/mcp", o),
            Route::ResourceMetadata
        );
        assert_eq!(route("GET", "/authorize", o), Route::Authorize);
        assert_eq!(route("POST", "/authorize", o), Route::Decide);
        assert_eq!(route("POST", "/oauth/token", o), Route::Token);
        assert_eq!(route("GET", "/oauth/token", o), Route::MethodNotAllowed);
        assert_eq!(route("DELETE", "/mcp", o), Route::Mcp);
    }

    /// The sign in routes change state (a pending sign in is written, or
    /// spent), so a HEAD from a link preview or a prefetch must not reach
    /// them. Discovery still answers HEAD.
    #[test]
    fn callback_and_authorize_take_get_only() {
        let o = Open::default();
        assert_eq!(route("GET", "/callback", o), Route::Callback);
        assert_eq!(route("HEAD", "/callback", o), Route::MethodNotAllowed);
        assert_eq!(route("POST", "/callback", o), Route::MethodNotAllowed);
        assert_eq!(route("GET", "/authorize", o), Route::Authorize);
        assert_eq!(route("HEAD", "/authorize", o), Route::MethodNotAllowed);
        assert_eq!(
            route("HEAD", "/.well-known/oauth-authorization-server", o),
            Route::ServerMetadata
        );
    }
}
