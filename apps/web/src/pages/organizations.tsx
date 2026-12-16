// Organization list and create (WB-005-tasks 2.5; 5A-33, 5A-38, 5A-41, 5A-52).
import { PageHeader, Link } from "@workbench/ui";
import { api } from "../api/client";
import { keys, useOrganizations } from "../api/lookup";
import { CreateDialog, type CreateField } from "../components/create-dialog";
import { ListRegion } from "../components/list-region";
import { usePageTitle } from "../components/page-title";
import { messages } from "../messages";
import { useCurrentUser } from "../session";

const FIELDS: readonly CreateField[] = [
  { name: "slug", label: messages.field.slug },
  { name: "name", label: messages.field.name },
];

export function OrganizationsPage() {
  const me = useCurrentUser();
  usePageTitle(messages.org.listTitle);
  const query = useOrganizations();
  return (
    <>
      <PageHeader title={messages.org.listTitle} />
      <ListRegion
        title={messages.org.listTitle}
        query={query}
        empty={me.isInstallationAdmin ? messages.org.emptyAdmin : messages.org.emptyMember}
        // PM-10 (a): hidden only by what GET /me says; the server still answers 403.
        actions={
          me.isInstallationAdmin ? (
            <CreateDialog
              kind={messages.org.kind}
              triggerLabel={messages.org.new}
              title={messages.org.new}
              fields={FIELDS}
              invalidateKey={keys.organizations}
              create={async (v) => {
                await api.POST("/api/v1/organizations", {
                  body: { slug: v.slug ?? "", name: v.name ?? "" },
                });
              }}
            />
          ) : undefined
        }
        renderRows={(items) => (
          <ul
            aria-label={messages.org.listTitle}
            className="divide-y divide-border rounded-md border border-border bg-surface"
          >
            {items.map((o) => (
              <li key={o.id} className="flex min-w-0 flex-col gap-0.5 px-3 py-2">
                <Link href={`/organizations/${o.id}`}>{o.name}</Link>
                <span className="text-sm text-fg-muted wrap-anywhere">{o.slug}</span>
              </li>
            ))}
          </ul>
        )}
      />
    </>
  );
}
