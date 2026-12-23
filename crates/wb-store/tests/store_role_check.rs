//! The role check of `serve` (WB-008 8A-38, task A-08): which database roles are refused.
//!
//! Needs the throwaway cluster of `scripts/pg-test-cluster.sh` and FAILS without it. Grants to the
//! two test roles stay inside the test's own database. The throwaway roles are cluster-wide, so no
//! membership is ever given to `wb_app`.

#[expect(
    dead_code,
    reason = "shared helper module; each test file uses a part of it"
)]
mod common;

use common::{Session, TestDb};
use wb_store::db::role_refusal;
use wb_store::{Db, migrate};

const CAN_CHANGE: Option<&str> = Some("can change audit_record");

async fn setup() -> TestDb {
    let t = TestDb::create().await;
    migrate(&t.owner_url).await.expect("migrate");
    t
}

/// What `serve` would be told for the role of `url`.
async fn verdict(url: &str) -> Option<&'static str> {
    let db = Db::connect(url, 1).await.expect("connect");
    let conn = db.client().await.expect("connection");
    role_refusal(&conn).await.expect("the check answers")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_is_refused_and_the_application_role_until_it_may_change_the_audit_trail() {
    let t = setup().await;
    assert_eq!(verdict(&t.owner_url).await, Some("owns the database"));
    assert_eq!(verdict(&t.app_url).await, None, "the control");

    let owner = t.owner().await;
    for right in ["UPDATE", "DELETE", "TRUNCATE", "UPDATE (details)"] {
        let grant = format!("GRANT {right} ON audit_record TO wb_app");
        owner.batch_execute(&grant).await.expect("grant");
        assert_eq!(verdict(&t.app_url).await, CAN_CHANGE, "{right}");
        let revoke = format!("REVOKE {right} ON audit_record FROM wb_app");
        owner.batch_execute(&revoke).await.expect("revoke");
        assert_eq!(verdict(&t.app_url).await, None, "{right} revoked");
    }
}

/// The throwaway roles of one test, dropped also when it fails. Declare it before the database, so
/// that it drops after it: a role cannot go while a database holds its rights.
#[derive(Default)]
struct Roles {
    superuser: Option<Session>,
    names: Vec<String>,
}

impl Drop for Roles {
    fn drop(&mut self) {
        let Some(session) = self.superuser.take() else {
            return;
        };
        let sql = format!("DROP ROLE IF EXISTS {}", self.names.join(", "));
        // A thread of its own: `Drop` cannot await, and it also runs while a test unwinds.
        let dropped = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("runtime")
                .block_on(session.batch_execute(&sql))
        })
        .join();
        if !std::thread::panicking() {
            dropped
                .expect("cleanup thread")
                .expect("drop the test roles");
        }
    }
}

/// The cases that need a superuser to set up: each right once on a role that logs in as itself, and
/// once reached from a second login role through a membership without inherit.
#[tokio::test(flavor = "multi_thread")]
async fn each_right_refuses_held_directly_and_through_a_membership() {
    // Right, how the holder gets it, what both roles are told. `{r}` is the holder.
    const CASES: [(&str, &str, &str); 9] = [
        ("su", "ALTER ROLE {r} SUPERUSER", "is a superuser"),
        (
            "ex",
            "GRANT pg_execute_server_program TO {r}",
            "can become a superuser",
        ),
        (
            "wf",
            "GRANT pg_write_server_files TO {r}",
            "can become a superuser",
        ),
        ("cr", "ALTER ROLE {r} CREATEROLE", "can create roles"),
        (
            "db",
            "GRANT wb_owner TO {r} WITH INHERIT FALSE",
            "owns the database",
        ),
        (
            "sc",
            "ALTER SCHEMA public OWNER TO {r}",
            "owns the schema of audit_record",
        ),
        (
            "to",
            "ALTER TABLE audit_record OWNER TO {r}",
            "owns audit_record",
        ),
        (
            "up",
            "GRANT UPDATE ON audit_record TO {r}",
            "can change audit_record",
        ),
        (
            "wa",
            "GRANT pg_write_all_data TO {r}",
            "can change audit_record",
        ),
    ];
    let mut roles = Roles::default();
    let t = setup().await;
    let superuser = t.superuser().await;
    let password: String = superuser
        .query_one("SELECT replace(gen_random_uuid()::text, '-', '')", &[])
        .await
        .expect("a random password")
        .get(0);
    roles.superuser = Some(superuser);
    let superuser = roles.superuser.as_ref().expect("just set");
    let url = |role: &str| {
        let (_, host) = t.app_url.split_once('@').expect("userinfo");
        format!("postgres://{role}:{password}@{host}")
    };
    // The database name is unique, so are the role names. A superuser of its own sets the rights up
    // inside the test database.
    let admin_name = format!("wb_t_role_admin_{}", t.name);
    superuser
        .batch_execute(&format!(
            "CREATE ROLE {admin_name} LOGIN SUPERUSER PASSWORD '{password}'"
        ))
        .await
        .expect("create the setup role");
    roles.names.push(admin_name.clone());
    let admin = common::connect(&url(&admin_name)).await;

    let mut cases = Vec::new();
    for (short, right, rule) in CASES {
        let holder = format!("wb_t_role_{short}_{}", t.name);
        let member = format!("wb_t_role_{short}m_{}", t.name);
        for role in [&holder, &member] {
            let sql = format!("CREATE ROLE {role} LOGIN PASSWORD '{password}'");
            superuser.batch_execute(&sql).await.expect("create role");
            roles.names.push(role.clone());
        }
        admin
            .batch_execute(&right.replace("{r}", &holder))
            .await
            .expect(right);
        let membership = format!("GRANT {holder} TO {member} WITH INHERIT FALSE");
        admin.batch_execute(&membership).await.expect("membership");
        cases.push((holder, member, right, rule));
    }

    assert_eq!(verdict(&t.app_url).await, None, "the control");
    for (holder, member, right, rule) in cases {
        assert_eq!(verdict(&url(&holder)).await, Some(rule), "{right}");
        assert_eq!(verdict(&url(&member)).await, Some(rule), "member: {right}");
    }
}
