// One workspace: Projects tab (list and create) and Members tab (F-05).
// 5A-33, 5A-35, 5A-42, 5A-43. Names come from walks of the parent lists (DEP-4); the organization
// walk, the workspace walk and the project list are three independent requests (no waterfall).
import { Breadcrumb, Breadcrumbs, Link, PageHeader, TabLinks } from "@workbench/ui";
import { useParams } from "react-router";
import { api } from "../api/client";
import { keys, nameOf, useOrganization, useProjects, useWorkspace } from "../api/lookup";
import { CreateDialog, type CreateField } from "../components/create-dialog";
import { ListRegion } from "../components/list-region";
import { usePageTitle } from "../components/page-title";
import { messages } from "../messages";
import { MembersTab } from "./members";

const FIELDS: readonly CreateField[] = [
  { name: "slug", label: messages.field.slug },
  { name: "name", label: messages.field.name },
  { name: "description", label: messages.field.description, optional: true },
  { name: "repoUrl", label: messages.field.repoUrl, optional: true },
];

export function WorkspacePage({ tab }: { tab: "projects" | "members" }) {
  const { orgId = "", wsId = "" } = useParams();
  const orgName = nameOf(useOrganization(orgId), orgId, messages.org.pageTitle);
  const name = nameOf(useWorkspace(orgId, wsId), wsId, messages.ws.pageTitle);
  const tabTitle = tab === "members" ? messages.ws.membersTab : messages.ws.projectsTab;
  usePageTitle(`${name} - ${tabTitle}`);
  const orgBase = `/organizations/${encodeURIComponent(orgId)}`;
  const base = `${orgBase}/workspaces/${encodeURIComponent(wsId)}`;
  return (
    <>
      <Breadcrumbs aria-label={messages.ws.breadcrumbs}>
        <Breadcrumb href="/">{messages.nav.organizations}</Breadcrumb>
        <Breadcrumb href={orgBase}>{orgName}</Breadcrumb>
        <Breadcrumb href={base}>{name}</Breadcrumb>
      </Breadcrumbs>
      <div className="flex min-w-0 flex-col gap-3">
        <PageHeader title={name} />
        <TabLinks
          aria-label={messages.ws.sections}
          current={tab}
          items={[
            { id: "projects", href: base, label: messages.ws.projectsTab },
            { id: "members", href: `${base}/members`, label: messages.ws.membersTab },
          ]}
        />
      </div>
      {tab === "members" ? (
        <MembersTab scope="workspaces" scopeId={wsId} />
      ) : (
        <ProjectsRegion wsId={wsId} />
      )}
    </>
  );
}

function ProjectsRegion({ wsId }: { wsId: string }) {
  const query = useProjects(wsId);
  return (
    <ListRegion
      title={messages.project.listTitle}
      query={query}
      empty={messages.project.empty}
      actions={
        <CreateDialog
          kind={messages.project.kind}
          triggerLabel={messages.project.new}
          title={messages.project.new}
          fields={FIELDS}
          invalidateKey={keys.projects(wsId)}
          create={async (v) => {
            // An empty optional field is already left out of `v` by CreateDialog.
            await api.POST("/api/v1/workspaces/{wsId}/projects", {
              params: { path: { wsId } },
              body: {
                slug: v.slug ?? "",
                name: v.name ?? "",
                description: v.description,
                repoUrl: v.repoUrl,
              },
            });
          }}
        />
      }
      renderRows={(items) => (
        <ul
          aria-label={messages.project.listTitle}
          className="divide-y divide-border rounded-md border border-border bg-surface"
        >
          {items.map((p) => (
            <li key={p.id} className="flex min-w-0 flex-col gap-0.5 px-3 py-2">
              <Link href={`/projects/${p.id}`}>{p.name}</Link>
              <span className="text-sm text-fg-muted wrap-anywhere">{p.slug}</span>
            </li>
          ))}
        </ul>
      )}
    />
  );
}
