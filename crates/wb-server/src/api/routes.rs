//! The route table of `docs/p0/02` section 6.2 and the rule table of `docs/p0/08` section 2, as data
//! (WB-001 contract 2.16, C5). `openapi.rs` builds the OpenAPI document from `ROUTES`; the M1 router
//! and CI-08 are built from the same table, so a route that is not here does not exist.
//!
//! Each route carries exactly one rule label (`Permission`). A rule with an extra condition in 08
//! section 2 keeps one label plus the free text `condition`.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

impl Method {
    /// Upper case, as written in the docs.
    #[cfg(test)]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }
}

/// The value of `x-permission`: the permission names of 08 section 2, plus four labels for rules of
/// that section that are not permissions (`Public`, `Authenticated`, `NodeOwner`, `MetricsBearer`).
/// They name existing rules and add no permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Permission {
    Public,
    Authenticated,
    NodeOwner,
    MetricsBearer,
    OrgCreate,
    OrgManage,
    ProjectCreate,
    ScopeRead,
    UserManage,
    MemberManage,
    NodeEnrollPersonal,
    NodeEnrollShared,
    NodeRead,
    NodeRevoke,
    AgentEdit,
    PolicyEdit,
    SecretWrite,
    SecretWriteProject,
    RunSubmit,
    RunRead,
    RunCancel,
    TaskRetrySuspended,
    ApprovalDecide,
    EvidenceRead,
    AuditRead,
}

impl Permission {
    #[cfg(test)]
    pub const ALL: &'static [Self] = &[
        Self::Public,
        Self::Authenticated,
        Self::NodeOwner,
        Self::MetricsBearer,
        Self::OrgCreate,
        Self::OrgManage,
        Self::ProjectCreate,
        Self::ScopeRead,
        Self::UserManage,
        Self::MemberManage,
        Self::NodeEnrollPersonal,
        Self::NodeEnrollShared,
        Self::NodeRead,
        Self::NodeRevoke,
        Self::AgentEdit,
        Self::PolicyEdit,
        Self::SecretWrite,
        Self::SecretWriteProject,
        Self::RunSubmit,
        Self::RunRead,
        Self::RunCancel,
        Self::TaskRetrySuspended,
        Self::ApprovalDecide,
        Self::EvidenceRead,
        Self::AuditRead,
    ];

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Authenticated => "authenticated",
            Self::NodeOwner => "node.owner",
            Self::MetricsBearer => "metrics.bearer",
            Self::OrgCreate => "org.create",
            Self::OrgManage => "org.manage",
            Self::ProjectCreate => "project.create",
            Self::ScopeRead => "scope.read",
            Self::UserManage => "user.manage",
            Self::MemberManage => "member.manage",
            Self::NodeEnrollPersonal => "node.enroll_personal",
            Self::NodeEnrollShared => "node.enroll_shared",
            Self::NodeRead => "node.read",
            Self::NodeRevoke => "node.revoke",
            Self::AgentEdit => "agent.edit",
            Self::PolicyEdit => "policy.edit",
            Self::SecretWrite => "secret.write",
            Self::SecretWriteProject => "secret.write_project",
            Self::RunSubmit => "run.submit",
            Self::RunRead => "run.read",
            Self::RunCancel => "run.cancel",
            Self::TaskRetrySuspended => "task.retry_suspended",
            Self::ApprovalDecide => "approval.decide",
            Self::EvidenceRead => "evidence.read",
            Self::AuditRead => "audit.read",
        }
    }

    /// A session is required (the route answers 401 without one).
    pub const fn needs_session(&self) -> bool {
        !matches!(self, Self::Public | Self::MetricsBearer)
    }

    /// The rule can refuse a signed-in caller (the route answers 403).
    pub const fn can_refuse(&self) -> bool {
        !matches!(
            self,
            Self::Public | Self::Authenticated | Self::MetricsBearer
        )
    }
}

/// A request or response body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Body {
    /// No body (a request without one, or a 204).
    None,
    /// A JSON object with no declared schema. Adding a real schema later is an additive change.
    Generic,
    /// A JSON body described by the named component schema of `dto.rs`.
    Schema(&'static str),
    /// A non-JSON body with this media type.
    Raw(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteSpec {
    pub method: Method,
    /// Full path with the `/api/v1` prefix where it applies; `{name}` marks a path parameter.
    pub path: &'static str,
    pub operation_id: &'static str,
    pub tag: &'static str,
    pub permission: Permission,
    /// Extra condition of 08 section 2, copied as free text.
    pub condition: Option<&'static str>,
    pub request: Body,
    pub response: Body,
    /// Success status: 200, 201, 202 or 204.
    pub success: u16,
    /// A collection route: takes `limit` and `cursor`, returns `nextCursor`.
    pub list: bool,
    /// The `Idempotency-Key` header is required (02 section 6.1).
    pub idempotency_key: bool,
}

impl RouteSpec {
    /// A path parameter is present, so the route can answer 404.
    pub fn has_path_param(&self) -> bool {
        self.path.contains('{')
    }

    // The status matrix of `docs/specs/WB-003-tasks.md` 2.9. Q-01 asserts it from a transcribed
    // copy, independently of these predicates.

    /// 400: the route has a request body, or is a list route (`limit`, `cursor`).
    pub fn answers_400(&self) -> bool {
        self.request != Body::None || self.list
    }

    /// 401: every route that needs a session, plus `login` (wrong credentials) and `getMetrics`
    /// (wrong or missing bearer token).
    pub fn answers_401(&self) -> bool {
        self.permission.needs_session() || self.is("login") || self.is("getMetrics")
    }

    /// 403: the rule can refuse a signed-in caller, plus every method other than GET (the `Origin`
    /// check).
    pub fn answers_403(&self) -> bool {
        self.permission.can_refuse() || self.is_write()
    }

    /// 404: the route has a path parameter, plus `getMetrics` (token not configured) and
    /// `createNodeEnrollment` (the organization, workspace or node of the body is not visible to
    /// the caller; WB-008 2.8, change-procedure entry 4).
    pub fn answers_404(&self) -> bool {
        self.has_path_param() || self.is("getMetrics") || self.is("createNodeEnrollment")
    }

    /// 409: state-changing routes, which are every method except GET (02 section 6.1).
    pub fn answers_409(&self) -> bool {
        self.is_write()
    }

    /// 413: body too large; every method other than GET.
    pub fn answers_413(&self) -> bool {
        self.is_write()
    }

    /// 415: content type is not JSON; every method other than GET.
    pub fn answers_415(&self) -> bool {
        self.is_write()
    }

    /// 421: `Host` not served; every operation.
    pub fn answers_421(&self) -> bool {
        true
    }

    /// 422: the body has the declared shape but a value breaks a rule of the definition
    /// (`input.unprocessable`; WB-011-tasks 2.1). The two `create` routes of definitions only.
    pub fn answers_422(&self) -> bool {
        self.is("createAgentDefinition") || self.is("createWorkflowDefinition")
    }

    /// 429 with a `Retry-After` header: the login throttle, `login` only.
    pub fn answers_429(&self) -> bool {
        self.is("login")
    }

    /// 500: every operation.
    pub fn answers_500(&self) -> bool {
        true
    }

    /// 503: not ready, `getReadyz` only.
    pub fn answers_503(&self) -> bool {
        self.is("getReadyz")
    }

    fn is(&self, operation_id: &str) -> bool {
        self.operation_id == operation_id
    }

    fn is_write(&self) -> bool {
        self.method != Method::Get
    }

    /// Path parameter names, in order of appearance.
    pub fn path_params(&self) -> impl Iterator<Item = &'static str> {
        self.path
            .split('/')
            .filter_map(|s| s.strip_prefix('{')?.strip_suffix('}'))
    }
}

/// Defaults per method: GET answers 200 with a generic body, POST and PUT take and return a generic
/// body with 200, DELETE has no bodies and answers 204.
const fn route(
    method: Method,
    path: &'static str,
    operation_id: &'static str,
    tag: &'static str,
    permission: Permission,
) -> RouteSpec {
    let (request, response, success) = match method {
        Method::Get => (Body::None, Body::Generic, 200),
        Method::Post | Method::Put => (Body::Generic, Body::Generic, 200),
        Method::Delete => (Body::None, Body::None, 204),
    };
    RouteSpec {
        method,
        path,
        operation_id,
        tag,
        permission,
        condition: None,
        request,
        response,
        success,
        list: false,
        idempotency_key: false,
    }
}

const fn get(p: &'static str, op: &'static str, tag: &'static str, perm: Permission) -> RouteSpec {
    route(Method::Get, p, op, tag, perm)
}

const fn post(p: &'static str, op: &'static str, tag: &'static str, perm: Permission) -> RouteSpec {
    route(Method::Post, p, op, tag, perm)
}

const fn put(p: &'static str, op: &'static str, tag: &'static str, perm: Permission) -> RouteSpec {
    route(Method::Put, p, op, tag, perm)
}

const fn delete(
    p: &'static str,
    op: &'static str,
    tag: &'static str,
    perm: Permission,
) -> RouteSpec {
    route(Method::Delete, p, op, tag, perm)
}

impl RouteSpec {
    const fn cond(self, text: &'static str) -> Self {
        Self {
            condition: Some(text),
            ..self
        }
    }

    const fn req(self, body: Body) -> Self {
        Self {
            request: body,
            ..self
        }
    }

    const fn res(self, body: Body) -> Self {
        Self {
            response: body,
            ..self
        }
    }

    const fn status(self, success: u16) -> Self {
        Self { success, ..self }
    }

    const fn list(self) -> Self {
        Self { list: true, ..self }
    }

    const fn idem(self) -> Self {
        Self {
            idempotency_key: true,
            ..self
        }
    }
}

use Body::{Raw, Schema};
use Permission as P;

const IN_ORG: &str = "organization scope admin only";

/// The 66 operations of contract 2.16, `changeMyPassword` and `setNodeRootfulRuntime` (WB-012), in the
/// order of its table. `{scope}` rows are expanded to `organizations`, `workspaces` and `projects`,
/// keeping `{id}`.
pub const ROUTES: &[RouteSpec] = &[
    // 1 to 3: session
    post("/api/v1/auth/login", "login", "auth", P::Public)
        .req(Schema("LoginRequest"))
        .res(Schema("UserDto")),
    post("/api/v1/auth/logout", "logout", "auth", P::Authenticated)
        .req(Body::None)
        .res(Body::None)
        .status(204),
    get("/api/v1/me", "getMe", "auth", P::Authenticated).res(Schema("UserDto")),
    // 3a: change own password (PM-4 (a), 08 section 2: authenticated)
    post(
        "/api/v1/me/password",
        "changeMyPassword",
        "auth",
        P::Authenticated,
    )
    .req(Schema("ChangePasswordRequest"))
    .res(Body::None)
    .status(204),
    // 4 to 10: tenancy
    get(
        "/api/v1/organizations",
        "listOrganizations",
        "organizations",
        P::Authenticated,
    )
    .cond("filtered by membership")
    .res(Schema("OrganizationPage"))
    .list(),
    post(
        "/api/v1/organizations",
        "createOrganization",
        "organizations",
        P::OrgCreate,
    )
    .req(Schema("CreateOrganizationRequest"))
    .res(Schema("OrganizationDto"))
    .status(201),
    get(
        "/api/v1/organizations/{orgId}/workspaces",
        "listWorkspaces",
        "workspaces",
        P::ScopeRead,
    )
    .res(Schema("WorkspacePage"))
    .list(),
    post(
        "/api/v1/organizations/{orgId}/workspaces",
        "createWorkspace",
        "workspaces",
        P::OrgManage,
    )
    .req(Schema("CreateWorkspaceRequest"))
    .res(Schema("WorkspaceDto"))
    .status(201),
    get(
        "/api/v1/workspaces/{wsId}/projects",
        "listProjects",
        "projects",
        P::ScopeRead,
    )
    .res(Schema("ProjectPage"))
    .list(),
    get(
        "/api/v1/projects/{projectId}",
        "getProject",
        "projects",
        P::ScopeRead,
    )
    .res(Schema("ProjectDto")),
    post(
        "/api/v1/workspaces/{wsId}/projects",
        "createProject",
        "projects",
        P::ProjectCreate,
    )
    .req(Schema("CreateProjectRequest"))
    .res(Schema("ProjectDto"))
    .status(201),
    // 11 to 14: users
    get("/api/v1/users", "listUsers", "users", P::UserManage)
        .res(Schema("UserPage"))
        .list(),
    post("/api/v1/users", "createUser", "users", P::UserManage)
        .req(Schema("CreateUserRequest"))
        .res(Schema("UserDto"))
        .status(201),
    post(
        "/api/v1/users/{userId}/disable",
        "disableUser",
        "users",
        P::UserManage,
    )
    .req(Body::None)
    .res(Schema("UserDto")),
    post(
        "/api/v1/users/{userId}/reset-password",
        "resetUserPassword",
        "users",
        P::UserManage,
    )
    .req(Schema("ResetPasswordRequest"))
    .res(Schema("UserDto")),
    // 15 to 23: members, per scope
    get(
        "/api/v1/organizations/{id}/members",
        "listOrganizationMembers",
        "members",
        P::ScopeRead,
    )
    .res(Schema("MembershipPage"))
    .list(),
    get(
        "/api/v1/workspaces/{id}/members",
        "listWorkspaceMembers",
        "members",
        P::ScopeRead,
    )
    .res(Schema("MembershipPage"))
    .list(),
    get(
        "/api/v1/projects/{id}/members",
        "listProjectMembers",
        "members",
        P::ScopeRead,
    )
    .res(Schema("MembershipPage"))
    .list(),
    put(
        "/api/v1/organizations/{id}/members/{userId}",
        "putOrganizationMember",
        "members",
        P::MemberManage,
    )
    .req(Schema("PutMemberRequest"))
    .res(Schema("MembershipDto")),
    put(
        "/api/v1/workspaces/{id}/members/{userId}",
        "putWorkspaceMember",
        "members",
        P::MemberManage,
    )
    .req(Schema("PutMemberRequest"))
    .res(Schema("MembershipDto")),
    put(
        "/api/v1/projects/{id}/members/{userId}",
        "putProjectMember",
        "members",
        P::MemberManage,
    )
    .req(Schema("PutMemberRequest"))
    .res(Schema("MembershipDto")),
    delete(
        "/api/v1/organizations/{id}/members/{userId}",
        "deleteOrganizationMember",
        "members",
        P::MemberManage,
    ),
    delete(
        "/api/v1/workspaces/{id}/members/{userId}",
        "deleteWorkspaceMember",
        "members",
        P::MemberManage,
    ),
    delete(
        "/api/v1/projects/{id}/members/{userId}",
        "deleteProjectMember",
        "members",
        P::MemberManage,
    ),
    // 24 to 30: nodes (typed bodies of docs/specs/WB-008-tasks.md 2.8)
    post(
        "/api/v1/node-enrollments",
        "createNodeEnrollment",
        "nodes",
        P::NodeEnrollPersonal,
    )
    .cond(
        "kind `shared`, or re-enrolling a shared node, needs node.enroll_shared; \
             re-enrolling a personal node only by its owner",
    )
    .req(Schema("CreateNodeEnrollmentRequest"))
    .res(Schema("NodeEnrollmentDto"))
    .status(201),
    post(
        "/api/v1/nodes/{nodeId}/activate",
        "activateNode",
        "nodes",
        P::NodeEnrollShared,
    )
    .req(Schema("ActivateNodeRequest"))
    .res(Schema("NodeDto")),
    get("/api/v1/nodes", "listNodes", "nodes", P::NodeRead)
        .res(Schema("NodePage"))
        .list()
        .cond("filtered by membership, or the owner of a personal node"),
    get("/api/v1/nodes/{nodeId}", "getNode", "nodes", P::NodeRead)
        .res(Schema("NodeDto"))
        .cond("or the owner of a personal node"),
    post(
        "/api/v1/nodes/{nodeId}/disable",
        "disableNode",
        "nodes",
        P::NodeRevoke,
    )
    .cond("or the node owner; writes disabled_by")
    .req(Body::None)
    .res(Schema("NodeDto")),
    post(
        "/api/v1/nodes/{nodeId}/enable",
        "enableNode",
        "nodes",
        P::NodeRevoke,
    )
    .cond("or the node owner when disabled_by is the owner")
    .req(Body::None)
    .res(Schema("NodeDto")),
    put(
        "/api/v1/nodes/{nodeId}/rootful-runtime",
        "setNodeRootfulRuntime",
        "nodes",
        P::NodeEnrollShared,
    )
    .req(Schema("SetNodeRootfulRuntimeRequest"))
    .res(Body::None)
    .status(204),
    get(
        "/api/v1/nodes/{nodeId}/trust-grants",
        "listNodeTrustGrants",
        "nodes",
        P::NodeOwner,
    )
    .list(),
    // 31 to 34: agents
    get(
        "/api/v1/agent-frameworks",
        "listAgentFrameworks",
        "agents",
        P::Authenticated,
    )
    .res(Schema("AgentFrameworkPage"))
    .list(),
    get(
        "/api/v1/projects/{projectId}/agent-definitions",
        "listAgentDefinitions",
        "agents",
        P::ScopeRead,
    )
    .res(Schema("AgentDefinitionPage"))
    .list(),
    get(
        "/api/v1/agent-definitions/{id}",
        "getAgentDefinition",
        "agents",
        P::ScopeRead,
    )
    .res(Schema("AgentDefinitionDto")),
    post(
        "/api/v1/projects/{projectId}/agent-definitions",
        "createAgentDefinition",
        "agents",
        P::AgentEdit,
    )
    .req(Schema("CreateAgentDefinitionRequest"))
    .res(Schema("AgentDefinitionDto"))
    .status(201),
    // 35 to 40: execution policy, per scope
    get(
        "/api/v1/organizations/{id}/execution-policy",
        "getOrganizationExecutionPolicy",
        "policy",
        P::ScopeRead,
    ),
    get(
        "/api/v1/workspaces/{id}/execution-policy",
        "getWorkspaceExecutionPolicy",
        "policy",
        P::ScopeRead,
    ),
    get(
        "/api/v1/projects/{id}/execution-policy",
        "getProjectExecutionPolicy",
        "policy",
        P::ScopeRead,
    ),
    put(
        "/api/v1/organizations/{id}/execution-policy",
        "putOrganizationExecutionPolicy",
        "policy",
        P::PolicyEdit,
    )
    .cond(IN_ORG),
    put(
        "/api/v1/workspaces/{id}/execution-policy",
        "putWorkspaceExecutionPolicy",
        "policy",
        P::PolicyEdit,
    ),
    put(
        "/api/v1/projects/{id}/execution-policy",
        "putProjectExecutionPolicy",
        "policy",
        P::PolicyEdit,
    ),
    // 41 to 46: secrets (GET returns metadata only, never a value)
    get(
        "/api/v1/provider-keys",
        "listProviderKeys",
        "secrets",
        P::SecretWrite,
    )
    .list(),
    put(
        "/api/v1/provider-keys/{provider}",
        "putProviderKey",
        "secrets",
        P::SecretWrite,
    ),
    delete(
        "/api/v1/provider-keys/{provider}",
        "deleteProviderKey",
        "secrets",
        P::SecretWrite,
    ),
    get(
        "/api/v1/projects/{projectId}/git-credential",
        "getGitCredential",
        "secrets",
        P::SecretWriteProject,
    ),
    put(
        "/api/v1/projects/{projectId}/git-credential",
        "putGitCredential",
        "secrets",
        P::SecretWriteProject,
    ),
    delete(
        "/api/v1/projects/{projectId}/git-credential",
        "deleteGitCredential",
        "secrets",
        P::SecretWriteProject,
    ),
    // 47 to 48: workflow definitions
    get(
        "/api/v1/projects/{projectId}/workflow-definitions",
        "listWorkflowDefinitions",
        "workflows",
        P::ScopeRead,
    )
    .res(Schema("WorkflowDefinitionPage"))
    .list(),
    post(
        "/api/v1/projects/{projectId}/workflow-definitions",
        "createWorkflowDefinition",
        "workflows",
        P::AgentEdit,
    )
    .req(Schema("CreateWorkflowDefinitionRequest"))
    .res(Schema("WorkflowDefinitionDto"))
    .status(201),
    // 49 to 55: runs
    post(
        "/api/v1/projects/{projectId}/workflow-runs",
        "submitWorkflowRun",
        "runs",
        P::RunSubmit,
    )
    .req(Schema("SubmitRunRequest"))
    .res(Schema("WorkflowRunDto"))
    .status(202)
    .idem(),
    get(
        "/api/v1/projects/{projectId}/workflow-runs",
        "listWorkflowRuns",
        "runs",
        P::RunRead,
    )
    .list(),
    get(
        "/api/v1/workflow-runs/{runId}",
        "getWorkflowRun",
        "runs",
        P::RunRead,
    )
    .res(Schema("WorkflowRunDto")),
    post(
        "/api/v1/workflow-runs/{runId}/cancel",
        "cancelWorkflowRun",
        "runs",
        P::RunCancel,
    )
    .req(Body::None),
    get(
        "/api/v1/workflow-runs/{runId}/events",
        "listWorkflowRunEvents",
        "runs",
        P::RunRead,
    )
    .res(Schema("EventPage"))
    .list(),
    get(
        "/api/v1/workflow-runs/{runId}/stream",
        "streamWorkflowRun",
        "runs",
        P::RunRead,
    )
    .res(Raw("text/event-stream")),
    post(
        "/api/v1/workflow-tasks/{taskId}/resolve",
        "resolveWorkflowTask",
        "runs",
        P::TaskRetrySuspended,
    ),
    // 56 to 58: approvals
    get(
        "/api/v1/approvals",
        "listApprovals",
        "approvals",
        P::RunRead,
    )
    .list(),
    post(
        "/api/v1/approvals/{id}/grant",
        "grantApproval",
        "approvals",
        P::ApprovalDecide,
    ),
    post(
        "/api/v1/approvals/{id}/reject",
        "rejectApproval",
        "approvals",
        P::ApprovalDecide,
    ),
    // 59 to 61: evidence
    get(
        "/api/v1/workflow-runs/{runId}/evidence",
        "listWorkflowRunEvidence",
        "evidence",
        P::EvidenceRead,
    )
    .res(Schema("EvidencePage"))
    .list(),
    get(
        "/api/v1/evidence/{evidenceId}",
        "getEvidence",
        "evidence",
        P::EvidenceRead,
    )
    .res(Schema("EvidenceDto")),
    get(
        "/api/v1/evidence/{evidenceId}/content",
        "getEvidenceContent",
        "evidence",
        P::EvidenceRead,
    )
    .res(Raw("application/octet-stream")),
    // 62 to 66: audit and operations
    get(
        "/api/v1/audit-records",
        "listAuditRecords",
        "audit",
        P::AuditRead,
    )
    .res(Schema("AuditRecordPage"))
    .list(),
    get(
        "/api/v1/openapi.json",
        "getOpenApiDocument",
        "operations",
        P::Authenticated,
    ),
    get("/healthz", "getHealthz", "operations", P::Public),
    get("/readyz", "getReadyz", "operations", P::Public),
    get("/metrics", "getMetrics", "operations", P::MetricsBearer).res(Raw("text/plain")),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn there_are_68_routes_with_unique_method_and_path() {
        assert_eq!(ROUTES.len(), 68);
        let keys: HashSet<_> = ROUTES.iter().map(|r| (r.method, r.path)).collect();
        assert_eq!(keys.len(), 68);
        let ops: HashSet<_> = ROUTES.iter().map(|r| r.operation_id).collect();
        assert_eq!(ops.len(), 68, "operation ids are unique");
    }

    #[test]
    fn route_67_is_change_my_password_after_get_me() {
        let at = ROUTES
            .iter()
            .position(|r| r.operation_id == "getMe")
            .unwrap();
        let r = &ROUTES[at + 1];
        assert_eq!((r.method, r.path), (Method::Post, "/api/v1/me/password"));
        assert_eq!(r.operation_id, "changeMyPassword");
        assert_eq!(r.tag, "auth");
        assert_eq!(r.permission, Permission::Authenticated);
        assert_eq!(r.request, Schema("ChangePasswordRequest"));
        assert_eq!((r.response, r.success), (Body::None, 204));
        assert!(!r.idempotency_key && !r.list && r.condition.is_none());
    }

    #[test]
    fn labels_are_unique_and_there_are_25_of_them() {
        let labels: HashSet<_> = Permission::ALL.iter().map(|p| p.as_str()).collect();
        assert_eq!(labels.len(), Permission::ALL.len());
        assert_eq!(labels.len(), 25);
        for four in ["public", "authenticated", "node.owner", "metrics.bearer"] {
            assert!(labels.contains(four));
        }
    }

    #[test]
    fn every_path_is_well_formed() {
        for r in ROUTES {
            assert!(r.path.starts_with('/'), "{}", r.path);
            assert!(!r.path.ends_with('/'), "{}", r.path);
            let open = r.path.matches('{').count();
            let close = r.path.matches('}').count();
            assert_eq!(open, close, "{}", r.path);
            assert_eq!(r.path_params().count(), open, "{}", r.path);
            let prefixed = r.path.starts_with("/api/v1/");
            let outside = ["/healthz", "/readyz", "/metrics"].contains(&r.path);
            assert!(prefixed != outside, "{}", r.path);
        }
    }

    #[test]
    fn success_codes_and_bodies_agree() {
        for r in ROUTES {
            assert!([200, 201, 202, 204].contains(&r.success), "{}", r.path);
            assert_eq!(r.success == 204, r.response == Body::None, "{}", r.path);
            if r.method == Method::Get || r.method == Method::Delete {
                assert_eq!(r.request, Body::None, "{}", r.path);
            }
            if r.list {
                assert_eq!(r.method, Method::Get, "{}", r.path);
            }
        }
    }

    #[test]
    fn only_the_run_submit_route_requires_the_idempotency_key() {
        let with: Vec<_> = ROUTES.iter().filter(|r| r.idempotency_key).collect();
        assert_eq!(with.len(), 1);
        assert_eq!(with[0].method, Method::Post);
        assert_eq!(with[0].path, "/api/v1/projects/{projectId}/workflow-runs");
        assert_eq!(with[0].success, 202);
    }

    #[test]
    fn error_rules() {
        let login = &ROUTES[0];
        assert_eq!(login.path, "/api/v1/auth/login");
        assert!(login.answers_400() && login.answers_401() && login.answers_403());
        assert!(!login.answers_404() && login.answers_409());
        let health = ROUTES.iter().find(|r| r.path == "/healthz").unwrap();
        assert!(!health.answers_400() && !health.answers_401() && !health.answers_403());
        assert!(!health.answers_404() && !health.answers_409());
        let metrics = ROUTES.iter().find(|r| r.path == "/metrics").unwrap();
        assert!(metrics.answers_401() && !metrics.answers_403() && metrics.answers_404());
        let me = ROUTES.iter().find(|r| r.path == "/api/v1/me").unwrap();
        assert!(me.answers_401() && !me.answers_403());
        let get_project = ROUTES
            .iter()
            .find(|r| r.path == "/api/v1/projects/{projectId}")
            .unwrap();
        assert!(
            get_project.answers_401() && get_project.answers_403() && get_project.answers_404()
        );
        assert!(!get_project.answers_400() && !get_project.answers_409());
    }

    fn find(operation_id: &str) -> &'static RouteSpec {
        ROUTES
            .iter()
            .find(|r| r.operation_id == operation_id)
            .unwrap()
    }

    /// The status matrix of 2.9 for the rows where it differs from the plain rule labels.
    #[test]
    fn status_matrix_of_2_9() {
        // 400 on a list route without a body.
        let users = find("listUsers");
        assert!(users.answers_400() && users.request == Body::None);
        // 403 on a write whose rule cannot refuse (the Origin check): login, logout.
        assert!(find("logout").answers_403() && find("changeMyPassword").answers_403());
        // 401 and 404 only where named.
        let health = find("getHealthz");
        assert!(!health.answers_401() && !health.answers_404() && !health.answers_403());
        // 413, 415 on every method other than GET.
        for r in ROUTES {
            let write = r.method != Method::Get;
            assert_eq!(r.answers_413(), write, "{}", r.operation_id);
            assert_eq!(r.answers_415(), write, "{}", r.operation_id);
            assert_eq!(r.answers_409(), write, "{}", r.operation_id);
            assert!(!write || r.answers_403(), "{}", r.operation_id);
            // 421 and 500 on every operation.
            assert!(r.answers_421() && r.answers_500(), "{}", r.operation_id);
            // 429 login only, 503 getReadyz only.
            assert_eq!(r.answers_429(), r.operation_id == "login");
            assert_eq!(r.answers_503(), r.operation_id == "getReadyz");
        }
        // 404 on a path parameter, and besides on getMetrics and createNodeEnrollment only (the
        // organization, workspace or node of its body can be invisible: WB-008 2.8).
        for r in ROUTES {
            assert_eq!(
                r.answers_404(),
                r.path.contains('{')
                    || matches!(r.operation_id, "getMetrics" | "createNodeEnrollment"),
                "{}",
                r.operation_id
            );
        }
        // 401: every route but the two without a session, and those two name it themselves.
        let without: Vec<_> = ROUTES
            .iter()
            .filter(|r| !r.answers_401())
            .map(|r| r.operation_id)
            .collect();
        assert_eq!(without, ["getHealthz", "getReadyz"]);
    }

    #[test]
    fn only_the_two_create_definition_routes_answer_422() {
        let with: Vec<_> = ROUTES
            .iter()
            .filter(|r| r.answers_422())
            .map(|r| r.operation_id)
            .collect();
        assert_eq!(with, ["createAgentDefinition", "createWorkflowDefinition"]);
        // The shape of the body is checked first: a body that is not the declared one is a 400.
        assert!(with.iter().all(|op| find(op).answers_400()));
    }

    #[test]
    fn conditions_are_the_seven_of_the_contract() {
        let with: Vec<_> = ROUTES
            .iter()
            .filter(|r| r.condition.is_some())
            .map(|r| (r.method, r.path))
            .collect();
        assert_eq!(with.len(), 7);
        assert!(with.contains(&(Method::Get, "/api/v1/nodes")));
        assert!(with.contains(&(Method::Get, "/api/v1/nodes/{nodeId}")));
        assert!(with.contains(&(Method::Get, "/api/v1/organizations")));
        assert!(with.contains(&(Method::Post, "/api/v1/node-enrollments")));
        assert!(with.contains(&(Method::Post, "/api/v1/nodes/{nodeId}/disable")));
        assert!(with.contains(&(Method::Post, "/api/v1/nodes/{nodeId}/enable")));
        // D40: only the organization row carries the admin-only condition.
        assert_eq!(
            with.iter()
                .filter(|(m, p)| *m == Method::Put && p.ends_with("/execution-policy"))
                .collect::<Vec<_>>(),
            [&(Method::Put, "/api/v1/organizations/{id}/execution-policy")]
        );
    }
}
