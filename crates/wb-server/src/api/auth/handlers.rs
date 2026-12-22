//! Login, logout, `GET /me`, `POST /me/password` and the `admin create` command
//! (docs/specs/WB-003-tasks.md 2.4, 2.6, 2.7, 2.8, 2.11, 2.15).
//!
//! Writers of `wb_store::auth` are called by full path, never imported (CI-03). Every write is one
//! transaction whose last statement is the audit append (2.11). No password, hash or cookie value
//! reaches a log, an audit record or an error text.

use std::fmt;
use std::net::IpAddr;

use axum::extract::{Extension, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::json;
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome, UserStatus};
use wb_domain::ids::UserId;
use wb_store::audit::NewAudit;
use wb_store::{Db, StoreError};

use crate::api::auth::password::{self, Hasher, Secret};
use crate::api::auth::session::session_token;
use crate::api::auth::token::SessionToken;
use crate::api::dto::{ChangePasswordRequest, LoginRequest, UserDto};
use crate::api::error::ApiError;
use crate::api::extract::{ApiBody, ClientIp, json_response};
use crate::api::router::Mount;
use crate::api::routes::Method;
use crate::api::state::{AppState, Caller, RequestId, append_alone};
use crate::api::validate;

pub fn mounts() -> Vec<Mount> {
    vec![
        Mount {
            method: Method::Post,
            path: "/api/v1/auth/login",
            handler: post(login),
        },
        Mount {
            method: Method::Post,
            path: "/api/v1/auth/logout",
            handler: post(logout),
        },
        Mount {
            method: Method::Get,
            path: "/api/v1/me",
            handler: get(me),
        },
        Mount {
            method: Method::Post,
            path: "/api/v1/me/password",
            handler: post(change_password),
        },
    ]
}

/// The `UserDto` of a stored user. Also used by the users routes (B-10).
pub(crate) fn user_dto(u: &wb_store::auth::UserRow) -> UserDto {
    UserDto {
        id: UserId::from_uuid(u.id),
        email: u.email.clone(),
        display_name: u.display_name.clone(),
        is_installation_admin: u.is_installation_admin,
        status: u.status,
    }
}

fn session_ttl_seconds(state: &AppState) -> i64 {
    i64::try_from(state.config.session_absolute_ttl_seconds).unwrap_or(i64::MAX)
}

/// A response body-less answer plus the cookie that clears the session (2.6).
fn clear_session(state: &AppState, status: StatusCode) -> Response {
    let mut res = status.into_response();
    res.headers_mut().append(
        header::SET_COOKIE,
        SessionToken::clear_cookie_header(&state.config.public_url),
    );
    res
}

// ---- login ----

/// Input rules of login. The email is checked before the throttle sees it, so its map keys stay
/// short. The password has no rule: a wrong or empty one is a 401 like any other.
fn login_input(req: &LoginRequest) -> Result<(), ApiError> {
    validate::email("email", &req.email)
}

/// Who and where, for the audit record of an attempt.
struct Attempt {
    ip: IpAddr,
    request_id: Option<Uuid>,
}

/// The `auth.login` record of 2.11. `reason` is `ok`, `bad_password`, `unknown_email`, `disabled` or
/// `throttled`; the email that was typed is never recorded (it may be a mistyped password).
fn login_audit(
    user: Option<&wb_store::auth::UserRow>,
    reason: &'static str,
    at: &Attempt,
) -> NewAudit<'static> {
    NewAudit {
        organization_id: None,
        actor_type: ActorType::User,
        actor_id: user.map(|u| u.id),
        action: "auth.login",
        target_type: "app_user",
        target_id: user.map(|u| u.id.to_string()),
        outcome: if reason == "ok" {
            AuditOutcome::Success
        } else {
            AuditOutcome::Denied
        },
        correlation_id: at.request_id,
        details: json!({ "reason": reason }),
        client_ip: Some(at.ip),
    }
}

/// The user who may log in, or the `reason` of 2.11. A disabled account is refused whatever the
/// password; an unknown email never matches.
fn login_verdict(
    user: Option<&wb_store::auth::UserRow>,
    password_ok: bool,
) -> Result<&wb_store::auth::UserRow, &'static str> {
    match user {
        None => Err("unknown_email"),
        Some(u) if u.status != UserStatus::Active => Err("disabled"),
        Some(_) if !password_ok => Err("bad_password"),
        Some(u) => Ok(u),
    }
}

async fn find_user(
    state: &AppState,
    email: &str,
) -> Result<Option<wb_store::auth::UserRow>, ApiError> {
    let conn = state.db.client().await?;
    Ok(wb_store::auth::get_user_by_email(&conn, email).await?)
}

/// Why `attempt_login` did not log the user in.
enum LoginError {
    /// A wrong or unusable credential: answers 401, counts as a failed attempt. `user` is the stored
    /// user when the email exists (for the audit record).
    Denied {
        user: Option<Box<wb_store::auth::UserRow>>,
        reason: &'static str,
    },
    /// Anything else: a store or hashing error. It is not a guess, so the throttle takes the attempt
    /// back.
    Api(ApiError),
}

impl From<ApiError> for LoginError {
    fn from(e: ApiError) -> LoginError {
        LoginError::Api(e)
    }
}

impl From<StoreError> for LoginError {
    fn from(e: StoreError) -> LoginError {
        LoginError::Api(e.into())
    }
}

/// The credential check and the login transaction. The first statement of the transaction is the
/// compare-and-set of the hash that was verified (an account that was reset, changed or disabled
/// since is a failed login); only then the presented session is revoked, the new one inserted and
/// the audit record appended. It takes the `app_user` lock before any `user_session` row, like
/// every other writer, so it cannot deadlock with a reset.
async fn attempt_login(
    state: &AppState,
    email: &str,
    password: String,
    headers: &HeaderMap,
    at: &Attempt,
) -> Result<(wb_store::auth::UserRow, SessionToken), LoginError> {
    let found = find_user(state, email).await?;
    // The same Argon2id work for a known user, a disabled one and an unknown email (3A-15): the
    // unknown email is verified against the dummy hash, a disabled account against its own.
    let hash = found.as_ref().map(|u| u.password_hash.as_str());
    let password_ok = state.hasher.verify(Secret(password), hash).await;
    let user = match login_verdict(found.as_ref(), password_ok) {
        Ok(user) => user.clone(),
        Err(reason) => {
            return Err(LoginError::Denied {
                user: found.map(Box::new),
                reason,
            });
        }
    };

    let token = SessionToken::generate().map_err(|_| ApiError::internal_logged("session token"))?;
    let prior = session_token(headers).map(|t| t.session_id());
    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    if !wb_store::auth::update_last_login_if_password(&tx, user.id, &user.password_hash).await? {
        // Reset, password change or disable between the check and now: a failed login. The
        // transaction ends here, with nothing written.
        return Err(LoginError::Denied {
            user: Some(Box::new(user)),
            reason: "bad_password",
        });
    }
    if let Some(old) = &prior {
        // 3A-14: a session cookie that came with the login is revoked, never reused.
        wb_store::auth::revoke_session(&tx, old).await?;
    }
    wb_store::auth::insert_session(
        &tx,
        &token.session_id(),
        user.id,
        session_ttl_seconds(state),
    )
    .await?;
    wb_store::audit::append(&tx, &login_audit(Some(&user), "ok", at)).await?;
    wb_store::db::commit(tx).await?;
    Ok((user, token))
}

async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    request_id: Option<Extension<RequestId>>,
    body: ApiBody,
) -> Result<Response, ApiError> {
    let req: LoginRequest = body.parse()?;
    login_input(&req)?;
    let LoginRequest { email, password } = req;
    let email_lower = email.to_lowercase();
    let at = Attempt {
        ip,
        request_id: request_id.map(|Extension(r)| r.0),
    };

    // 2.8: the address budget and the per-email delay, checked before anything else. A refused
    // attempt reads no user and hashes nothing; it is audited only when it starts a limited state.
    let reservation = match state.throttle.admit(&email_lower, ip) {
        Ok(reservation) => reservation,
        Err(refused) => {
            state.metrics.login("throttled");
            if refused.first_refusal {
                append_alone(&state, &login_audit(None, "throttled", &at)).await?;
            }
            return Err(ApiError::rate_limited(refused.retry_after_seconds));
        }
    };
    match attempt_login(&state, &email, password, &headers, &at).await {
        Ok((user, token)) => {
            reservation.success();
            state.metrics.login("ok");
            let mut res = json_response(StatusCode::OK, &user_dto(&user));
            res.headers_mut().append(
                header::SET_COOKIE,
                token.cookie_header(&state.config.public_url),
            );
            Ok(res)
        }
        Err(LoginError::Denied { user, reason }) => {
            // Unknown emails count too, or the 429 would tell which emails exist.
            reservation.failure();
            state.metrics.login(reason);
            append_alone(&state, &login_audit(user.as_deref(), reason, &at)).await?;
            Err(ApiError::login_failed())
        }
        Err(LoginError::Api(e)) => {
            reservation.release();
            Err(e)
        }
    }
}

// ---- logout, me, change password ----

async fn logout(State(state): State<AppState>, caller: Caller) -> Result<Response, ApiError> {
    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    wb_store::auth::revoke_session(&tx, &caller.session_id).await?;
    wb_store::db::commit(tx).await?;
    Ok(clear_session(&state, StatusCode::NO_CONTENT))
}

/// A valid session means an active user, so the status is always `active`.
async fn me(caller: Caller) -> Response {
    json_response(
        StatusCode::OK,
        &UserDto {
            id: UserId::from_uuid(caller.user_id),
            email: caller.email,
            display_name: caller.display_name,
            is_installation_admin: caller.is_installation_admin,
            status: UserStatus::Active,
        },
    )
}

/// `user.password_changed` of the caller, in its own transaction, `denied` (wrong current password,
/// or the first refusal of the throttle).
async fn record_password_denied(state: &AppState, caller: &Caller) -> Result<(), ApiError> {
    append_alone(
        state,
        &NewAudit {
            organization_id: None,
            actor_type: ActorType::User,
            actor_id: Some(caller.user_id),
            action: "user.password_changed",
            target_type: "app_user",
            target_id: Some(caller.user_id.to_string()),
            outcome: AuditOutcome::Denied,
            correlation_id: caller.request_id,
            details: json!({}),
            client_ip: caller.client_ip,
        },
    )
    .await
}

/// Why `change_password_checked` did not change the password.
enum PasswordError {
    /// The current password is wrong: 403, counts as a failed attempt.
    WrongCurrent,
    /// A store or hashing error, a vanished user, or a lost compare-and-set: not a guess.
    Api(ApiError),
}

impl From<ApiError> for PasswordError {
    fn from(e: ApiError) -> PasswordError {
        PasswordError::Api(e)
    }
}

impl From<StoreError> for PasswordError {
    fn from(e: StoreError) -> PasswordError {
        PasswordError::Api(e.into())
    }
}

/// Verifies the current password, hashes the new one, and writes it in one transaction whose first
/// statement is the compare-and-set on the verified hash: a concurrent reset or change makes it
/// find no row (409) instead of overwriting the newer password.
async fn change_password_checked(
    state: &AppState,
    caller: &Caller,
    current_password: String,
    new_password: String,
) -> Result<Response, PasswordError> {
    let user = {
        let conn = state.db.client().await?;
        wb_store::auth::get_user(&conn, caller.user_id).await?
    };
    let Some(user) = user else {
        return Err(ApiError::unauthenticated().into());
    };
    if !state
        .hasher
        .verify(Secret(current_password), Some(&user.password_hash))
        .await
    {
        return Err(PasswordError::WrongCurrent);
    }
    let new_hash = state
        .hasher
        .hash(Secret(new_password))
        .await
        .map_err(|_| ApiError::internal_logged("password hash"))?;

    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    if wb_store::auth::update_password_hash_if_current(&tx, user.id, &user.password_hash, &new_hash)
        .await?
        .is_none()
    {
        return Err(ApiError::conflict_changed().into());
    }
    let revoked = wb_store::auth::revoke_user_sessions(&tx, user.id).await?;
    wb_store::audit::append(
        &tx,
        &NewAudit {
            organization_id: None,
            actor_type: ActorType::User,
            actor_id: Some(user.id),
            action: "user.password_changed",
            target_type: "app_user",
            target_id: Some(user.id.to_string()),
            outcome: AuditOutcome::Success,
            correlation_id: caller.request_id,
            details: json!({ "sessionsRevoked": revoked }),
            client_ip: caller.client_ip,
        },
    )
    .await?;
    wb_store::db::commit(tx).await?;
    Ok(clear_session(state, StatusCode::NO_CONTENT))
}

async fn change_password(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    caller: Caller,
    body: ApiBody,
) -> Result<Response, ApiError> {
    let req: ChangePasswordRequest = body.parse()?;
    password::check_new(&req.new_password, &caller.email)
        .map_err(|reason| ApiError::invalid(Some("newPassword"), reason))?;
    let ChangePasswordRequest {
        current_password,
        new_password,
    } = req;

    // The guessing of the current password goes through the throttle of login, keyed by the
    // caller's email and the socket address. A refusal looks like a wrong current password (403,
    // same body, no hashing) and is audited only when it starts a limited state.
    let reservation = match state.throttle.admit(&caller.email.to_lowercase(), ip) {
        Ok(reservation) => reservation,
        Err(refused) => {
            if refused.first_refusal {
                record_password_denied(&state, &caller).await?;
            }
            return Err(ApiError::forbidden());
        }
    };
    match change_password_checked(&state, &caller, current_password, new_password).await {
        Ok(res) => {
            reservation.success();
            Ok(res)
        }
        Err(PasswordError::WrongCurrent) => {
            reservation.failure();
            record_password_denied(&state, &caller).await?;
            Err(ApiError::forbidden())
        }
        Err(PasswordError::Api(e)) => {
            reservation.release();
            Err(e)
        }
    }
}

// ---- `wb-server admin create` ----

/// Why `admin create` did not create the user. The text names the field or the cause and never
/// holds the password, the hash or a database detail.
#[derive(Debug)]
pub enum AdminCreateError {
    /// A rule of 2.7 or 2.12; `reason` is fixed text.
    Invalid {
        field: &'static str,
        reason: &'static str,
    },
    Duplicate,
    Hash,
    Store(StoreError),
}

impl fmt::Display for AdminCreateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid { field, reason } => write!(f, "{field}: {reason}"),
            Self::Duplicate => f.write_str("email: a user with this email already exists"),
            Self::Hash => f.write_str("password hashing failed"),
            Self::Store(e) => write!(f, "database: {e}"),
        }
    }
}

impl std::error::Error for AdminCreateError {}

fn invalid(field: &'static str, e: ApiError) -> AdminCreateError {
    AdminCreateError::Invalid {
        field,
        reason: e.message,
    }
}

/// Creates an active installation admin (3A-09 to 3A-11, 3A-26). The rules are checked before the
/// database is touched; the row and its `user.created` record (`actor_type` `system`) are one
/// transaction.
pub async fn admin_create(
    db: &Db,
    hasher: &Hasher,
    email: &str,
    display_name: &str,
    password: Secret,
) -> Result<wb_store::auth::UserRow, AdminCreateError> {
    validate::email("email", email).map_err(|e| invalid("email", e))?;
    let display_name =
        validate::name("displayName", display_name).map_err(|e| invalid("displayName", e))?;
    password::check_new(&password.0, email).map_err(|reason| AdminCreateError::Invalid {
        field: "password",
        reason,
    })?;
    let hash = hasher
        .hash(password)
        .await
        .map_err(|_| AdminCreateError::Hash)?;

    let created = async {
        let mut conn = db.client().await?;
        let tx = wb_store::db::begin(&mut conn).await?;
        let user = wb_store::auth::insert_user(&tx, email, &display_name, &hash, true).await?;
        wb_store::audit::append(
            &tx,
            &NewAudit {
                organization_id: None,
                actor_type: ActorType::System,
                actor_id: None,
                action: "user.created",
                target_type: "app_user",
                target_id: Some(user.id.to_string()),
                outcome: AuditOutcome::Success,
                correlation_id: None,
                details: json!({ "isInstallationAdmin": true }),
                client_ip: None,
            },
        )
        .await?;
        wb_store::db::commit(tx).await?;
        Ok::<_, StoreError>(user)
    }
    .await;
    created.map_err(|e| match &e {
        StoreError::UniqueViolation { constraint } if constraint.contains("email") => {
            AdminCreateError::Duplicate
        }
        _ => AdminCreateError::Store(e),
    })
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::Arc;

    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use tower::ServiceExt;

    use super::*;
    use crate::api::router::build;
    use crate::api::state::testing::{body_json, empty, request, state};

    fn login_request(email: &str) -> LoginRequest {
        LoginRequest {
            email: email.to_owned(),
            password: "irrelevant".to_owned(),
        }
    }

    #[test]
    fn login_input_accepts_an_email_and_refuses_what_validate_email_refuses() {
        assert!(login_input(&login_request("a@b.co")).is_ok());
        for bad in ["", "ab", "no-at-sign", "a@@b", "a b@c.d", &"a@".repeat(200)] {
            let e = login_input(&login_request(bad)).expect_err(bad);
            assert_eq!(e.status.as_u16(), 400, "{bad}");
            assert_eq!(e.field.as_deref(), Some("email"));
        }
        // longer than the 254 bytes the column and the throttle map keys are sized for
        let long = format!("{}@example.com", "a".repeat(250));
        assert!(login_input(&login_request(&long)).is_err());
    }

    #[test]
    fn the_login_record_names_the_user_only_when_it_exists_and_never_the_email() {
        let at = Attempt {
            ip: "192.0.2.7".parse().unwrap(),
            request_id: None,
        };
        let anon = login_audit(None, "unknown_email", &at);
        assert_eq!(anon.actor_id, None);
        assert_eq!(anon.target_id, None);
        assert_eq!(anon.outcome, AuditOutcome::Denied);
        assert_eq!(anon.details, json!({ "reason": "unknown_email" }));
        assert_eq!(anon.action, "auth.login");

        let ok = login_audit(None, "ok", &at);
        assert_eq!(ok.outcome, AuditOutcome::Success);
        for reason in ["bad_password", "disabled", "throttled"] {
            assert_eq!(
                login_audit(None, reason, &at).outcome,
                AuditOutcome::Denied,
                "{reason}"
            );
        }
    }

    #[test]
    fn user_dto_has_no_password_field() {
        let mut u = stored_user(UserStatus::Active);
        u.password_hash = "$argon2id$secret-hash".into();
        u.is_installation_admin = true;
        let text = serde_json::to_string(&user_dto(&u)).unwrap();
        assert!(
            !text.contains("secret-hash") && !text.contains("password"),
            "{text}"
        );
        assert!(text.contains("\"isInstallationAdmin\":true"));
        assert!(text.contains("\"status\":\"active\""));
    }

    #[test]
    fn admin_create_error_text_names_the_cause_and_never_a_value() {
        let cases = [
            (
                AdminCreateError::Invalid {
                    field: "password",
                    reason: password::REASON_TOO_SHORT,
                },
                "password: password must have at least 12 characters",
            ),
            (
                AdminCreateError::Duplicate,
                "email: a user with this email already exists",
            ),
            (AdminCreateError::Hash, "password hashing failed"),
            (
                AdminCreateError::Store(StoreError::Unavailable("SQLSTATE 08006".into())),
                "database: ",
            ),
        ];
        for (e, want) in cases {
            assert!(e.to_string().starts_with(want), "{e}");
        }
    }

    fn stored_user(status: UserStatus) -> wb_store::auth::UserRow {
        wb_store::auth::UserRow {
            id: Uuid::nil(),
            email: "a@b.co".into(),
            display_name: "A".into(),
            password_hash: "$argon2id$x".into(),
            status,
            is_installation_admin: false,
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            last_login_at: None,
        }
    }

    /// 3A-15: only an active user with the right password gets through; a disabled account is
    /// refused even with the right password.
    #[test]
    fn only_an_active_user_with_the_right_password_may_log_in() {
        let active = stored_user(UserStatus::Active);
        let disabled = stored_user(UserStatus::Disabled);
        assert_eq!(login_verdict(None, true).err(), Some("unknown_email"));
        assert_eq!(login_verdict(None, false).err(), Some("unknown_email"));
        assert_eq!(login_verdict(Some(&disabled), true).err(), Some("disabled"));
        assert_eq!(
            login_verdict(Some(&disabled), false).err(),
            Some("disabled")
        );
        assert_eq!(
            login_verdict(Some(&active), false).err(),
            Some("bad_password")
        );
        assert!(login_verdict(Some(&active), true).is_ok());
    }

    #[test]
    fn the_mounts_are_the_four_auth_rows() {
        let got: Vec<_> = mounts().iter().map(|m| (m.method, m.path)).collect();
        assert_eq!(
            got,
            vec![
                (Method::Post, "/api/v1/auth/login"),
                (Method::Post, "/api/v1/auth/logout"),
                (Method::Get, "/api/v1/me"),
                (Method::Post, "/api/v1/me/password"),
            ]
        );
    }

    /// A login with a body that breaks an input rule is refused before the throttle, the database
    /// and the hasher are touched: the unmigrated base database of the test state would answer 500
    /// from any of them.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn login_answers_400_for_bad_input_without_touching_the_database() {
        let app = build(state().await, mounts());
        let post = |body: &str, ct: Option<&str>| {
            let mut b = request("POST", "/api/v1/auth/login");
            if let Some(ct) = ct {
                b = b.header("content-type", ct);
            }
            let mut req = b
                .header("content-length", body.len().to_string())
                .body(Body::from(body.to_owned()))
                .unwrap();
            // what `into_make_service_with_connect_info` adds in the running server
            req.extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 7], 40000))));
            req
        };
        let json = Some("application/json");
        let cases: [(&str, Option<&str>, u16, Option<&str>); 6] = [
            (
                r#"{"email":"not-an-email","password":"x"}"#,
                json,
                400,
                Some("email"),
            ),
            (r#"{"email":"a@b.co"}"#, json, 400, Some("password")),
            (
                r#"{"email":"a@b.co","password":"x","extra":1}"#,
                json,
                400,
                Some("extra"),
            ),
            ("not json", json, 400, None),
            (
                r#"{"email":"a@b.co","password":"x"}"#,
                Some("text/plain"),
                415,
                None,
            ),
            (r#"{"email":"a@b.co","password":"x"}"#, None, 415, None),
        ];
        for (body, ct, status, field) in cases {
            let res = app.clone().oneshot(post(body, ct)).await.unwrap();
            assert_eq!(res.status().as_u16(), status, "{body}");
            let v = body_json(res).await;
            assert_eq!(v["error"]["field"].as_str(), field, "{body}");
        }
    }

    /// Session routes without a cookie: 401, and no cookie is set or cleared.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn logout_me_and_password_need_a_session() {
        let app = build(state().await, mounts());
        for (m, p) in [
            ("POST", "/api/v1/auth/logout"),
            ("GET", "/api/v1/me"),
            ("POST", "/api/v1/me/password"),
        ] {
            let res = app.clone().oneshot(empty(request(m, p))).await.unwrap();
            assert_eq!(res.status().as_u16(), 401, "{m} {p}");
            assert!(!res.headers().contains_key("set-cookie"), "{m} {p}");
        }
    }

    fn json_post(uri: &str, body: &str) -> axum::http::Request<Body> {
        let mut req = request("POST", uri)
            .header("content-type", "application/json")
            .header("content-length", body.len().to_string())
            .body(Body::from(body.to_owned()))
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 7], 40000))));
        req
    }

    /// The database of the unit tests has no tables: a request that reads a user answers 500, one
    /// that appends an audit record answers 500, and one that touches nothing answers its own
    /// status. So: attempt 1 is admitted (reads a user: 500), attempt 2 is the first refusal (audit
    /// attempted: 500), attempts 3 and 4 are refusals of a state that was already reported: 429
    /// with no database access at all, no user read and no hash.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn throttled_logins_read_no_user_and_audit_only_the_first_refusal() {
        let mut st = state().await;
        st.throttle = Arc::new(crate::api::auth::throttle::Throttle::new(5, 1));
        let app = build(st.clone(), mounts());
        let body = r#"{"email":"a@b.co","password":"irrelevant-password"}"#;
        let mut statuses = Vec::new();
        let mut last = None;
        for _ in 0..4 {
            let res = app
                .clone()
                .oneshot(json_post("/api/v1/auth/login", body))
                .await
                .unwrap();
            statuses.push(res.status().as_u16());
            last = Some(res);
        }
        assert_eq!(statuses, [500, 500, 429, 429]);
        let last = last.unwrap();
        assert!(last.headers().contains_key("retry-after"));
        assert_eq!(body_json(last).await["error"]["code"], "rate.limited");
        // Every refusal is counted, the first one included although its audit append failed.
        let metrics = st.metrics.render();
        assert!(
            metrics.contains("wb_auth_logins_total{outcome=\"throttled\"} 3"),
            "{metrics}"
        );
    }

    /// 3: a refused password change answers 403 with the body of a wrong current password, hashes
    /// nothing, and is audited only on the transition (same method as above).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_throttled_password_change_answers_403_without_hashing_or_a_database_read() {
        use axum::extract::Request;
        use axum::middleware::{self, Next};
        use axum::routing::post;

        let mut st = state().await;
        st.throttle = Arc::new(crate::api::auth::throttle::Throttle::new(5, 1));
        let app = axum::Router::new()
            .route("/api/v1/me/password", post(change_password))
            .layer(middleware::from_fn(
                |mut req: Request, next: Next| async move {
                    req.extensions_mut().insert(Caller {
                        user_id: Uuid::nil(),
                        email: "A@Example.com".into(),
                        display_name: "A".into(),
                        is_installation_admin: false,
                        session_id: "0".repeat(64),
                        client_ip: None,
                        request_id: None,
                    });
                    next.run(req).await
                },
            ))
            .with_state(st.clone());
        let body = r#"{"currentPassword":"whatever","newPassword":"Zq7!vN2#pL9@xR4$"}"#;
        let mut statuses = Vec::new();
        let mut last = None;
        for _ in 0..4 {
            let res = app
                .clone()
                .oneshot(json_post("/api/v1/me/password", body))
                .await
                .unwrap();
            statuses.push(res.status().as_u16());
            last = Some(res);
        }
        assert_eq!(statuses, [500, 500, 403, 403]);
        let v = body_json(last.unwrap()).await;
        assert_eq!(v["error"]["code"], "auth.forbidden");
        assert_eq!(v["error"]["message"], "not allowed");
        // The throttle is keyed by the lower-cased email: login attempts share it.
        assert!(
            st.throttle
                .admit("a@example.com", [192, 0, 2, 7].into())
                .is_err()
        );
    }
}
