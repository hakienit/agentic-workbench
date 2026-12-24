// The execution nodes the caller can see (8E-01 to 8E-13). The server decides what is visible and
// which state a node is in; this page shows it.
import { useInfiniteQuery } from "@tanstack/react-query";
import { Cell, Column, PageHeader, Row, Table, TableBody, TableHeader } from "@workbench/ui";
import { useMemo } from "react";
import { api, PAGE_LIMIT, unwrap } from "../api/client";
import { nameOf } from "../api/lookup";
import type { components } from "../api/schema";
import { EnrollDialog, useAllOrganizations } from "../components/enroll-dialog";
import { ListRegion } from "../components/list-region";
import { usePageTitle } from "../components/page-title";
import { useIdleRefresh } from "../components/use-idle-refresh";
import { visibleText } from "../components/visible-text";
import { messages } from "../messages";

export type NodeRow = components["schemas"]["NodeDto"];

export const NODES_KEY = ["nodes"] as const;

function useNodesQuery() {
  const interval = useIdleRefresh();
  return useInfiniteQuery({
    queryKey: NODES_KEY,
    queryFn: ({ pageParam, signal }) =>
      unwrap(
        api.GET("/api/v1/nodes", {
          params: { query: { limit: PAGE_LIMIT, cursor: pageParam } },
          signal,
        }),
      ),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.nextCursor,
    // Refetches every loaded page. Not before a first answer: each try would replace the error
    // alert and its Retry with the loading text.
    refetchInterval: (query) => (query.state.data === undefined ? false : interval),
  });
}

export function NodesPage() {
  usePageTitle(messages.nodes.title);
  const query = useNodesQuery();
  const organizations = useAllOrganizations();
  const { items, complete, failure } = organizations;
  const names = useMemo(() => new Map(items.map((o) => [o.id, o])), [items]);
  const namesSettled = complete || failure !== null;

  // The owner of a personal node may not belong to its organization: the id then, not an error.
  const organizationName = (id: string) =>
    nameOf(names.get(id) ?? (namesSettled ? null : undefined), id, messages.nodes.organization);

  return (
    <>
      <PageHeader title={messages.nodes.title} />
      <ListRegion
        title={messages.nodes.listTitle}
        query={query}
        empty={messages.nodes.empty}
        // Always mounted here, so a refresh cannot close an open dialog (8E-13).
        actions={<EnrollDialog organizations={organizations} />}
        renderRows={(nodes) => (
          <div className="overflow-x-auto">
            <Table aria-label={messages.nodes.title}>
              <TableHeader>
                <Column isRowHeader>{messages.field.name}</Column>
                <Column>{messages.nodes.kind}</Column>
                <Column>{messages.nodes.organization}</Column>
                <Column>{messages.nodes.status}</Column>
              </TableHeader>
              {/* Rows are cached by item: the names that arrive later must redraw them. */}
              <TableBody items={nodes} dependencies={[names, namesSettled]}>
                {(node) => (
                  <Row id={node.id} textValue={visibleText(node.name)}>
                    <Cell>{visibleText(node.name)}</Cell>
                    <Cell>{messages.nodes.kinds[node.kind]}</Cell>
                    <Cell>{organizationName(node.organizationId)}</Cell>
                    <Cell>{messages.nodes.statuses[node.status]}</Cell>
                  </Row>
                )}
              </TableBody>
            </Table>
          </div>
        )}
      />
    </>
  );
}
