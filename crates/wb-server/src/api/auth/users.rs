//! User routes (docs/specs/WB-003-tasks.md 2.15): list, create, disable, reset password. Every
//! handler makes one `guard::check` call (installation permission `user.manage`) before it reads
//! the query or the body. Every write is one transaction: the change, the session revocation (when
//! it applies) and the audit record, appended last (2.11).

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use axum::routing::{get, post};
use serde_json::json;
use uuid::Uuid;
use wb_domain::entity::{ActorType, AuditOutcome, UserStatus};
use wb_store::audit::NewAudit;

use crate::api::auth::handlers::user_dto;
use crate::api::auth::password::{self, Secret};
use crate::api::dto::{CreateUserRequest, ResetPasswordRequest, UserPage};
use crate::api::error::ApiError;
use crate::api::extract::{ApiBody, IdPath, PageQuery, encode_uuid_cursor, json_response};
use crate::api::guard::{self, Target};
use crate::api::router::Mount;
use crate::api::routes::{Method, Permission};
use crate::api::state::{AppState, Caller};
use crate::api::validate;
use crate::projects;

pub fn mounts() -> Vec<Mount> {
    vec![
        Mount {
            method: Method::Get,
            path: "/api/v1/users",
            handler: get(list_users),
        },
        Mount {
            method: Method::Post,
            path: "/api/v1/users",
            handler: post(create_user),
        },
        Mount {
            method: Method::Post,
            path: "/api/v1/users/{userId}/disable",
            handler: post(disable_user),
        },
        Mount {
            method: Method::Post,
            path: "/api/v1/users/{userId}/reset-password",
            handler: post(reset_user_password),
        },
    ]
}

/// The audit record of a successful user action: `actor` is the caller, the target is the user.
fn user_audit<'a>(
    caller: &Caller,
    action: &'a str,
    target: Uuid,
    details: serde_json::Value,
) -> NewAudit<'a> {
    NewAudit {
        organization_id: None,
        actor_type: ActorType::User,
        actor_id: Some(caller.user_id),
        action,
        target_type: "app_user",
        target_id: Some(target.to_string()),
        outcome: AuditOutcome::Success,
        correlation_id: caller.request_id,
        details,
        client_ip: caller.client_ip,
    }
}

/// The fields of `POST /users` that need no database: email, display name (stored trimmed). The
/// password rules come after, in `password::check_new`.
fn create_input(req: &CreateUserRequest) -> Result<String, ApiError> {
    validate::email("email", &req.email)?;
    let display_name = validate::name("displayName", &req.display_name)?;
    password::check_new(&req.password, &req.email)
        .map_err(|reason| ApiError::invalid(Some("password"), reason))?;
    Ok(display_name)
}

async fn list_users(
    State(state): State<AppState>,
    caller: Caller,
    uri: Uri,
) -> Result<Response, ApiError> {
    guard::check(
        &state,
        &caller,
        Permission::UserManage,
        Target::Installation,
        None,
    )
    .await?;
    let page = PageQuery::from_uri(&uri)?;
    let after = page.uuid_cursor()?;
    let conn = state.db.client().await?;
    let rows = wb_store::auth::list_users(&conn, after, page.limit).await?;
    let next_cursor = page.next_cursor(&rows, |u| encode_uuid_cursor(u.id));
    let items = rows.iter().map(user_dto).collect();
    Ok(json_response(
        StatusCode::OK,
        &UserPage { items, next_cursor },
    ))
}

async fn create_user(
    State(state): State<AppState>,
    caller: Caller,
    body: ApiBody,
) -> Result<Response, ApiError> {
    guard::check(
        &state,
        &caller,
        Permission::UserManage,
        Target::Installation,
        Some("user.created"),
    )
    .await?;
    let req: CreateUserRequest = body.parse()?;
    let display_name = create_input(&req)?;
    // Hashed before the transaction opens: Argon2id takes tens of milliseconds and a pooled
    // connection with an open transaction must not wait for it.
    let hash = state
        .hasher
        .hash(Secret(req.password))
        .await
        .map_err(|_| ApiError::internal_logged("password hash failed"))?;
    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    // A unique violation on the email answers 409 `duplicate` through `From<StoreError>`.
    let user = wb_store::auth::insert_user(&tx, &req.email, &display_name, &hash, false).await?;
    wb_store::audit::append(
        &tx,
        &user_audit(
            &caller,
            "user.created",
            user.id,
            json!({ "isInstallationAdmin": false }),
        ),
    )
    .await?;
    wb_store::db::commit(tx).await?;
    Ok(json_response(StatusCode::CREATED, &user_dto(&user)))
}

async fn disable_user(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([user_id]): IdPath<1>,
) -> Result<Response, ApiError> {
    guard::check(
        &state,
        &caller,
        Permission::UserManage,
        Target::Installation,
        Some("user.disabled"),
    )
    .await?;
    let mut conn = state.db.client().await?;
    for _ in 0..projects::DISABLE_ATTEMPTS {
        let tx = wb_store::db::begin(&mut conn).await?;
        // D-1: 409 `conflict.last_admin` before anything is written (sessions stay live). `Retry`
        // drops `tx` (rollback) and starts over; the organization locks come before the user lock.
        if projects::check_user_disable(&tx, user_id).await? == projects::DisableCheck::Retry {
            continue;
        }
        let user = wb_store::auth::set_user_status(&tx, user_id, UserStatus::Disabled)
            .await?
            .ok_or_else(ApiError::not_found)?;
        let revoked = wb_store::auth::revoke_user_sessions(&tx, user_id).await?;
        wb_store::audit::append(
            &tx,
            &user_audit(
                &caller,
                "user.disabled",
                user.id,
                json!({ "sessionsRevoked": revoked }),
            ),
        )
        .await?;
        wb_store::db::commit(tx).await?;
        return Ok(json_response(StatusCode::OK, &user_dto(&user)));
    }
    Err(ApiError::conflict_changed())
}

async fn reset_user_password(
    State(state): State<AppState>,
    caller: Caller,
    IdPath([user_id]): IdPath<1>,
    body: ApiBody,
) -> Result<Response, ApiError> {
    guard::check(
        &state,
        &caller,
        Permission::UserManage,
        Target::Installation,
        Some("user.password_reset"),
    )
    .await?;
    let req: ResetPasswordRequest = body.parse()?;
    // The target's email is needed for the rule "not the email address". It is read with a plain
    // connection and the hash is made before the transaction opens (no open transaction waits for
    // Argon2id). A target that vanishes meanwhile is a 404 from the update below.
    let target = {
        let conn = state.db.client().await?;
        wb_store::auth::get_user(&conn, user_id)
            .await?
            .ok_or_else(ApiError::not_found)?
    };
    password::check_new(&req.password, &target.email)
        .map_err(|reason| ApiError::invalid(Some("password"), reason))?;
    let hash = state
        .hasher
        .hash(Secret(req.password))
        .await
        .map_err(|_| ApiError::internal_logged("password hash failed"))?;
    let mut conn = state.db.client().await?;
    let tx = wb_store::db::begin(&mut conn).await?;
    let user = wb_store::auth::set_password_hash(&tx, user_id, &hash)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let revoked = wb_store::auth::revoke_user_sessions(&tx, user_id).await?;
    wb_store::audit::append(
        &tx,
        &user_audit(
            &caller,
            "user.password_reset",
            user.id,
            json!({ "sessionsRevoked": revoked }),
        ),
    )
    .await?;
    wb_store::db::commit(tx).await?;
    Ok(json_response(StatusCode::OK, &user_dto(&user)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::routes::ROUTES;
    use crate::api::state::testing::{body_json, request, state};
    use axum::Router;
    use axum::body::Body;
    use axum::extract::Request;
    use axum::middleware::{self, Next};
    use tower::ServiceExt;

    fn caller(admin: bool) -> Caller {
        Caller {
            user_id: Uuid::nil(),
            email: "a@example.com".into(),
            display_name: "A".into(),
            is_installation_admin: admin,
            session_id: "0".repeat(64),
            client_ip: None,
            request_id: None,
        }
    }

    /// The four routes, with a layer that puts a fixed `Caller` into the extensions (the session
    /// layer's job). The database behind `state()` has no tables, so only the paths that answer
    /// before a query are reachable: the guard decision for an installation permission without
    /// `deny_action`, and the validation after it.
    async fn app(admin: bool) -> Router {
        let mut router = Router::new();
        for m in mounts() {
            router = router.route(m.path, m.handler);
        }
        router
            .layer(middleware::from_fn(
                move |mut req: Request, next: Next| async move {
                    req.extensions_mut().insert(caller(admin));
                    next.run(req).await
                },
            ))
            .with_state(state().await)
    }

    async fn send(app: &Router, method: &str, uri: &str, body: &str) -> (u16, serde_json::Value) {
        let req = request(method, uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_owned()))
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        (res.status().as_u16(), body_json(res).await)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mounts_are_the_four_user_rows_of_routes_with_user_manage() {
        let mounted = mounts();
        assert_eq!(mounted.len(), 4);
        for m in &mounted {
            let row = ROUTES
                .iter()
                .find(|r| r.method == m.method && r.path == m.path)
                .unwrap_or_else(|| panic!("{} is not a ROUTES row", m.path));
            assert_eq!(row.permission, Permission::UserManage, "{}", m.path);
        }
        let mut pairs: Vec<_> = mounted.iter().map(|m| (m.method, m.path)).collect();
        pairs.sort();
        pairs.dedup();
        assert_eq!(pairs.len(), 4, "no pair twice");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn list_users_answers_403_before_it_reads_the_query() {
        let app = app(false).await;
        let (status, body) = send(&app, "GET", "/api/v1/users?limit=0", "").await;
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (403, Some("auth.forbidden"))
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn list_users_names_the_bad_query_field_for_an_admin() {
        let app = app(true).await;
        for (uri, field) in [
            ("/api/v1/users?limit=0", "limit"),
            ("/api/v1/users?limit=201", "limit"),
            ("/api/v1/users?limit=x", "limit"),
            ("/api/v1/users?cursor=AAAA", "cursor"),
        ] {
            let (status, body) = send(&app, "GET", uri, "").await;
            assert_eq!(status, 400, "{uri}");
            assert_eq!(body["error"]["code"], "input.invalid", "{uri}");
            assert_eq!(body["error"]["field"], field, "{uri}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn create_user_validates_after_the_guard_and_names_the_field() {
        let app = app(true).await;
        let long = "x".repeat(201);
        let cases: Vec<(String, &str, &str)> = vec![
            (
                r#"{"email":"a@b.example","displayName":"A","password":"long-enough-pw","x":1}"#
                    .into(),
                "x",
                "unknown field",
            ),
            (
                r#"{"email":"a@b.example","displayName":"A"}"#.into(),
                "password",
                "missing field",
            ),
            (
                r#"{"email":"nope","displayName":"A","password":"long-enough-pw"}"#.into(),
                "email",
                "must be an email address",
            ),
            (
                format!(
                    r#"{{"email":"a@b.example","displayName":"{long}","password":"long-enough-pw"}}"#
                ),
                "displayName",
                "must hold 1 to 200 characters, without control or direction characters",
            ),
            (
                r#"{"email":"a@b.example","displayName":"A","password":"short"}"#.into(),
                "password",
                password::REASON_TOO_SHORT,
            ),
            (
                r#"{"email":"user@b.example","displayName":"A","password":"User@B.example"}"#
                    .into(),
                "password",
                password::REASON_EMAIL,
            ),
        ];
        for (body, field, message) in cases {
            let (status, got) = send(&app, "POST", "/api/v1/users", &body).await;
            assert_eq!(status, 400, "{body}");
            assert_eq!(got["error"]["field"], field, "{body}");
            assert_eq!(got["error"]["message"], message, "{body}");
            // fixed text: the password never comes back
            assert!(!got.to_string().contains("long-enough-pw"), "{body}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reset_and_disable_answer_404_for_a_path_that_is_not_a_uuid() {
        let app = app(true).await;
        for path in ["disable", "reset-password"] {
            let (status, _) = send(
                &app,
                "POST",
                &format!("/api/v1/users/not-a-uuid/{path}"),
                "{}",
            )
            .await;
            assert_eq!(status, 404, "{path}");
        }
    }
}
