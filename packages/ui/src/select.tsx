import { ChevronDown } from "lucide-react";
import {
  Button as SelectButton,
  FieldError,
  Label,
  ListBox,
  ListBoxItem,
  Popover,
  Select as RacSelect,
  SelectValue,
  Text,
  type SelectProps as RacSelectProps,
} from "react-aria-components";
import { cx, focusRing, withBase } from "./styles";

export interface SelectItemData {
  id: string;
  label: string;
}

export interface SelectProps extends Omit<
  RacSelectProps<SelectItemData>,
  | "children"
  | "items"
  | "selectedKey"
  | "defaultSelectedKey"
  | "onSelectionChange"
  | "value"
  | "defaultValue"
  | "onChange"
> {
  label: string;
  items: SelectItemData[];
  /** Controlled selection; null means nothing selected (shows the placeholder). */
  selectedKey: string | null;
  onSelectionChange: (key: string) => void;
  description?: string;
  errorMessage?: string;
}

const triggerClass = cx(
  "flex min-h-9 w-full items-center justify-between gap-2 rounded-md border border-border-strong bg-surface px-3 py-1.5",
  "text-left text-sm text-fg data-hovered:bg-surface-muted",
  "data-disabled:cursor-not-allowed data-disabled:opacity-50 data-invalid:border-danger",
  focusRing,
);

/** Single-choice select (React Aria Select: keyboard, typeahead, native form value). */
export function Select({
  label,
  items,
  selectedKey,
  onSelectionChange,
  description,
  errorMessage,
  className,
  ...props
}: SelectProps) {
  return (
    <RacSelect
      {...props}
      value={selectedKey}
      onChange={(key) => {
        if (key !== null) onSelectionChange(String(key));
      }}
      className={withBase("flex min-w-0 flex-col gap-1", className)}
    >
      <Label className="text-sm font-medium text-fg">{label}</Label>
      <SelectButton className={triggerClass}>
        <SelectValue className="min-w-0 truncate data-placeholder:text-fg-subtle" />
        <ChevronDown aria-hidden="true" className="size-4 shrink-0 text-fg-muted" />
      </SelectButton>
      {description && (
        <Text slot="description" className="text-sm text-fg-muted">
          {description}
        </Text>
      )}
      <FieldError className="text-sm text-danger-fg wrap-anywhere">{errorMessage}</FieldError>
      <Popover className="w-(--trigger-width) rounded-md border border-border bg-surface shadow-lg">
        <ListBox items={items} className="max-h-72 overflow-auto p-1 outline-0">
          {(item) => (
            <ListBoxItem
              id={item.id}
              textValue={item.label}
              className={cx(
                "cursor-default rounded px-3 py-1.5 text-sm text-fg wrap-anywhere",
                "data-focused:bg-accent-subtle data-selected:font-semibold",
                "data-focus-visible:outline-2 data-focus-visible:-outline-offset-2 data-focus-visible:outline-focus",
                "outline-0",
              )}
            >
              {item.label}
            </ListBoxItem>
          )}
        </ListBox>
      </Popover>
    </RacSelect>
  );
}
