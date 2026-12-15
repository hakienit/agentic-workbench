//! WB-003 part A, `wb-server admin create`: 3A-09, 3A-10, 3A-11 (and the command half of 3A-26 is
//! in `a_audit.rs`). The password goes to the command on stdin, never as an argument.

mod a_common;
mod support;

use a_common::*;
use support::ServerOpts;
use support::db::TestDb;
use support::server::{admin_create, finish_commands};

/// An entry of the bundled common-password list that is plain lower-case letters and digits, so a
/// seed scan of the logs cannot match ordinary text. Read from the file, not written from memory.
fn common_entry() -> String {
    let list = std::fs::read_to_string(repo_file(
        "crates/wb-server/src/api/auth/common-passwords.txt",
    ))
    .expect("the bundled common-password list exists");
    list.lines()
        .find(|l| {
            l.chars().count() >= 12
                && l.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                && l.chars().any(|c| c.is_ascii_digit())
        })
        .expect("the list holds a plain alphanumeric entry of 12 or more characters")
        .to_string()
}

// ---------------------------------------------------------------------------------------------
// 3A-09
// ---------------------------------------------------------------------------------------------

/// 3A-09: Given no `app_user` row, when `admin create` reads a password of 12 or more characters
/// (T-5), then it exits 0 and one `active` user exists with `is_installation_admin = true` and a
/// `password_hash` that is an Argon2id PHC string. The password is exactly 12 characters: the
/// boundary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a09_admin_create_makes_an_active_installation_admin() {
    let db = TestDb::create().await;
    migrate_db(&db).await;
    let owner = db.owner().await;
    assert_eq!(
        a_common::count(&owner, "SELECT count(*) FROM app_user").await,
        0
    );

    let password = "Tw3lve-chars";
    assert_eq!(password.chars().count(), 12);
    let out = admin_create(&db, "first.admin@example.test", password).await;
    assert!(
        out.status.success(),
        "admin create must exit 0, got {:?}: {}",
        out.status,
        output_text(&out)
    );

    let rows = owner
        .query(
            "SELECT email::text, status, is_installation_admin, password_hash FROM app_user",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(rows.len(), 1, "exactly one user");
    assert_eq!(rows[0].get::<_, String>(0), "first.admin@example.test");
    assert_eq!(rows[0].get::<_, String>(1), "active");
    assert!(rows[0].get::<_, bool>(2), "is_installation_admin");
    let hash: String = rows[0].get(3);
    // PHC string: $argon2id$v=19$m=<kib>,t=<n>,p=<n>$<salt>$<hash>
    let parts: Vec<&str> = hash.split('$').collect();
    assert_eq!(parts.len(), 6, "a PHC string has five `$` fields: {hash}");
    assert_eq!(parts[0], "");
    assert_eq!(parts[1], "argon2id", "algorithm");
    assert_eq!(parts[2], "v=19", "version");
    assert!(
        parts[3].starts_with("m=") && parts[3].contains(",t=") && parts[3].contains(",p="),
        "parameters: {}",
        parts[3]
    );
    assert!(
        !parts[4].is_empty() && !parts[5].is_empty(),
        "salt and hash"
    );
    assert!(
        !hash.contains(password),
        "the hash must not hold the password"
    );
    finish_commands(&ServerOpts::for_db(&db)).await;
}

// ---------------------------------------------------------------------------------------------
// 3A-10
// ---------------------------------------------------------------------------------------------

/// 3A-10: Given a password shorter than 12 characters, only whitespace, or in the bundled
/// common-password list (per case), when `admin create` runs, then it exits non-zero and no row is
/// written, and its stderr names the field as `password:` (a refusal for another reason, such as an
/// unreachable database, must not pass). Extra cases from contract 2.7: 11 two-byte characters (length is counted in characters,
/// not bytes), the list compared lower-cased, and a password equal to the email in any letter case.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a10_admin_create_refuses_weak_passwords() {
    let db = TestDb::create().await;
    migrate_db(&db).await;
    let owner = db.owner().await;
    let common = common_entry();
    let email = "weak.pw.check@example.test";

    let cases: Vec<(&str, String, String)> = vec![
        ("empty", email.to_string(), String::new()),
        ("5 characters", email.to_string(), "short".to_string()),
        (
            "11 characters",
            email.to_string(),
            "elevenchars".to_string(),
        ),
        (
            "11 characters of 2 bytes each",
            email.to_string(),
            "é".repeat(11),
        ),
        ("only whitespace", email.to_string(), " ".repeat(14)),
        ("common password", email.to_string(), common.clone()),
        (
            "common password in capitals",
            email.to_string(),
            common.to_uppercase(),
        ),
        (
            "equal to the email",
            "pw.is.the.email@example.test".to_string(),
            "pw.is.the.email@example.test".to_string(),
        ),
        (
            "equal to the email in other letter case",
            "pw.is.the.other@example.test".to_string(),
            "PW.IS.THE.OTHER@EXAMPLE.TEST".to_string(),
        ),
    ];
    for (name, email, password) in cases {
        let out = admin_create(&db, &email, &password).await;
        assert!(
            !out.status.success() && out.status.code().is_some(),
            "{name}: admin create must exit non-zero, got {:?}",
            out.status
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("password:"),
            "{name}: stderr must name the field as `password:`, got: {stderr}"
        );
        assert_eq!(
            a_common::count(&owner, "SELECT count(*) FROM app_user").await,
            0,
            "{name}: no row may be written"
        );
    }
    finish_commands(&ServerOpts::for_db(&db)).await;
}

// ---------------------------------------------------------------------------------------------
// 3A-11
// ---------------------------------------------------------------------------------------------

/// 3A-11: Given an installation admin exists, when `admin create` runs with a new email, or with an
/// existing email in any letter case (per case), then a second installation admin is created in
/// the first case and the command exits non-zero with no row in the second, its stderr naming the
/// field as `email:`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a11_admin_create_adds_a_second_admin_but_not_a_duplicate_email() {
    let db = TestDb::create().await;
    migrate_db(&db).await;
    let owner = db.owner().await;
    let out = admin_create(&db, "first@example.test", ADMIN_PW).await;
    assert!(out.status.success(), "first admin: {}", output_text(&out));

    // New email: a second installation admin.
    let out = admin_create(&db, "second@example.test", USER_PW).await;
    assert!(
        out.status.success(),
        "a second admin with a new email must exit 0, got {:?}: {}",
        out.status,
        output_text(&out)
    );
    assert_eq!(
        a_common::count(
            &owner,
            "SELECT count(*) FROM app_user WHERE is_installation_admin AND status = 'active'"
        )
        .await,
        2
    );

    // Existing email, other letter case: refused, no row.
    for email in [
        "FIRST@example.test",
        "First@Example.Test",
        "first@example.test",
    ] {
        let out = admin_create(&db, email, "another-valid-pw-3").await;
        assert!(
            !out.status.success() && out.status.code().is_some(),
            "{email}: must exit non-zero, got {:?}",
            out.status
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("email:"),
            "{email}: stderr must name the field as `email:`, got: {stderr}"
        );
        assert_eq!(
            a_common::count(&owner, "SELECT count(*) FROM app_user").await,
            2,
            "{email}: no row may be written"
        );
    }
    finish_commands(&ServerOpts::for_db(&db)).await;
}
