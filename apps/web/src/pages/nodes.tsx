// The execution nodes the caller can see (8E-01 to 8E-13) and the actions on them (8E-24 to 8E-54).
// The server decides what is visible and which state a node is in; this page shows it.
import { useInfiniteQuery, useQueryClient, type InfiniteData } from "@tanstack/react-query";
import {
  Alert,
  Button,
  Cell,
  Column,
  PageHeader,
  Row,
  Table,
  TableBody,
  TableHeader,
} from "@workbench/ui";
import { useEffect, useMemo, useRef, useState } from "react";
import { api, PAGE_LIMIT, unwrap, WRITE_TIMEOUT_MS } from "../api/client";
import { toFailure } from "../api/errors";
import { nameOf } from "../api/lookup";
import type { components } from "../api/schema";
import { EnrollDialog, useAllOrganizations } from "../components/enroll-dialog";
import { ListRegion, type Page } from "../components/list-region";
import { useAnnounce } from "../components/live-region";
import {
  NodeActionDialog,
  nodeActions,
  nodeFailureText,
  repeatedNames,
  shortId,
  type NodeAction,
} from "../components/node-action-dialog";
import { usePageTitle } from "../components/page-title";
import { useIdleRefresh } from "../components/use-idle-refresh";
import { visibleText } from "../components/visible-text";
import { messages } from "../messages";
import { useCurrentUser } from "../session";

export type NodeRow = components["schemas"]["NodeDto"];

export const NODES_KEY = ["nodes"] as const;

type NodesData = InfiniteData<Page<NodeRow>, string | undefined>;

/** The cached pages with one node's row replaced by the server's answer. */
function replaceNode(data: NodesData | undefined, updated: NodeRow) {
  return (
    data && {
      ...data,
      pages: data.pages.map((p) => ({
        ...p,
        items: p.items.map((n) => (n.id === updated.id ? updated : n)),
      })),
    }
  );
}

function send(action: NodeAction, node: NodeRow): Promise<NodeRow> {
  const params = { path: { nodeId: node.id } };
  const signal = AbortSignal.timeout(WRITE_TIMEOUT_MS);
  switch (action) {
    case "activate":
      // The hash the dialog showed; without one the dialog has no confirm.
      return unwrap(
        api.POST("/api/v1/nodes/{nodeId}/activate", {
          params,
          signal,
          body: { pubkeySha256: node.pubkeySha256 ?? "" },
        }),
      );
    case "disable":
      return unwrap(api.POST("/api/v1/nodes/{nodeId}/disable", { params, signal }));
    case "enable":
      return unwrap(api.POST("/api/v1/nodes/{nodeId}/enable", { params, signal }));
  }
}

/** An action the user opened: the node is kept as it was then. */
interface Asked {
  action: NodeAction;
  node: NodeRow;
}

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
  const repeated = useMemo(
    () => repeatedNames(query.data?.pages.flatMap((p) => p.items) ?? []),
    [query.data],
  );

  // The owner of a personal node may not belong to its organization: the id then, not an error.
  const organizationName = (id: string) =>
    nameOf(names.get(id) ?? (namesSettled ? null : undefined), id, messages.nodes.organization);

  const { isInstallationAdmin } = useCurrentUser();
  const queryClient = useQueryClient();
  const announce = useAnnounce();
  const [asked, setAsked] = useState<Asked | null>(null);
  // One failure text for the list, cleared when the next action is opened. It sits outside the
  // list region: after a 404 the list may be empty.
  const [actionFailure, setActionFailure] = useState<string | null>(null);
  const [settled, setSettled] = useState<{ row: string | null; done: string | null } | null>(null);
  const listRef = useRef<HTMLDivElement>(null);

  // After the dialog is gone: the control that opened it may be gone too, so focus goes to the
  // node's row (to the list when the row is gone), and the page's live region is no longer behind a
  // modal.
  useEffect(() => {
    if (settled === null) return;
    const list = listRef.current;
    const row =
      settled.row === null
        ? null
        : list?.querySelector<HTMLElement>(`[data-key="${CSS.escape(settled.row)}"]`);
    (row ?? list)?.focus();
    if (settled.done !== null) announce(settled.done);
  }, [settled, announce]);

  function open(action: NodeAction, node: NodeRow) {
    setActionFailure(null);
    setAsked({ action, node });
  }

  const find = (id: string) => query.data?.pages.flatMap((p) => p.items).find((n) => n.id === id);

  /** Cancel or Escape: React Aria gives the focus back to the opener, unless a refresh took it away. */
  function cancel(mine: Asked) {
    setAsked(null);
    const now = find(mine.node.id);
    if (now === undefined || !nodeActions(now, isInstallationAdmin).includes(mine.action))
      setSettled({ row: now?.id ?? null, done: null });
  }

  async function confirm(mine: Asked) {
    let row: string | null = mine.node.id;
    let done: string | null = null;
    try {
      const updated = await send(mine.action, mine.node);
      // The row shows what the server answered, then the list is read again.
      queryClient.setQueryData<NodesData>(NODES_KEY, (d) => replaceNode(d, updated));
      void queryClient.invalidateQueries({ queryKey: NODES_KEY });
      done = messages.nodes.action[mine.action].done(visibleText(updated.name));
    } catch (e) {
      const f = toFailure(e);
      setActionFailure(nodeFailureText(mine.action, f));
      if (f.status === 404) row = null;
      // A refusal changes nothing, and after a 401 nothing may be asked for; any other failure may
      // mean the list is out of date.
      if (f.status !== 401 && f.status !== 403)
        void queryClient.invalidateQueries({ queryKey: NODES_KEY });
    }
    setAsked(null);
    setSettled({ row, done });
  }

  return (
    <>
      <PageHeader title={messages.nodes.title} />
      {/* The target of focus after an action (8E-39). */}
      <div
        ref={listRef}
        tabIndex={-1}
        className="flex min-w-0 flex-col gap-3 outline-0 focus-visible:outline-2 focus-visible:outline-focus"
      >
        {actionFailure !== null && <Alert>{actionFailure}</Alert>}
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
                  <Column>{messages.nodes.actions}</Column>
                </TableHeader>
                {/* Rows are cached by item: the names that arrive later must redraw them. */}
                <TableBody
                  items={nodes}
                  dependencies={[names, namesSettled, isInstallationAdmin, repeated]}
                >
                  {(node) => (
                    <Row id={node.id} textValue={visibleText(node.name)}>
                      <Cell>
                        {visibleText(node.name)}
                        {repeated.has(visibleText(node.name)) && (
                          <span className="block text-fg-muted">
                            {messages.nodes.shortId(shortId(node.id))}
                          </span>
                        )}
                      </Cell>
                      <Cell>{messages.nodes.kinds[node.kind]}</Cell>
                      <Cell>{organizationName(node.organizationId)}</Cell>
                      <Cell>{messages.nodes.statuses[node.status]}</Cell>
                      <Cell>
                        <div className="flex flex-wrap gap-2">
                          {nodeActions(node, isInstallationAdmin).map((action) => (
                            <Button
                              key={action}
                              variant="secondary"
                              aria-label={messages.nodes.action[action].named(
                                repeated.has(visibleText(node.name))
                                  ? messages.nodes.nameWithId(
                                      visibleText(node.name),
                                      shortId(node.id),
                                    )
                                  : visibleText(node.name),
                              )}
                              onPress={() => open(action, node)}
                            >
                              {messages.nodes.action[action].label}
                            </Button>
                          ))}
                        </div>
                      </Cell>
                    </Row>
                  )}
                </TableBody>
              </Table>
            </div>
          )}
        />
      </div>
      {asked && (
        <NodeActionDialog
          action={asked.action}
          shown={asked.node}
          current={find(asked.node.id)}
          organization={organizationName(asked.node.organizationId)}
          onConfirm={() => confirm(asked)}
          onClose={() => cancel(asked)}
        />
      )}
    </>
  );
}
