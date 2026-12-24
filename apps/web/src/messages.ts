// The one English message catalogue (WB-005 PM-9 (a)): every UI text lives here, no i18n library.
// Parameterised texts are functions. The keys are a contract with the e2e specs (WB-005-tasks 2.4).
// Server messages are never shown as they are: `errors` maps the stable `code` to a text that
// says what to do (DEP-6).

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

const generic = (requestId: string | null) =>
  requestId
    ? `Something went wrong. Try again. If it keeps happening, report request ID ${requestId}.`
    : "Something went wrong. Try again. If it keeps happening, report it to your administrator.";

export const messages = {
  app: { name: "Workbench" },
  login: {
    title: "Sign in",
    email: "Email",
    password: "Password",
    submit: "Sign in",
    failed: "The email or password is not correct.",
    sessionEnded: "Your session has ended. Sign in again.",
    signOutFailed:
      "Sign-out did not reach the server. Your session may still be active. Try signing out again.",
    signOutAgain: "Sign out again",
  },
  header: {
    signOut: "Sign out",
    signedInAs: (name: string) => `Signed in as ${name}`,
  },
  nav: { label: "Main", organizations: "Organizations", nodes: "Nodes", users: "Users" },
  org: {
    listTitle: "Organizations",
    new: "New organization",
    emptyAdmin: "No organizations yet. Create the first organization.",
    emptyMember: "You are not a member of any organization yet. Ask an administrator to add you.",
    workspacesTab: "Workspaces",
    membersTab: "Members",
    pageTitle: "Organization",
    kind: "organization",
    breadcrumbs: "Breadcrumbs",
    sections: "Organization sections",
  },
  ws: {
    listTitle: "Workspaces",
    new: "New workspace",
    empty: "No workspaces yet. Create the first workspace.",
    projectsTab: "Projects",
    membersTab: "Members",
    pageTitle: "Workspace",
    kind: "workspace",
    breadcrumbs: "Breadcrumbs",
    sections: "Workspace sections",
  },
  project: {
    listTitle: "Projects",
    new: "New project",
    empty: "No projects yet. Create the first project.",
    detailsTitle: "Project details",
    detailsTab: "Details",
    membersTab: "Members",
    pageTitle: "Project",
    kind: "project",
    breadcrumbs: "Breadcrumbs",
    sections: "Project sections",
    created: "Created",
    notSet: "Not set",
  },
  members: {
    listTitle: "Members",
    add: "Add member",
    empty: "No members yet. Ask an installation administrator to add members.",
    emptyAdmin: "No members yet. Use Add member to add the first one.",
    actions: "Actions",
    busy: "Another change is still being saved. Wait a moment and try again.",
    role: "Role",
    roleOf: (name: string) => `Role of ${name}`,
    user: "User",
    remove: "Remove",
    removeNamed: (name: string) => `Remove ${name}`,
    removeConfirmTitle: "Remove member",
    removeConfirm: (name: string) => `Remove ${name} from this scope?`,
    removeSelfConfirm: (name: string) =>
      `Remove yourself (${name}) from this scope? You may lose access to it.`,
    cancel: "Cancel",
    confirm: "Remove",
    pickerTitle: "Choose a user",
    pickerEmpty: "No users yet. Create a user on the Users page first.",
    addSubmit: "Add",
    chooseUserFirst: "Choose a user in the list first.",
    userNotActive: "This user is not active. Choose an active user.",
  },
  users: {
    title: "Users",
    new: "New user",
    empty: "No users yet. Create the first user.",
    listTitle: "All users",
    kind: "user",
    status: "Status",
    active: "Active",
    disabled: "Disabled",
  },
  nodes: {
    title: "Nodes",
    listTitle: "Registered nodes",
    empty: "No nodes yet. Create an enrollment token to register one.",
    kind: "Kind",
    organization: "Organization",
    status: "Status",
    kinds: { personal: "Personal", shared: "Shared" },
    statuses: {
      pending: "Waiting for activation",
      online: "Online",
      unreachable: "Unreachable",
      disabled: "Disabled",
    },
    actions: "Actions",
    nodeId: "Node ID",
    shortId: (id: string) => `ID ${id}`,
    nameWithId: (name: string, id: string) => `${name} (ID ${id})`,
    keyHash: "Public key SHA-256",
    action: {
      activate: {
        label: "Activate",
        named: (name: string) => `Activate ${name}`,
        title: "Activate node",
        done: (name: string) => `Activated node ${name}.`,
        conflict:
          "The node changed and was not activated. The list is being reloaded; check the node again.",
      },
      disable: {
        label: "Disable",
        named: (name: string) => `Disable ${name}`,
        title: "Disable node",
        done: (name: string) => `Disabled node ${name}.`,
        conflict: "The node changed and was not disabled. The list is being reloaded.",
      },
      enable: {
        label: "Enable",
        named: (name: string) => `Enable ${name}`,
        title: "Enable node",
        done: (name: string) => `Enabled node ${name}.`,
        conflict: "The node changed and was not enabled. The list is being reloaded.",
      },
    },
    compareHash:
      "Compare this hash with the one wb-daemon status prints on the machine. Activate only if they are the same.",
    changedWhileOpen:
      "The node changed while this dialog was open. Close it and check the node again.",
    noHash: "This node has no public key hash, so it cannot be activated.",
    cutAtOnce: "Its connection is cut at once.",
    enableShared: "It will wait for activation again.",
    enablePersonal: "It is allowed back online.",
    startDaemon: "Start its daemon again on the machine.",
    keyCopied:
      "Do not enable a node whose key may have been copied. Leave it disabled and register it again.",
    systemDisabled: "The system disabled this node because its key may have been copied.",
    reenrollRequired:
      "The system disabled this node because its key may have been copied. It must be registered again first.",
    token: {
      create: "Create enrollment token",
      submit: "Create token",
      organizationPlaceholder: "Choose an organization",
      chooseOrganization: "Choose an organization first.",
      noOrganizationMember:
        "You do not belong to any organization. Ask an administrator to add you to one.",
      noOrganizationAdmin: "You do not belong to any organization. Create an organization first.",
      created: "Enrollment token created.",
      noAnswer:
        "No answer from the server. A token may have been created; it stays valid until it expires. Check your connection before you create another.",
      tokenLabel: "Enrollment token",
      expires: (when: string) => `It works once and expires ${when}.`,
      closeWarning:
        "Closing this dialog loses the token. The token stays valid until it is used or expires.",
      runIntro: "On the machine to register, run:",
      command: "wb-daemon enroll",
      paste:
        "Paste the token when asked. Give it on standard input only, never as a command argument.",
      close: "Close",
    },
  },
  field: {
    slug: "Slug",
    name: "Name",
    description: "Description",
    repoUrl: "Repository URL",
    email: "Email",
    displayName: "Display name",
    password: "Password",
    role: "Role",
  },
  state: {
    loading: "Loading…",
    retry: "Retry",
    loadMore: "Load more",
    notFoundTitle: "Page not found",
    notFound: "Not found. This page does not exist, or you cannot see it.",
    notAllowed: "You are not allowed to see this.",
  },
  done: {
    created: (kind: string, name: string) => `Created ${kind} ${name}.`,
    memberSet: (name: string, role: string) => `${name} is now ${role}.`,
    memberRemoved: (name: string) => `Removed ${name}.`,
  },
  form: {
    submit: "Create",
    cancel: "Cancel",
    // A write without an answer (a timeout, a lost connection): the server may have done it.
    noAnswer:
      "No answer from the server. The action may have been applied; check the list before you try again.",
  },
  // One text per DEP-6 code, plus the two functions. `internal.error` shares the generic text.
  errors: {
    "input.invalid": "Some input was not accepted. Check what you typed and try again.",
    "auth.unauthenticated": "You are not signed in. Sign in and try again.",
    "auth.forbidden": "You are not allowed to do this.",
    "request.origin_mismatch":
      "The server does not accept requests from this address. Open the workbench at the address your administrator gave you.",
    not_found: "Not found. This item does not exist, or you cannot see it.",
    "conflict.duplicate": "This value is already in use. Choose a different one.",
    "conflict.last_admin": "An organization needs at least one admin. Add another admin first.",
    "conflict.concurrent_change":
      "This item changed while you were working. Reload the page and try again.",
    "conflict.user_disabled": "This account is disabled. Ask an administrator to enable it.",
    "request.too_large": "The request is too large. Shorten the text and try again.",
    "request.unsupported_media_type":
      "The server could not read the request. Reload the page and try again.",
    "request.misdirected":
      "This server does not serve this address. Open the workbench at the address your administrator gave you.",
    "rate.limited": "Too many attempts. Wait a moment and try again.",
    "internal.error": generic(null),
    "service.not_ready": "The server is not ready yet. Try again in a moment.",
    rateLimited: (seconds: number) =>
      `Too many attempts. Try again in ${plural(seconds, "second", "seconds")}.`,
    generic,
  },
  role: {
    admin: "Admin",
    maintainer: "Maintainer",
    operator: "Operator",
    viewer: "Viewer",
  },
} as const;
