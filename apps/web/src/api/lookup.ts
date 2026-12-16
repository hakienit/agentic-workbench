// Reads of the tree (organizations, workspaces, projects) and the name walks of DEP-4.
// The API has no single-object route for an organization or a workspace, so a breadcrumb name is
// found by walking the list pages of the parent until the id appears. A walk that fails or finds
// nothing is not an error state: the caller shows the id (only the list or project request of the
// page decides "not found" and "not allowed").
import {
  useInfiniteQuery,
  useQuery,
  useQueryClient,
  type InfiniteData,
  type QueryKey,
} from "@tanstack/react-query";
import type { Page } from "../components/list-region";
import { api, PAGE_LIMIT, unwrap } from "./client";
import type { components } from "./schema";

type Schemas = components["schemas"];
export type Organization = Schemas["OrganizationDto"];
export type Workspace = Schemas["WorkspaceDto"];
export type Project = Schemas["ProjectDto"];

/** Every query key holds the parent id (WB-005-tasks 2.4). Creates invalidate the list key. */
export const keys = {
  organizations: ["organizations"] as const,
  workspaces: (orgId: string) => ["workspaces", orgId] as const,
  projects: (wsId: string) => ["projects", wsId] as const,
  project: (projectId: string) => ["project", projectId] as const,
  // Own keys, never a list key: an infinite and a plain query on one key would corrupt each other.
  lookupOrganization: (orgId: string) => ["lookup", "organization", orgId] as const,
  lookupWorkspace: (orgId: string, wsId: string) => ["lookup", "workspace", orgId, wsId] as const,
};

/** Ceiling of a walk: 200 pages of PAGE_LIMIT items. A longer list shows the id, not a hang. */
export const MAX_WALK_PAGES = 200;

type FetchPage<T> = (cursor: string | undefined, signal?: AbortSignal) => Promise<Page<T>>;

/**
 * Pure: pages through `fetchPage` (previous `nextCursor` each time) until an item has `id`.
 * An aborted `signal` (query removed on sign-out or sign-in) stops the walk: it throws and sends no
 * further request.
 */
export async function findById<T extends { id: string }>(
  fetchPage: FetchPage<T>,
  id: string,
  signal?: AbortSignal,
): Promise<T | null> {
  let cursor: string | undefined;
  for (let n = 0; n < MAX_WALK_PAGES; n += 1) {
    signal?.throwIfAborted();
    const page = await fetchPage(cursor, signal);
    signal?.throwIfAborted();
    const hit = page.items.find((item) => item.id === id);
    if (hit) return hit;
    if (page.nextCursor === undefined) return null;
    cursor = page.nextCursor;
  }
  return null;
}

/**
 * Pure: the text to show for a looked-up item. `found` is undefined while the walk runs
 * (the generic noun, never a raw id), null when it found nothing or failed (the id).
 */
export function nameOf(
  found: { name: string } | null | undefined,
  id: string,
  pending: string,
): string {
  if (found === undefined) return pending;
  return found === null ? id : found.name;
}

const fetchOrganizations: FetchPage<Organization> = (cursor, signal) =>
  unwrap(
    api.GET("/api/v1/organizations", { params: { query: { limit: PAGE_LIMIT, cursor } }, signal }),
  );

const fetchWorkspaces =
  (orgId: string): FetchPage<Workspace> =>
  (cursor, signal) =>
    unwrap(
      api.GET("/api/v1/organizations/{orgId}/workspaces", {
        params: { path: { orgId }, query: { limit: PAGE_LIMIT, cursor } },
        signal,
      }),
    );

const fetchProjects =
  (wsId: string): FetchPage<Project> =>
  (cursor, signal) =>
    unwrap(
      api.GET("/api/v1/workspaces/{wsId}/projects", {
        params: { path: { wsId }, query: { limit: PAGE_LIMIT, cursor } },
        signal,
      }),
    );

function useList<T>(queryKey: QueryKey, fetchPage: FetchPage<T>) {
  return useInfiniteQuery({
    queryKey,
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam, signal }) => fetchPage(pageParam, signal),
    getNextPageParam: (last) => last.nextCursor,
  });
}

export const useOrganizations = () => useList(keys.organizations, fetchOrganizations);
export const useWorkspaces = (orgId: string) =>
  useList(keys.workspaces(orgId), fetchWorkspaces(orgId));
export const useProjects = (wsId: string) => useList(keys.projects(wsId), fetchProjects(wsId));

export function useProject(projectId: string) {
  return useQuery({
    queryKey: keys.project(projectId),
    queryFn: () =>
      unwrap(api.GET("/api/v1/projects/{projectId}", { params: { path: { projectId } } })),
  });
}

/**
 * The item with `id`: from the list already in the cache when the user came from it, else a walk.
 * Returns undefined while pending, null when not found or the walk failed.
 */
function useLookup<T extends { id: string }>(
  queryKey: QueryKey,
  listKey: QueryKey,
  fetchPage: FetchPage<T>,
  id: string,
  enabled: boolean,
): T | null | undefined {
  const queryClient = useQueryClient();
  const query = useQuery({
    queryKey,
    enabled,
    queryFn: async ({ signal }) => {
      const cached = queryClient
        .getQueryData<InfiniteData<Page<T>>>(listKey)
        ?.pages.flatMap((p) => p.items)
        .find((item) => item.id === id);
      return cached ?? (await findById(fetchPage, id, signal));
    },
  });
  return query.isPending ? undefined : (query.data ?? null);
}

export const useOrganization = (orgId: string, enabled = true) =>
  useLookup(
    keys.lookupOrganization(orgId),
    keys.organizations,
    fetchOrganizations,
    orgId,
    enabled && orgId !== "",
  );

export const useWorkspace = (orgId: string, wsId: string, enabled = true) =>
  useLookup(
    keys.lookupWorkspace(orgId, wsId),
    keys.workspaces(orgId),
    fetchWorkspaces(orgId),
    wsId,
    enabled && orgId !== "" && wsId !== "",
  );
