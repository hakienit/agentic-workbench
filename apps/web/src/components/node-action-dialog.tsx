// Activate, disable and enable a node (8E-24 to 8E-35, 8E-45 to 8E-54): one confirm dialog with three
// texts. The server decides every action; the page only leaves out what a row's state rules out.
// The dialog shows the node as it was when opened, and only that hash is ever sent.
import { ConfirmDialog } from "@workbench/ui";
import { useState, type ReactNode } from "react";
import type { ApiFailure } from "../api/client";
import { actionFailureText } from "../api/errors";
import type { components } from "../api/schema";
import { messages } from "../messages";
import { useSingleFlight } from "./single-flight";
import { visibleText } from "./visible-text";

type Node = components["schemas"]["NodeDto"];

export type NodeAction = "activate" | "disable" | "enable";

const t = messages.nodes;

/** The controls of a row. "Enable" also on a node the system disabled: the server then says why not. */
export function nodeActions(node: Node, isInstallationAdmin: boolean): NodeAction[] {
  if (node.status === "disabled") return ["enable"];
  const activatable = isInstallationAdmin && node.kind === "shared" && node.status === "pending";
  return activatable ? ["activate", "disable"] : ["disable"];
}

/** True when the node is no longer the one the activate dialog showed: its hash must not be sent. */
export function changedSince(shown: Node, current: Node | undefined): boolean {
  return (
    current === undefined ||
    current.status !== shown.status ||
    current.pubkeySha256 !== shown.pubkeySha256
  );
}

/** The names, as shown, that more than one node of the list has. */
export function repeatedNames(nodes: readonly Node[]): Set<string> {
  const seen = new Set<string>();
  const repeated = new Set<string>();
  for (const node of nodes) {
    const name = visibleText(node.name);
    (seen.has(name) ? repeated : seen).add(name);
  }
  return repeated;
}

/** Enough of an id to tell two rows apart; the dialogs show all of it. */
export function shortId(id: string): string {
  return `${id.slice(0, 8)}…${id.slice(-4)}`;
}

export function nodeFailureText(action: NodeAction, f: ApiFailure): string {
  if (f.code === "conflict.reenroll_required") return t.reenrollRequired;
  if (f.status === 409) return t.action[action].conflict;
  return actionFailureText(f);
}

function Fact({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div>
      <dt className="font-medium text-fg">{label}</dt>
      <dd className="wrap-anywhere">{children}</dd>
    </div>
  );
}

export interface NodeActionDialogProps {
  action: NodeAction;
  /** The node as it was when the dialog was opened. */
  shown: Node;
  /** The same node in the list now; undefined when it is gone. */
  current: Node | undefined;
  organization: string;
  /** Sends the request. Must not reject. */
  onConfirm: () => Promise<void>;
  onClose: () => void;
}

export function NodeActionDialog({
  action,
  shown,
  current,
  organization,
  onConfirm,
  onClose,
}: NodeActionDialogProps) {
  const { run } = useSingleFlight(false);
  const [sent, setSent] = useState(false);
  // Latched: a later refresh that shows the old values again does not give the confirm back. Not
  // after the request is out: its own effect on the list is not a change to warn about.
  const [stale, setStale] = useState(false);
  const differs = action === "activate" && !sent && changedSince(shown, current);
  if (differs && !stale) setStale(true);
  const changed = differs || stale;
  const hash = shown.pubkeySha256;

  return (
    <ConfirmDialog
      isOpen
      onOpenChange={(open) => !open && onClose()}
      title={t.action[action].title}
      confirmLabel={t.action[action].label}
      cancelLabel={messages.form.cancel}
      variant={action === "disable" ? "danger" : "primary"}
      isConfirmDisabled={action === "activate" && (changed || hash === null)}
      onConfirm={() =>
        run(async () => {
          setSent(true);
          await onConfirm();
        })
      }
    >
      <div className="flex flex-col gap-3">
        <dl className="flex flex-col gap-2">
          <Fact label={messages.field.name}>{visibleText(shown.name)}</Fact>
          <Fact label={t.kind}>{t.kinds[shown.kind]}</Fact>
          <Fact label={t.organization}>{organization}</Fact>
          {/* Two nodes can have one name. */}
          <Fact label={t.nodeId}>{shown.id}</Fact>
          {action === "activate" && hash !== null && (
            <Fact label={t.keyHash}>
              <code>{hash}</code>
            </Fact>
          )}
        </dl>
        {action === "activate" && <p>{hash === null ? t.noHash : t.compareHash}</p>}
        {/* Mounted before the change, so that the text is read out when it arrives. */}
        {action === "activate" && (
          <p role="alert" className="text-danger-fg empty:hidden">
            {changed ? t.changedWhileOpen : ""}
          </p>
        )}
        {action === "disable" && <p>{t.cutAtOnce}</p>}
        {action === "enable" && (
          <>
            {shown.disabledAutomatically && <p className="text-danger-fg">{t.systemDisabled}</p>}
            <p>
              {shown.kind === "shared" ? t.enableShared : t.enablePersonal} {t.startDaemon}
            </p>
            <p>{t.keyCopied}</p>
          </>
        )}
      </div>
    </ConfirmDialog>
  );
}
