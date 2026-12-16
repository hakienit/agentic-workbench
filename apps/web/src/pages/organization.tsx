// One organization: Workspaces tab (list and create) and Members tab (F-05).
// 5A-33, 5A-39, 5A-40, 5A-57. The name comes from a walk of the organization list (DEP-4).
import { Breadcrumb, Breadcrumbs, Link, PageHeader, TabLinks } from "@workbench/ui";
import { useParams } from "react-router";
import { api } from "../api/client";
import { keys, nameOf, useOrganization, useWorkspaces } from "../api/lookup";
import { CreateDialog, type CreateField } from "../components/create-dialog";
import { ListRegion } from "../components/list-region";
import { usePageTitle } from "../components/page-title";
import { messages } from "../messages";
import { MembersTab } from "./members";

const FIELDS: readonly CreateField[] = [
  { name: "slug", label: messages.field.slug },
  { name: "name", label: messages.field.name },
];

export function OrganizationPage({ tab }: { tab: "workspaces" | "members" }) {
  const { orgId = "" } = useParams();
  const name = nameOf(useOrganization(orgId), orgId, messages.org.pageTitle);
  const tabTitle = tab === "members" ? messages.org.membersTab : messages.org.workspacesTab;
  usePageTitle(`${name} - ${tabTitle}`);
  const base = `/organizations/${encodeURIComponent(orgId)}`;
  return (
    <>
      <Breadcrumbs aria-label={messages.org.breadcrumbs}>
        <Breadcrumb href="/">{messages.nav.organizations}</Breadcrumb>
        <Breadcrumb href={base}>{name}</Breadcrumb>
      </Breadcrumbs>
      <div className="flex min-w-0 flex-col gap-3">
        <PageHeader title={name} />
        <TabLinks
          aria-label={messages.org.sections}
          current={tab}
          items={[
            { id: "workspaces", href: base, label: messages.org.workspacesTab },
            { id: "members", href: `${base}/members`, label: messages.org.membersTab },
          ]}
        />
      </div>
      {tab === "members" ? (
        <MembersTab scope="organizations" scopeId={orgId} />
      ) : (
        <WorkspacesRegion orgId={orgId} />
      )}
    </>
  );
}

function WorkspacesRegion({ orgId }: { orgId: string }) {
  const query = useWorkspaces(orgId);
  return (
    <ListRegion
      title={messages.ws.listTitle}
      query={query}
      empty={messages.ws.empty}
      actions={
        <CreateDialog
          kind={messages.ws.kind}
          triggerLabel={messages.ws.new}
          title={messages.ws.new}
          fields={FIELDS}
          invalidateKey={keys.workspaces(orgId)}
          create={async (v) => {
            await api.POST("/api/v1/organizations/{orgId}/workspaces", {
              params: { path: { orgId } },
              body: { slug: v.slug ?? "", name: v.name ?? "" },
            });
          }}
        />
      }
      renderRows={(items) => (
        <ul
          aria-label={messages.ws.listTitle}
          className="divide-y divide-border rounded-md border border-border bg-surface"
        >
          {items.map((w) => (
            <li key={w.id} className="flex min-w-0 flex-col gap-0.5 px-3 py-2">
              <Link href={`/organizations/${orgId}/workspaces/${w.id}`}>{w.name}</Link>
              <span className="text-sm text-fg-muted wrap-anywhere">{w.slug}</span>
            </li>
          ))}
        </ul>
      )}
    />
  );
}
