import type { Ref } from "react";
import {
  FieldError,
  Input,
  Label,
  Text,
  TextField as RacTextField,
  type TextFieldProps as RacTextFieldProps,
} from "react-aria-components";
import { cx, focusRing, withBase } from "./styles";

export interface TextFieldProps extends Omit<RacTextFieldProps, "children"> {
  /** Visible label; required (WCAG 1.3.1, 3.3.2). */
  label: string;
  type?: "text" | "email" | "password" | "search" | "tel" | "url" | "number";
  autoComplete?: string;
  /** Help text, linked by aria-describedby. */
  description?: string;
  /** Shown (and linked by aria-describedby) when isInvalid is true. */
  errorMessage?: string;
  isInvalid?: boolean;
  placeholder?: string;
  /** Ref of the <input> (the component's own ref lands on the wrapper); use it to focus the first invalid field. */
  inputRef?: Ref<HTMLInputElement>;
}

const inputClass = cx(
  "block min-h-9 w-full rounded-md border border-border-strong bg-surface px-3 py-1.5",
  "text-sm text-fg placeholder:text-fg-subtle",
  "data-hovered:bg-surface-muted data-invalid:border-danger data-invalid:border-2",
  "data-disabled:cursor-not-allowed data-disabled:opacity-50",
  focusRing,
);

/** Labelled input with description and error message wired through React Aria. */
export function TextField({
  label,
  description,
  errorMessage,
  placeholder,
  inputRef,
  className,
  ...props
}: TextFieldProps) {
  return (
    <RacTextField {...props} className={withBase("flex min-w-0 flex-col gap-1", className)}>
      <Label className="text-sm font-medium text-fg">{label}</Label>
      <Input ref={inputRef} className={inputClass} placeholder={placeholder} />
      {description && (
        <Text slot="description" className="text-sm text-fg-muted">
          {description}
        </Text>
      )}
      <FieldError className="text-sm text-danger-fg wrap-anywhere">{errorMessage}</FieldError>
    </RacTextField>
  );
}
