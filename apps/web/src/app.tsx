// Router, session guard and the route table (WB-005-tasks 2.5). F-04 and F-05 fill the pages and
// never edit this file.
import { RouterProvider as AriaRouterProvider } from "@workbench/ui";
import { useEffect, type ReactNode } from "react";
import { BrowserRouter, Route, Routes, useHref, useNavigate } from "react-router";
import { sessionGeneration } from "./api/client";
import { toFailure } from "./api/errors";
import { Layout } from "./components/layout";
import { ErrorState, LoadingState } from "./components/states";
import { LoginPage } from "./pages/login";
import { NodesPage } from "./pages/nodes";
import { NotFoundPage } from "./pages/not-found";
import { OrganizationPage } from "./pages/organization";
import { OrganizationsPage } from "./pages/organizations";
import { ProjectPage } from "./pages/project";
import { UsersPage } from "./pages/users";
import { WorkspacePage } from "./pages/workspace";
import { listenForSessionChanges, MeContext, registerNavigate, useMe } from "./session";

/** Gives the 401 path and sign-out the router's navigate, and the design-system links client routing. */
function RouterBridge({ children }: { children: ReactNode }) {
  const navigate = useNavigate();
  useEffect(() => {
    registerNavigate((to, options) => void navigate(to, options));
    return () => registerNavigate(null);
  }, [navigate]);
  useEffect(() => listenForSessionChanges(), []);
  return (
    <AriaRouterProvider navigate={(to, options) => void navigate(to, options)} useHref={useHref}>
      {children}
    </AriaRouterProvider>
  );
}

/**
 * Nothing under it renders before GET /me answered. A 401 is handled once, by the client's
 * middleware (cache cleared, login page with `next`); here it only keeps the loading state.
 */
export function RequireSession() {
  const me = useMe();
  if (me.data) {
    return (
      // Keyed by user and session: all state under the guard (dialogs, forms) ends with either. A new
      // answer of /me can follow a session change with no render in between that would unmount it.
      <MeContext.Provider key={`${me.data.id}:${sessionGeneration()}`} value={me.data}>
        <Layout />
      </MeContext.Provider>
    );
  }
  const failure = me.isError ? toFailure(me.error) : null;
  return (
    <main className="mx-auto w-full max-w-5xl p-6">
      {failure !== null && failure.status !== 401 ? (
        <ErrorState failure={failure} onRetry={() => void me.refetch()} />
      ) : (
        <LoadingState />
      )}
    </main>
  );
}

export function App() {
  return (
    <BrowserRouter>
      <RouterBridge>
        <Routes>
          <Route path="/login" element={<LoginPage />} />
          <Route element={<RequireSession />}>
            <Route index element={<OrganizationsPage />} />
            <Route path="organizations/:orgId" element={<OrganizationPage tab="workspaces" />} />
            <Route
              path="organizations/:orgId/members"
              element={<OrganizationPage tab="members" />}
            />
            <Route
              path="organizations/:orgId/workspaces/:wsId"
              element={<WorkspacePage tab="projects" />}
            />
            <Route
              path="organizations/:orgId/workspaces/:wsId/members"
              element={<WorkspacePage tab="members" />}
            />
            <Route path="projects/:projectId" element={<ProjectPage tab="details" />} />
            <Route path="projects/:projectId/members" element={<ProjectPage tab="members" />} />
            <Route path="nodes" element={<NodesPage />} />
            <Route path="users" element={<UsersPage />} />
            <Route path="*" element={<NotFoundPage />} />
          </Route>
        </Routes>
      </RouterBridge>
    </BrowserRouter>
  );
}
