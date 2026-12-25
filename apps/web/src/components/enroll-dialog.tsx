// "Create enrollment token" (8E-14 to 8E-23). The token is a credential: it lives in the state of
// the dialog body only, so closing, leaving the page or the end of the session drops it. It is never
// put in the query or mutation cache (hence no useMutation), the URL, storage, a log or an error.
import {
  Alert,
  Button,
  Dialog,
  DialogTrigger,
  Modal,
  Select,
  Spinner,
  Status,
  TextField,
} from "@workbench/ui";
import { useEffect, useMemo, useState, type FormEvent } from "react";
import { api, unwrap, type ApiFailure } from "../api/client";
import { actionFailureText, toFailure } from "../api/errors";
import { useOrganizations } from "../api/lookup";
import type { components } from "../api/schema";
import { messages } from "../messages";
import { useCurrentUser } from "../session";
import { useAnnounce } from "./live-region";
import { useSingleFlight } from "./single-flight";
import { ErrorState, LoadingState } from "./states";

type Enrollment = components["schemas"]["NodeEnrollmentDto"];
type Kind = Enrollment["kind"];

const t = messages.nodes.token;
const dateTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

/**
 * Every organization of the caller: the node table needs their names, the dialog offers them.
 * Call it once per page.
 */
export function useAllOrganizations() {
  const query = useOrganizations();
  const { hasNextPage, isFetching, isError, fetchNextPage, refetch } = query;
  // ponytail: loads every page (one request per 50); a searchable picker when that is too many.
  useEffect(() => {
    if (hasNextPage && !isFetching && !isError) void fetchNextPage();
  }, [hasNextPage, isFetching, isError, fetchNextPage]);
  const items = useMemo(() => query.data?.pages.flatMap((p) => p.items) ?? [], [query.data]);
  const complete = query.data !== undefined && !hasNextPage;
  // A later refetch may find another page: what is loaded stays usable meanwhile.
  const [loadedOnce, setLoadedOnce] = useState(false);
  if (complete && !loadedOnce) setLoadedOnce(true);
  return {
    items,
    complete,
    loadedOnce,
    failure: isError ? toFailure(query.error) : null,
    retry: () => void (hasNextPage ? fetchNextPage() : refetch()),
  };
}

export type AllOrganizations = ReturnType<typeof useAllOrganizations>;

export function EnrollDialog({ organizations }: { organizations: AllOrganizations }) {
  return (
    <DialogTrigger>
      {/* The user may have joined an organization since the page loaded. A press, so an idle page
          still sends nothing. */}
      <Button onPress={organizations.retry}>{t.create}</Button>
      {/* No close on an outside click: the token is shown once. Escape and the buttons close. */}
      <Modal isDismissable={false}>
        <Dialog title={t.create}>
          {({ close }) => <EnrollBody organizations={organizations} onClose={close} />}
        </Dialog>
      </Modal>
    </DialogTrigger>
  );
}

interface BodyProps {
  organizations: AllOrganizations;
  onClose: () => void;
}

function EnrollBody({ organizations, onClose }: BodyProps) {
  const [issued, setIssued] = useState<Enrollment | null>(null);
  return (
    <>
      {/* The page's live region is inert behind a modal, so the dialog announces for itself. */}
      <Status className="sr-only">{issued ? t.created : ""}</Status>
      {issued ? (
        <IssuedToken issued={issued} organizations={organizations} onClose={onClose} />
      ) : (
        <EnrollForm organizations={organizations} onClose={onClose} onIssued={setIssued} />
      )}
    </>
  );
}

/** There is no list of tokens to check: the text of a lost answer says what may exist. */
export function createFailureText(f: ApiFailure): string {
  return f.status === 0 ? t.noAnswer : actionFailureText(f);
}

export function EnrollForm({
  organizations,
  onClose,
  onIssued,
}: BodyProps & { onIssued: (issued: Enrollment) => void }) {
  const me = useCurrentUser();
  const { items, complete, loadedOnce, failure: listFailure, retry } = organizations;
  const [chosen, setChosen] = useState<string | null>(null);
  const [kind, setKind] = useState<Kind>("personal");
  const [failure, setFailure] = useState<string | null>(null);
  const { run, pending } = useSingleFlight();
  const organizationId = chosen ?? (items.length === 1 ? (items[0]?.id ?? null) : null);
  // Shown by GET /me (usability); the server decides (node.enroll_shared).
  const kinds: Kind[] = me.isInstallationAdmin ? ["personal", "shared"] : ["personal"];

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (organizationId === null) {
      setFailure(t.chooseOrganization);
      return;
    }
    return run(async (hold) => {
      setFailure(null);
      try {
        const issued = await unwrap(
          api.POST("/api/v1/node-enrollments", { body: { kind, organizationId } }),
        );
        hold(); // the token takes the place of the form: a second request would make a second token
        onIssued(issued);
      } catch (e) {
        setFailure(createFailureText(toFailure(e)));
      }
    });
  }

  // Retry goes away with its alert. The dialog takes the focus first: on <body>, Escape has no effect.
  function retryList() {
    document.activeElement?.closest<HTMLElement>('[role="dialog"]')?.focus();
    retry();
  }

  const cancel = (
    <Button variant="secondary" type="button" onPress={onClose}>
      {messages.form.cancel}
    </Button>
  );

  if (!loadedOnce || items.length === 0) {
    return (
      <div className="flex flex-col gap-4">
        {listFailure ? (
          <ErrorState failure={listFailure} onRetry={retryList} />
        ) : !complete ? (
          <LoadingState />
        ) : (
          <p className="text-sm text-fg wrap-anywhere">
            {me.isInstallationAdmin ? t.noOrganizationAdmin : t.noOrganizationMember}
          </p>
        )}
        <div className="flex justify-end">{cancel}</div>
      </div>
    );
  }

  return (
    <form method="post" noValidate onSubmit={(e) => void submit(e)} className="flex flex-col gap-4">
      {/* A later reload failed: what was loaded stays usable, and the list may be incomplete. */}
      {listFailure && <ErrorState failure={listFailure} onRetry={retryList} />}
      <Select
        label={messages.nodes.organization}
        placeholder={t.organizationPlaceholder}
        items={items.map((o) => ({ id: o.id, label: o.name }))}
        selectedKey={organizationId}
        isDisabled={pending}
        onSelectionChange={(key) => {
          setChosen(key);
          setFailure(null);
        }}
      />
      <Select
        label={messages.nodes.kind}
        items={kinds.map((id) => ({ id, label: messages.nodes.kinds[id] }))}
        selectedKey={kind}
        isDisabled={pending}
        onSelectionChange={(key) => setKind(kinds.find((k) => k === key) ?? "personal")}
      />
      <div className="min-h-6">{failure !== null && <Alert>{failure}</Alert>}</div>
      <div className="flex flex-wrap justify-end gap-2">
        {cancel}
        {/* aria-disabled, not isDisabled: keeps focus (see CreateDialog); the guard blocks a second POST. */}
        <Button type="submit" aria-disabled={pending || undefined}>
          {pending && <Spinner />}
          {t.submit}
        </Button>
      </div>
    </form>
  );
}

function IssuedToken({ issued, organizations, onClose }: BodyProps & { issued: Enrollment }) {
  const announce = useAnnounce();
  // Here, not after the request: a dialog closed meanwhile shows no token and announces none.
  useEffect(() => announce(t.created), [announce]);
  const organization = organizations.items.find((o) => o.id === issued.organizationId);
  return (
    <div className="flex flex-col gap-4">
      <p className="text-sm text-fg wrap-anywhere">
        {messages.nodes.kinds[issued.kind]} · {organization?.name ?? issued.organizationId}
      </p>
      {/* Focus: the submit button is gone, and focus on <body> would leave Escape without effect. */}
      <TextField
        label={t.tokenLabel}
        value={issued.token}
        isReadOnly
        autoFocus
        autoComplete="off"
        spellCheck="false"
        onFocus={(e) => (e.target as HTMLInputElement).select()}
        description={t.expires(dateTime.format(new Date(issued.expiresAt)))}
      />
      <p className="text-sm text-fg">{t.closeWarning}</p>
      <div className="flex flex-col gap-2 text-sm text-fg">
        <p>{t.runIntro}</p>
        <code className="rounded-md bg-surface-muted px-3 py-2 wrap-anywhere">{t.command}</code>
        <p>{t.paste}</p>
      </div>
      <div className="flex justify-end">
        <Button onPress={onClose}>{t.close}</Button>
      </div>
    </div>
  );
}
