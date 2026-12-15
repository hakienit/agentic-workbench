//! Session layer, step 6 of the middleware stack (docs/specs/WB-003-tasks.md 2.10), added with
//! `Router::route_layer`. For a route whose permission needs a session it resolves the `wb_session`
//! cookie and puts a `Caller` into the request extensions; no valid session answers 401. Default
//! deny: a handler that asks for a `Caller` gets 401 when the extension is missing (`state.rs`).

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, MatchedPath, Request, State};
use axum::http::{HeaderMap, Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::api::auth::token::SessionToken;
use crate::api::error::ApiError;
use crate::api::routes::{Method as RouteMethod, ROUTES, RouteSpec};
use crate::api::state::{AppState, Caller, RequestId};

/// State of the session layer: the application state and the (method, path) pairs that are mounted.
///
/// `Router::route_layer` also wraps the fallback of a `MethodRouter` in axum 0.8 (the unit test
/// `an_unmounted_method_of_a_mounted_path_is_404...` shows it), so the layer runs for a method that
/// is not mounted on a mounted path. It must not answer 401 for it: that request belongs to the 404
/// fallback of 2.9, so a planned route on a partly mounted path answers 404 (3B-27).
#[derive(Clone)]
pub struct SessionState {
    pub app: AppState,
    pub mounted: Arc<HashSet<(RouteMethod, &'static str)>>,
}

const COOKIE_PREFIX: &str = "wb_session=";

/// The session token of the request. `None` when there is no `wb_session` cookie, when there is more
/// than one (ambiguous: a fixation attempt looks like this), or when the value is not 43 characters
/// of `[A-Za-z0-9_-]` (2.6: treated as no session, without a database query).
pub fn session_token(headers: &HeaderMap) -> Option<SessionToken> {
    let mut found = None;
    for value in headers.get_all(header::COOKIE) {
        for pair in value.to_str().ok()?.split(';') {
            if let Some(v) = pair.trim().strip_prefix(COOKIE_PREFIX)
                && found.replace(v).is_some()
            {
                return None;
            }
        }
    }
    SessionToken::parse(found?)
}

/// The `ROUTES` row of a request. HEAD is served by axum through the GET handler, so it is looked
/// up as GET: a HEAD request never skips the session check of its GET route.
fn route_of(method: &Method, template: &str) -> Option<&'static RouteSpec> {
    let method = match *method {
        Method::GET | Method::HEAD => RouteMethod::Get,
        Method::POST => RouteMethod::Post,
        Method::PUT => RouteMethod::Put,
        Method::DELETE => RouteMethod::Delete,
        _ => return None,
    };
    ROUTES
        .iter()
        .find(|r| r.method == method && r.path == template)
}

/// Seconds between two `last_seen_at` writes: `min(60, idle / 2)`, at least 1 (T-3).
pub fn touch_interval_seconds(idle_ttl_seconds: u64) -> i64 {
    i64::try_from(idle_ttl_seconds / 2)
        .unwrap_or(60)
        .clamp(1, 60)
}

/// No mounted `ROUTES` row for the (method, path): the request goes on unchanged and reaches the 404
/// fallback of 2.9 (a method that is not mounted). A mounted route without a row cannot exist once
/// CI-08 is green, and a handler without a `Caller` answers 401 anyway.
pub async fn session_layer(
    State(layer): State<SessionState>,
    mut req: Request,
    next: Next,
) -> Response {
    let state = &layer.app;
    let Some(template) = req
        .extensions()
        .get::<MatchedPath>()
        .map(|m| m.as_str().to_owned())
    else {
        // `route_layer` runs only after a route matched, so this is a bug: fail closed.
        tracing::error!(
            kind = "no_matched_path",
            "session layer without a matched route"
        );
        return ApiError::internal().into_response();
    };
    let Some(row) =
        route_of(req.method(), &template).filter(|r| layer.mounted.contains(&(r.method, r.path)))
    else {
        return next.run(req).await;
    };
    if !row.permission.needs_session() {
        return next.run(req).await;
    }
    let Some(token) = session_token(req.headers()) else {
        return ApiError::unauthenticated().into_response();
    };
    let caller = match resolve(state, &token).await {
        Ok(Some(mut caller)) => {
            caller.client_ip = req
                .extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .map(|c| c.0.ip());
            caller.request_id = req.extensions().get::<RequestId>().map(|r| r.0);
            caller
        }
        Ok(None) => return ApiError::unauthenticated().into_response(),
        Err(e) => return e.into_response(),
    };
    req.extensions_mut().insert(caller);
    next.run(req).await
}

/// The session and its user (Postgres clock, user active), then the idle-time touch. A store error
/// is a 500: no session is ever granted on an error.
async fn resolve(state: &AppState, token: &SessionToken) -> Result<Option<Caller>, ApiError> {
    let conn = state.db.client().await?;
    let session_id = token.session_id();
    let idle = i64::try_from(state.config.session_idle_ttl_seconds).unwrap_or(i64::MAX);
    let Some(found) = wb_store::auth::get_session_user(&conn, &session_id, idle).await? else {
        return Ok(None);
    };
    wb_store::auth::touch_session(
        &conn,
        &session_id,
        touch_interval_seconds(state.config.session_idle_ttl_seconds),
    )
    .await?;
    Ok(Some(Caller {
        user_id: found.user.id,
        email: found.user.email,
        display_name: found.user.display_name,
        is_installation_admin: found.user.is_installation_admin,
        session_id,
        client_ip: None,
        request_id: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    const TOKEN: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ"; // 43 characters

    fn cookies(values: &[&str]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for v in values {
            h.append(header::COOKIE, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn session_token_reads_the_one_wb_session_cookie_among_others() {
        assert_eq!(TOKEN.len(), 43);
        for header in [
            format!("wb_session={TOKEN}"),
            format!("a=1; wb_session={TOKEN}; b=2"),
            format!("a=1;wb_session={TOKEN}"),
        ] {
            let t = session_token(&cookies(&[&header])).expect(&header);
            assert_eq!(
                t.session_id(),
                SessionToken::parse(TOKEN).unwrap().session_id()
            );
        }
    }

    #[test]
    fn session_token_is_none_for_missing_malformed_or_ambiguous_cookies() {
        let short = &TOKEN[..42];
        let long = format!("{TOKEN}x");
        let bad_char = format!("{}!", &TOKEN[..42]);
        for h in [
            cookies(&[]),
            cookies(&["a=1"]),
            cookies(&["wb_session="]),
            cookies(&[&format!("wb_session={short}")]),
            cookies(&[&format!("wb_session={long}")]),
            cookies(&[&format!("wb_session={bad_char}")]),
            cookies(&[&format!("xwb_session={TOKEN}")]),
            // two values for the cookie: in one header, and in two headers
            cookies(&[&format!("wb_session={TOKEN}; wb_session={TOKEN}")]),
            cookies(&[
                &format!("wb_session={TOKEN}"),
                &format!("wb_session={TOKEN}"),
            ]),
        ] {
            assert!(session_token(&h).is_none(), "{h:?}");
        }
    }

    #[test]
    fn touch_interval_is_half_the_idle_ttl_within_1_and_60_seconds() {
        assert_eq!(touch_interval_seconds(1), 1);
        assert_eq!(touch_interval_seconds(2), 1);
        assert_eq!(touch_interval_seconds(10), 5);
        assert_eq!(touch_interval_seconds(120), 60);
        assert_eq!(touch_interval_seconds(1_800), 60);
        assert_eq!(touch_interval_seconds(86_400), 60);
    }

    #[test]
    fn head_is_looked_up_as_get_and_unsupported_methods_have_no_row() {
        let get = route_of(&Method::GET, "/api/v1/me").expect("GET /me");
        assert_eq!(route_of(&Method::HEAD, "/api/v1/me"), Some(get));
        assert!(route_of(&Method::POST, "/api/v1/me").is_none());
        assert!(route_of(&Method::PATCH, "/api/v1/me").is_none());
        assert!(route_of(&Method::GET, "/nope").is_none());
    }
}
