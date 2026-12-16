import { useState, type ReactNode } from "react";
import {
  Dialog as RacDialog,
  Heading,
  Modal as RacModal,
  ModalOverlay,
  type DialogProps as RacDialogProps,
  type ModalOverlayProps,
} from "react-aria-components";
import { Button, type ButtonVariant } from "./button";
import { cx } from "./styles";

export type ModalProps = Omit<ModalOverlayProps, "className" | "children"> & {
  children?: ReactNode;
};

/**
 * Overlay plus panel. Put it inside a DialogTrigger (focus returns to the trigger on close,
 * Escape and outside click dismiss), or control it with isOpen and onOpenChange.
 */
export function Modal({ children, ...props }: ModalProps) {
  return (
    <ModalOverlay
      isDismissable
      {...props}
      className="fixed inset-0 z-50 flex items-center justify-center bg-scrim p-4"
    >
      <RacModal className="max-h-full w-full max-w-lg overflow-auto rounded-lg border border-border bg-surface p-6 text-fg shadow-lg">
        {children}
      </RacModal>
    </ModalOverlay>
  );
}

export interface DialogProps extends Omit<
  RacDialogProps,
  "children" | "className" | "aria-label" | "aria-labelledby"
> {
  /** Required: becomes the dialog heading and its accessible name. */
  title: string;
  children?: ReactNode | ((values: { close: () => void }) => ReactNode);
  className?: string;
}

/** Dialog content with a title heading (h2). Use inside Modal. */
export function Dialog({ title, children, className, ...props }: DialogProps) {
  return (
    <RacDialog {...props} className={cx("flex flex-col gap-4 outline-0", className)}>
      {({ close }) => (
        <>
          <Heading
            slot="title"
            level={2}
            className="text-lg font-semibold text-heading wrap-anywhere"
          >
            {title}
          </Heading>
          {typeof children === "function" ? children({ close }) : children}
        </>
      )}
    </RacDialog>
  );
}

export interface ConfirmDialogProps extends Omit<ModalProps, "children"> {
  title: string;
  /** Body text: name the item being acted on. */
  children: ReactNode;
  confirmLabel: string;
  cancelLabel?: string;
  /**
   * Runs on confirm; the dialog closes when it settles. It must handle its own errors
   * (a rejected promise is not caught here and reaches the console).
   */
  onConfirm: () => void | Promise<void>;
  /** Confirm button style; "danger" by default (this component is for destructive actions). */
  variant?: Extract<ButtonVariant, "primary" | "danger">;
}

/** Confirmation dialog (role alertdialog). Cancel has initial focus; Confirm is disabled while onConfirm runs. */
export function ConfirmDialog({
  title,
  children,
  confirmLabel,
  cancelLabel = "Cancel",
  onConfirm,
  variant = "danger",
  ...modalProps
}: ConfirmDialogProps) {
  return (
    <Modal {...modalProps}>
      <Dialog title={title} role="alertdialog">
        {({ close }) => (
          <ConfirmBody
            close={close}
            confirmLabel={confirmLabel}
            cancelLabel={cancelLabel}
            onConfirm={onConfirm}
            variant={variant}
          >
            {children}
          </ConfirmBody>
        )}
      </Dialog>
    </Modal>
  );
}

function ConfirmBody({
  close,
  children,
  confirmLabel,
  cancelLabel,
  onConfirm,
  variant,
}: {
  close: () => void;
  children: ReactNode;
  confirmLabel: string;
  cancelLabel: string;
  onConfirm: () => void | Promise<void>;
  variant: "primary" | "danger";
}) {
  const [pending, setPending] = useState(false);
  const confirm = async () => {
    setPending(true);
    try {
      await onConfirm();
    } finally {
      close();
    }
  };
  return (
    <>
      <div className="text-sm text-fg-muted wrap-anywhere">{children}</div>
      <div className="flex flex-wrap justify-end gap-2">
        <Button variant="secondary" autoFocus onPress={close} isDisabled={pending}>
          {cancelLabel}
        </Button>
        <Button variant={variant} onPress={confirm} isPending={pending}>
          {confirmLabel}
        </Button>
      </div>
    </>
  );
}
