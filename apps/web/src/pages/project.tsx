// One project: Details tab (GET /projects/{id}) and Members tab (F-05). 5A-42, 5A-43, 5A-57.
// Everything from the server is rendered as text. The organization and workspace walks wait for
// the ids of the project (the only chain), then run side by side.
import { Breadcrumb, Breadcrumbs, PageHeader, TabLinks } from "@workbench/ui";
import { useId } from "react";
import { useParams } from "react-router";
import { nameOf, useOrganization, useProject, useWorkspace, type Project } from "../api/lookup";
import { toFailure } from "../api/errors";
import { usePageTitle } from "../components/page-title";
import { FailureState, LoadingState } from "../components/states";
import { messages } from "../messages";
import { MembersTab } from "./members";

const dateTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function ProjectPage({ tab }: { tab: "details" | "members" }) {
  const { projectId = "" } = useParams();
  const project = useProject(projectId);
  const data = project.data;
  const orgId = data?.organizationId ?? "";
  const wsId = data?.workspaceId ?? "";
  const orgName = nameOf(useOrganization(orgId), orgId, messages.org.pageTitle);
  const wsName = nameOf(useWorkspace(orgId, wsId), wsId, messages.ws.pageTitle);
  const name = data?.name ?? messages.project.pageTitle;
  const tabTitle = tab === "members" ? messages.project.membersTab : messages.project.detailsTitle;
  usePageTitle(`${name} - ${tabTitle}`);
  const base = `/projects/${encodeURIComponent(projectId)}`;

  let body;
  if (data) {
    body =
      tab === "members" ? (
        <MembersTab scope="projects" scopeId={projectId} />
      ) : (
        <Details project={data} />
      );
  } else if (project.isError) {
    body = (
      <FailureState failure={toFailure(project.error)} onRetry={() => void project.refetch()} />
    );
  } else {
    body = <LoadingState />;
  }

  return (
    <>
      <Breadcrumbs aria-label={messages.project.breadcrumbs}>
        <Breadcrumb href="/">{messages.nav.organizations}</Breadcrumb>
        {data && <Breadcrumb href={`/organizations/${orgId}`}>{orgName}</Breadcrumb>}
        {data && (
          <Breadcrumb href={`/organizations/${orgId}/workspaces/${wsId}`}>{wsName}</Breadcrumb>
        )}
        <Breadcrumb href={base}>{name}</Breadcrumb>
      </Breadcrumbs>
      <div className="flex min-w-0 flex-col gap-3">
        <PageHeader title={name} />
        {data && (
          <TabLinks
            aria-label={messages.project.sections}
            current={tab}
            items={[
              { id: "details", href: base, label: messages.project.detailsTab },
              { id: "members", href: `${base}/members`, label: messages.project.membersTab },
            ]}
          />
        )}
      </div>
      <div className="min-h-24 min-w-0">{body}</div>
    </>
  );
}

function Details({ project }: { project: Project }) {
  const headingId = useId();
  const rows: [string, string][] = [
    [messages.field.slug, project.slug],
    [messages.field.description, project.description ?? messages.project.notSet],
    [messages.field.repoUrl, project.repoUrl ?? messages.project.notSet],
    [messages.project.created, dateTime.format(new Date(project.createdAt))],
  ];
  return (
    <section aria-labelledby={headingId} className="flex min-w-0 flex-col gap-3">
      <h2 id={headingId} className="text-lg font-semibold text-heading wrap-anywhere">
        {messages.project.detailsTitle}
      </h2>
      <dl className="grid grid-cols-1 gap-x-6 gap-y-3 sm:grid-cols-[max-content_minmax(0,1fr)]">
        {rows.map(([term, value]) => (
          <div key={term} className="contents">
            <dt className="text-sm font-medium text-fg-muted">{term}</dt>
            <dd className="min-w-0 whitespace-pre-wrap text-sm text-fg wrap-anywhere">{value}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
}
