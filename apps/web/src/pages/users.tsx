// Users screen (PM-16 (a); 5A-65 to 5A-67): the installation-wide user list and "New user".
// The list query and table are shared with the member picker of members.tsx (same cache key).
// The password is typed into a type=password field of CreateDialog, sent once, never shown, never
// stored: the dialog form unmounts on close and the answer (UserDto) carries no password.
import { useInfiniteQuery } from "@tanstack/react-query";
import { Cell, Column, PageHeader, Row, Table, TableBody, TableHeader } from "@workbench/ui";
import { api, PAGE_LIMIT, unwrap } from "../api/client";
import type { components } from "../api/schema";
import { CreateDialog, type CreateField } from "../components/create-dialog";
import { ListRegion } from "../components/list-region";
import { usePageTitle } from "../components/page-title";
import { messages } from "../messages";
import { useCurrentUser } from "../session";

export type UserRow = components["schemas"]["UserDto"];

/** Prefix of every users query; creating a user invalidates it (list and picker). */
export const USERS_KEY = ["users"] as const;

/** GET /users, 50 per page, the cursor of the previous page. A 403 reaches the region as a state. */
export function useUsersQuery() {
  return useInfiniteQuery({
    queryKey: USERS_KEY,
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/api/v1/users", { params: { query: { limit: PAGE_LIMIT, cursor: pageParam } } }),
      ),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.nextCursor,
  });
}

/** Single-choice selection of the member picker; `selected` is a user id. */
export interface UserPicker {
  selected: string | null;
  onSelect: (userId: string) => void;
}

/**
 * The user table. With `picker` the rows are selectable, one at a time. A disabled user can be
 * chosen: the server refuses one only as organization admin (404 on `userId`, shown by the form).
 */
export function UsersTable({
  items,
  label,
  picker,
}: {
  items: readonly UserRow[];
  label: string;
  picker?: UserPicker;
}) {
  return (
    <div className={picker ? "max-h-64 overflow-auto" : "overflow-x-auto"}>
      <Table
        aria-label={label}
        selectionMode={picker ? "single" : "none"}
        selectionBehavior="replace"
        disallowEmptySelection
        selectedKeys={picker?.selected ? [picker.selected] : []}
        onSelectionChange={(keys) => {
          if (!picker || keys === "all") return;
          const [first] = keys;
          if (first !== undefined) picker.onSelect(String(first));
        }}
      >
        <TableHeader>
          <Column isRowHeader>{messages.field.email}</Column>
          <Column>{messages.field.displayName}</Column>
          <Column>{messages.users.status}</Column>
        </TableHeader>
        <TableBody items={items}>
          {(u) => (
            <Row
              id={u.id}
              textValue={`${u.displayName} (${u.email})`}
              className="data-selected:bg-accent-subtle data-selected:font-semibold"
            >
              <Cell>{u.email}</Cell>
              <Cell>{u.displayName}</Cell>
              <Cell>{u.status === "active" ? messages.users.active : messages.users.disabled}</Cell>
            </Row>
          )}
        </TableBody>
      </Table>
    </div>
  );
}

// Names are the request properties of CreateUserRequest; the server's ErrorBody.field names one of them.
const CREATE_FIELDS: readonly CreateField[] = [
  { name: "email", label: messages.field.email, type: "email", autoComplete: "off" },
  { name: "displayName", label: messages.field.displayName, autoComplete: "off" },
  {
    name: "password",
    label: messages.field.password,
    type: "password",
    autoComplete: "new-password",
  },
];

function createUser(values: Record<string, string>) {
  return api.POST("/api/v1/users", {
    body: {
      email: values.email ?? "",
      displayName: values.displayName ?? "",
      password: values.password ?? "",
    },
  });
}

export function UsersPage() {
  usePageTitle(messages.users.title);
  const me = useCurrentUser();
  const query = useUsersQuery();
  return (
    <>
      <PageHeader title={messages.users.title} />
      <ListRegion
        title={messages.users.listTitle}
        query={query}
        empty={messages.users.empty}
        // Hidden by GET /me (usability); the server decides (403 on POST, and on GET: the not-allowed state).
        actions={
          me.isInstallationAdmin ? (
            <CreateDialog
              kind={messages.users.kind}
              triggerLabel={messages.users.new}
              title={messages.users.new}
              fields={CREATE_FIELDS}
              nameField="displayName"
              create={createUser}
              invalidateKey={USERS_KEY}
            />
          ) : undefined
        }
        renderRows={(items) => <UsersTable items={items} label={messages.users.title} />}
      />
    </>
  );
}
