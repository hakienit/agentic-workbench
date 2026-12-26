//! What the tests of WB-011 part A share: a tenancy, its members and the two definitions.
#![allow(dead_code)]

use crate::b_common::*;
use crate::support::{Client, Response};
use serde_json::{Value, json};

/// An organization with a workspace and two projects, made by the installation admin.
pub struct Tenancy {
    pub org: String,
    pub workspace: String,
    pub project: String,
    pub sibling: String,
}

pub async fn tenancy(w: &World, slug: &str) -> Tenancy {
    let org = mk_org(&w.admin, slug).await;
    let workspace = mk_ws(&w.admin, &org, "ws").await;
    let project = mk_project(&w.admin, &workspace, "one").await;
    let sibling = mk_project(&w.admin, &workspace, "two").await;
    Tenancy {
        org,
        workspace,
        project,
        sibling,
    }
}

/// A new user with `role` on one project only.
pub async fn member(
    w: &World,
    t: &Tenancy,
    project: &str,
    name: &str,
    role: &str,
) -> (String, Client) {
    let (id, client) = w.user(name).await;
    w.grant(&id, &t.org, Some(&t.workspace), Some(project), role)
        .await;
    (id, client)
}

pub fn repo_analyst() -> Value {
    json!({
        "name": "repo-analyst",
        "frameworkId": "claude-code",
        "promptTemplate": "Analyse the repository and write report.md.",
        "tools": ["fs.read", "fs.write"],
        "outputSchema": {"type": "object", "required": ["summary"]},
    })
}

pub fn agents_of(project: &str) -> String {
    format!("{API}/projects/{project}/agent-definitions")
}

pub fn workflows_of(project: &str) -> String {
    format!("{API}/projects/{project}/workflow-definitions")
}

pub fn task(key: &str, agent: &str, depends_on: &[&str]) -> Value {
    json!({"taskKey": key, "agentDefinitionId": agent, "dependsOn": depends_on})
}

pub fn workflow(name: &str, tasks: Vec<Value>) -> Value {
    json!({"name": name, "spec": {"tasks": tasks}})
}

pub async fn post(c: &Client, url: &str, body: Value) -> Response {
    send(c, "POST", url, Some(body)).await
}

pub async fn read(c: &Client, url: &str) -> Response {
    send(c, "GET", url, None).await
}

/// The answer of a 200, 201 or 202 as JSON.
pub fn body(r: &Response, want: u16) -> Value {
    assert_eq!(status(r), want, "{}", r.text());
    r.json()
}

pub fn id_of(v: &Value) -> String {
    v["id"].as_str().expect("an id").to_string()
}

/// Makes the agent and returns its id.
pub async fn mk_agent(c: &Client, project: &str, agent: Value) -> String {
    id_of(&body(&post(c, &agents_of(project), agent).await, 201))
}

/// Status, error code and error field of a refusal.
pub fn refused(r: &Response) -> (u16, String) {
    let answer: Value = r.json();
    let code = answer["error"]["code"].as_str().unwrap_or_default();
    (status(r), code.to_string())
}

pub fn not_found() -> (u16, String) {
    (404, "not_found".to_string())
}

pub fn forbidden() -> (u16, String) {
    (403, "auth.forbidden".to_string())
}
