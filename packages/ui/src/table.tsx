import {
  Cell as RacCell,
  Column as RacColumn,
  Row as RacRow,
  Table as RacTable,
  TableBody as RacTableBody,
  TableHeader as RacTableHeader,
  type CellProps,
  type ColumnProps,
  type RowProps,
  type TableBodyProps,
  type TableHeaderProps,
  type TableProps,
} from "react-aria-components";
import { cx, withBase } from "./styles";

const cellFocus =
  "outline-0 data-focus-visible:outline-2 data-focus-visible:-outline-offset-2 data-focus-visible:outline-focus";

/** Data table (React Aria Table: grid semantics, arrow-key navigation). Give it an aria-label. */
export function Table(props: TableProps) {
  return (
    <RacTable
      {...props}
      className={withBase("w-full border-collapse text-sm text-fg", props.className)}
    />
  );
}

export function TableHeader<T extends object>(props: TableHeaderProps<T>) {
  return (
    <RacTableHeader
      {...props}
      className={withBase("border-b border-border-strong", props.className)}
    />
  );
}

/** Use isRowHeader on the column whose cells name the row. Add "text-right tabular-nums" for numbers. */
export function Column(props: ColumnProps) {
  return (
    <RacColumn
      {...props}
      className={withBase(
        cx("px-3 py-2 text-left font-semibold text-fg-muted", cellFocus),
        props.className,
      )}
    />
  );
}

export function TableBody<T extends object>(props: TableBodyProps<T>) {
  return <RacTableBody {...props} className={withBase("", props.className)} />;
}

export function Row<T extends object>(props: RowProps<T>) {
  return (
    <RacRow
      {...props}
      className={withBase(
        cx(
          "border-b border-border data-hovered:bg-surface-muted data-disabled:opacity-50",
          cellFocus,
        ),
        props.className,
      )}
    />
  );
}

export function Cell(props: CellProps) {
  return (
    <RacCell
      {...props}
      className={withBase(
        cx("min-w-0 px-3 py-2 align-top wrap-anywhere", cellFocus),
        props.className,
      )}
    />
  );
}
