// Members tab of an organization, a workspace or a project (5A-45 to 5A-50, 5A-23, 5A-37, 5A-38).
// "Add member" is shown only to installation admins (PM-11 (a), hidden by GET /me); the server
// decides every call. The caller's own role at the scope is unknown to the client (DEP-2), so the
// row controls show to everyone and a 403 reads as one "not allowed" alert.
import {
  useInfiniteQuery,
  useQueryClient,
  type InfiniteData,
  type QueryKey,
} from "@tanstack/react-query";
import {
  Alert,
  Button,
  Cell,
  Column,
  ConfirmDialog,
  Dialog,
  DialogTrigger,
  Modal,
  Row,
  Select,
  Spinner,
  Table,
  TableBody,
  TableHeader,
} from "@workbench/ui";
import { useRef, useState, type FormEvent } from "react";
import { api, PAGE_LIMIT, unwrap, type ApiFailure } from "../api/client";
import { errorText, toFailure } from "../api/errors";
import type { components } from "../api/schema";
import { useAnnounce } from "../components/live-region";
import { ListRegion } from "../components/list-region";
import { useSingleFlight } from "../components/single-flight";
import { messages } from "../messages";
import { useCurrentUser } from "../session";
import { UsersTable, useUsersQuery } from "./users";

export type MemberScope = "organizations" | "workspaces" | "projects";

type Member = components["schemas"]["MembershipDto"];
type MemberPage = components["schemas"]["MembershipPage"];
type Role = components["schemas"]["PutMemberRequest"]["role"];
type MembersData = InfiniteData<MemberPage, string | undefined>;

const ROLES: readonly Role[] = ["admin", "maintainer", "operator", "viewer"];
const ROLE_ITEMS = ROLES.map((id) => ({ id, label: messages.role[id] }));

function toRole(key: string): Role | null {
  return ROLES.find((r) => r === key) ?? null;
}

// Pure helpers (unit tested). -------------------------------------------------------------------

/** "Name (email)": the text that names a member in confirmations and accessible names. */
export function memberLabel(m: Pick<Member, "displayName" | "email">): string {
  return `${m.displayName} (${m.email})`;
}

/** The confirm text of Remove; a different wording when the member is the signed-in user. */
export function removeConfirmText(
  m: Pick<Member, "userId" | "displayName" | "email">,
  meId: string,
) {
  const label = memberLabel(m);
  return m.userId === meId
    ? messages.members.removeSelfConfirm(label)
    : messages.members.removeConfirm(label);
}

/**
 * Text of a failed write. Any 403 is "not allowed" (5A-37), except the Origin refusal, whose own
 * text says what to do. A 404 on `userId` of a role write is a user who is not active.
 * 409 `conflict.last_admin` and `conflict.concurrent_change` use their catalogue texts.
 */
export function actionFailureText(f: ApiFailure, setsMember = false): string {
  if (f.status === 403 && f.code !== "request.origin_mismatch")
    return messages.errors["auth.forbidden"];
  if (setsMember && f.status === 404 && f.field === "userId") return messages.members.userNotActive;
  return errorText(f);
}

/** The cached pages with one member's row replaced by the server's answer; other rows untouched. */
export function replaceMember(data: MembersData | undefined, updated: Member) {
  return (
    data && {
      ...data,
      pages: data.pages.map((p) => ({
        ...p,
        items: p.items.map((m) => (m.userId === updated.userId ? updated : m)),
      })),
    }
  );
}

/** The cached pages without one member's row. */
export function withoutMember(data: MembersData | undefined, userId: string) {
  return (
    data && {
      ...data,
      pages: data.pages.map((p) => ({ ...p, items: p.items.filter((m) => m.userId !== userId) })),
    }
  );
}

// API calls: one literal path per scope, so every call stays typed by the generated schema. -------

function listMembers(
  scope: MemberScope,
  id: string,
  cursor: string | undefined,
): Promise<MemberPage> {
  const query = { limit: PAGE_LIMIT, cursor };
  switch (scope) {
    case "organizations":
      return unwrap(
        api.GET("/api/v1/organizations/{id}/members", { params: { path: { id }, query } }),
      );
    case "workspaces":
      return unwrap(
        api.GET("/api/v1/workspaces/{id}/members", { params: { path: { id }, query } }),
      );
    case "projects":
      return unwrap(api.GET("/api/v1/projects/{id}/members", { params: { path: { id }, query } }));
  }
}

function putMember(scope: MemberScope, id: string, userId: string, role: Role): Promise<Member> {
  const params = { path: { id, userId } };
  switch (scope) {
    case "organizations":
      return unwrap(
        api.PUT("/api/v1/organizations/{id}/members/{userId}", { params, body: { role } }),
      );
    case "workspaces":
      return unwrap(
        api.PUT("/api/v1/workspaces/{id}/members/{userId}", { params, body: { role } }),
      );
    case "projects":
      return unwrap(api.PUT("/api/v1/projects/{id}/members/{userId}", { params, body: { role } }));
  }
}

async function removeMember(scope: MemberScope, id: string, userId: string): Promise<void> {
  const params = { path: { id, userId } };
  switch (scope) {
    case "organizations":
      await api.DELETE("/api/v1/organizations/{id}/members/{userId}", { params });
      return;
    case "workspaces":
      await api.DELETE("/api/v1/workspaces/{id}/members/{userId}", { params });
      return;
    case "projects":
      await api.DELETE("/api/v1/projects/{id}/members/{userId}", { params });
      return;
  }
}

// Components -------------------------------------------------------------------------------------

export function MembersTab({ scope, scopeId }: { scope: MemberScope; scopeId: string }) {
  // A new scope starts with a new state (no failure text of the previous scope).
  return <MembersRegion key={`${scope}/${scopeId}`} scope={scope} scopeId={scopeId} />;
}

function MembersRegion({ scope, scopeId }: { scope: MemberScope; scopeId: string }) {
  const me = useCurrentUser();
  const queryClient = useQueryClient();
  const announce = useAnnounce();
  const key: QueryKey = ["members", scope, scopeId];
  const query = useInfiniteQuery({
    queryKey: key,
    queryFn: ({ pageParam }) => listMembers(scope, scopeId, pageParam),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.nextCursor,
  });
  // One failure slot for the whole tab, cleared when the next action starts (5A-37: one alert).
  const [failure, setFailure] = useState<string | null>(null);
  // No pending state here: nothing in the tab renders it, so the guard causes no extra render.
  const { run: runOne } = useSingleFlight(false);
  const afterRemoveFocus = useRef<HTMLDivElement>(null);

  /** Runs one write at a time and catches everything: ConfirmDialog needs onConfirm that never rejects. */
  function run(action: () => Promise<void>, setsMember: boolean) {
    return runOne(
      async () => {
        setFailure(null);
        try {
          await action();
        } catch (e) {
          const f = toFailure(e);
          setFailure(actionFailureText(f, setsMember));
          // A refusal changes nothing; any other failure may mean the list is out of date.
          if (f.status !== 403) void queryClient.invalidateQueries({ queryKey: key });
        }
      },
      // Not a silent drop: say so in the polite live region (focus and controls stay as they are).
      () => announce(messages.members.busy),
    );
  }

  const changeRole = (member: Member, role: Role) => {
    if (role === member.role) return Promise.resolve();
    return run(async () => {
      const updated = await putMember(scope, scopeId, member.userId, role);
      // The row shows what the server answered; no optimistic change (a 409 leaves the old role).
      queryClient.setQueryData<MembersData>(key, (d) => replaceMember(d, updated));
      announce(messages.done.memberSet(member.displayName, messages.role[updated.role]));
    }, true);
  };

  const remove = (member: Member) =>
    run(async () => {
      await removeMember(scope, scopeId, member.userId);
      queryClient.setQueryData<MembersData>(key, (d) => withoutMember(d, member.userId));
      announce(messages.done.memberRemoved(member.displayName));
      // The Remove button that opened the dialog is gone: keep the focus inside the region.
      window.setTimeout(() => afterRemoveFocus.current?.focus(), 0);
    }, false);

  return (
    <ListRegion
      title={messages.members.listTitle}
      query={query}
      empty={me.isInstallationAdmin ? messages.members.emptyAdmin : messages.members.empty}
      actions={
        me.isInstallationAdmin ? <AddMemberDialog scope={scope} scopeId={scopeId} /> : undefined
      }
      renderRows={(items) => (
        <>
          <div ref={afterRemoveFocus} tabIndex={-1} className="overflow-x-auto outline-0">
            <Table aria-label={messages.members.listTitle}>
              <TableHeader>
                <Column isRowHeader>{messages.field.email}</Column>
                <Column>{messages.field.displayName}</Column>
                <Column>{messages.members.role}</Column>
                <Column>{messages.members.actions}</Column>
              </TableHeader>
              <TableBody items={items}>
                {(m) => (
                  <Row id={m.userId} textValue={memberLabel(m)}>
                    <Cell>{m.email}</Cell>
                    <Cell>{m.displayName}</Cell>
                    <Cell>
                      <Select
                        label={messages.members.roleOf(memberLabel(m))}
                        className="min-w-36 [&>label]:sr-only"
                        items={ROLE_ITEMS}
                        selectedKey={m.role}
                        onSelectionChange={(k) => {
                          const role = toRole(k);
                          if (role) void changeRole(m, role);
                        }}
                      />
                    </Cell>
                    <Cell>
                      <DialogTrigger>
                        <Button
                          variant="secondary"
                          aria-label={messages.members.removeNamed(memberLabel(m))}
                        >
                          {messages.members.remove}
                        </Button>
                        <ConfirmDialog
                          title={messages.members.removeConfirmTitle}
                          confirmLabel={messages.members.confirm}
                          cancelLabel={messages.members.cancel}
                          onConfirm={() => remove(m)}
                        >
                          {removeConfirmText(m, me.id)}
                        </ConfirmDialog>
                      </DialogTrigger>
                    </Cell>
                  </Row>
                )}
              </TableBody>
            </Table>
          </div>
          {failure !== null && <Alert>{failure}</Alert>}
        </>
      )}
    />
  );
}

function AddMemberDialog({ scope, scopeId }: { scope: MemberScope; scopeId: string }) {
  return (
    <DialogTrigger>
      <Button>{messages.members.add}</Button>
      <Modal>
        <Dialog title={messages.members.add}>
          {({ close }) => <AddMemberForm scope={scope} scopeId={scopeId} onClose={close} />}
        </Dialog>
      </Modal>
    </DialogTrigger>
  );
}

function AddMemberForm({
  scope,
  scopeId,
  onClose,
}: {
  scope: MemberScope;
  scopeId: string;
  onClose: () => void;
}) {
  // The form exists only while the dialog is open: the user list is fetched then, never before.
  const users = useUsersQuery();
  const queryClient = useQueryClient();
  const announce = useAnnounce();
  const [selected, setSelected] = useState<string | null>(null);
  // Least privilege as the starting point.
  const [role, setRole] = useState<Role>("viewer");
  const [failure, setFailure] = useState<string | null>(null);
  const { run, pending } = useSingleFlight();

  // The guard, not the pending state, blocks the second activation: two in one tick send one request (5A-23).
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const user = users.data?.pages.flatMap((p) => p.items).find((u) => u.id === selected);
    if (!user) {
      setFailure(messages.members.chooseUserFirst);
      return;
    }
    return run(async () => {
      setFailure(null);
      try {
        const member = await putMember(scope, scopeId, user.id, role);
        announce(messages.done.memberSet(user.displayName, messages.role[member.role]));
        void queryClient.invalidateQueries({ queryKey: ["members", scope, scopeId] });
        onClose();
      } catch (e) {
        setFailure(actionFailureText(toFailure(e), true));
      }
    });
  }

  return (
    <form method="post" noValidate onSubmit={(e) => void submit(e)} className="flex flex-col gap-4">
      <ListRegion
        title={messages.members.pickerTitle}
        query={users}
        empty={messages.members.pickerEmpty}
        renderRows={(items) => (
          <UsersTable
            items={items}
            label={messages.members.user}
            picker={{
              selected,
              onSelect: (id) => {
                setSelected(id);
                setFailure(null);
              },
            }}
          />
        )}
      />
      <Select
        label={messages.field.role}
        items={ROLE_ITEMS}
        selectedKey={role}
        onSelectionChange={(k) => setRole(toRole(k) ?? "viewer")}
      />
      <div className="min-h-6">{failure !== null && <Alert>{failure}</Alert>}</div>
      <div className="flex flex-wrap justify-end gap-2">
        <Button variant="secondary" type="button" onPress={onClose}>
          {messages.form.cancel}
        </Button>
        {/* aria-disabled, not isDisabled: keeps focus (see CreateDialog); the single-flight guard blocks a second PUT. */}
        <Button type="submit" aria-disabled={pending || undefined}>
          {pending && <Spinner />}
          {messages.members.addSubmit}
        </Button>
      </div>
    </form>
  );
}
