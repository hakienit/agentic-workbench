// A modal create form opened by a button (5A-23, 5A-33, 5A-35 to 5A-37, 5A-56, 5A-58).
// The server is the validator: no length or pattern rule here. A failure that names a field
// (`ErrorBody.field`) shows the catalogue text on that field; any other failure is one alert.
import { useQueryClient, type QueryKey } from "@tanstack/react-query";
import { Alert, Button, Dialog, DialogTrigger, Modal, Spinner, TextField } from "@workbench/ui";
import { useEffect, useRef, useState, type FormEvent } from "react";
import type { ApiFailure } from "../api/client";
import { errorText, toFailure } from "../api/errors";
import { messages } from "../messages";
import { useAnnounce } from "./live-region";

export interface CreateField {
  /** The request property name; also the `name` of the input and the match for `ErrorBody.field`. */
  name: string;
  label: string;
  type?: "text" | "email" | "password";
  autoComplete?: string;
  /** An empty optional field is left out of the values, not sent as "". */
  optional?: boolean;
  description?: string;
}

export interface CreateDialogProps {
  /** For the success text: "Created <kind> <name>." */
  kind: string;
  /** Text of the opening button. */
  triggerLabel: string;
  /** Dialog heading. */
  title: string;
  fields: readonly CreateField[];
  /** The field whose value names the new item in the success text. Default "name". */
  nameField?: string;
  /** Sends the request. Throws ApiFailure (anything api/client.ts calls give). */
  create: (values: Record<string, string>) => Promise<unknown>;
  /** Queries with this key prefix are refetched after a success. */
  invalidateKey: QueryKey;
}

export function CreateDialog(props: CreateDialogProps) {
  return (
    <DialogTrigger>
      <Button>{props.triggerLabel}</Button>
      <Modal>
        <Dialog title={props.title}>
          {({ close }) => <CreateForm {...props} onClose={close} />}
        </Dialog>
      </Modal>
    </DialogTrigger>
  );
}

function CreateForm({
  fields,
  kind,
  nameField = "name",
  create,
  invalidateKey,
  onClose,
}: CreateDialogProps & { onClose: () => void }) {
  // The form exists only while the dialog is open, so every opening starts empty (a password is never kept).
  const [values, setValues] = useState<Record<string, string>>({});
  const [failure, setFailure] = useState<ApiFailure | null>(null);
  const [pending, setPending] = useState(false);
  const inFlight = useRef(false);
  const formRef = useRef<HTMLFormElement>(null);
  const queryClient = useQueryClient();
  const announce = useAnnounce();

  const failedField =
    failure?.field != null && fields.some((f) => f.name === failure.field) ? failure.field : null;

  // After a failed submit focus the first (here: the only) invalid field (WCAG 3.3.1).
  useEffect(() => {
    if (failedField === null) return;
    formRef.current?.querySelector<HTMLElement>(`[name="${CSS.escape(failedField)}"]`)?.focus();
  }, [failure, failedField]);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    // A ref, not the pending state: two activations in one tick must send one request (5A-23).
    if (inFlight.current) return;
    inFlight.current = true;
    setPending(true);
    setFailure(null);
    const body: Record<string, string> = {};
    for (const f of fields) {
      const v = values[f.name] ?? "";
      if (!(f.optional && v === "")) body[f.name] = v;
    }
    try {
      await create(body);
      announce(messages.done.created(kind, body[nameField] ?? ""));
      void queryClient.invalidateQueries({ queryKey: invalidateKey });
      onClose();
    } catch (e) {
      setFailure(toFailure(e));
    } finally {
      inFlight.current = false;
      setPending(false);
    }
  }

  return (
    <form
      ref={formRef}
      method="post"
      noValidate
      onSubmit={(e) => void submit(e)}
      className="flex flex-col gap-4"
    >
      {fields.map((f) => (
        <TextField
          key={f.name}
          name={f.name}
          label={f.label}
          type={f.type ?? "text"}
          autoComplete={f.autoComplete ?? "off"}
          description={f.description}
          value={values[f.name] ?? ""}
          onChange={(v) => setValues((prev) => ({ ...prev, [f.name]: v }))}
          validationBehavior="aria"
          isInvalid={failedField === f.name}
          errorMessage={failedField === f.name && failure ? errorText(failure) : undefined}
        />
      ))}
      <div className="min-h-6">
        {failure && failedField === null && <Alert>{errorText(failure)}</Alert>}
      </div>
      <div className="flex flex-wrap justify-end gap-2">
        <Button variant="secondary" type="button" onPress={onClose}>
          {messages.form.cancel}
        </Button>
        {/* Not isDisabled: a disabled button drops focus to <body>, where Escape no longer reaches the
            dialog. aria-disabled keeps focus; the ref in submit() blocks a second request. */}
        <Button type="submit" aria-disabled={pending || undefined}>
          {pending && <Spinner />}
          {messages.form.submit}
        </Button>
      </div>
    </form>
  );
}
