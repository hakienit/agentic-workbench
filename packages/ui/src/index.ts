// Design system of WB-005 2.6. Styles: import "@workbench/ui/styles.css" once in the app.
export { Alert, Status } from "./alert";
export type { AlertProps, AlertVariant, StatusProps, StatusVariant } from "./alert";
export { Breadcrumb, Breadcrumbs } from "./breadcrumbs";
export type { BreadcrumbProps, BreadcrumbsProps } from "./breadcrumbs";
export { Button } from "./button";
export type { ButtonProps, ButtonVariant } from "./button";
export { ConfirmDialog, Dialog, Modal } from "./dialog";
export type { ConfirmDialogProps, DialogProps, ModalProps } from "./dialog";
export { Link } from "./link";
export { PageHeader } from "./page-header";
export type { PageHeaderProps } from "./page-header";
export { Select } from "./select";
export type { SelectItemData, SelectProps } from "./select";
export { Spinner } from "./spinner";
export type { SpinnerProps } from "./spinner";
export { Cell, Column, Row, Table, TableBody, TableHeader } from "./table";
export { TabLinks } from "./tab-links";
export type { TabLinkItem, TabLinksProps } from "./tab-links";
export { TextField } from "./text-field";
export type { TextFieldProps } from "./text-field";

// Additive re-exports (not in 2.6): F-03 needs them and apps/web does not depend on
// react-aria-components. DialogTrigger opens a Modal and restores focus; Form groups a form;
// RouterProvider makes Link, Breadcrumb and TabLinks navigate through react-router.
export { DialogTrigger, Form, RouterProvider } from "react-aria-components";
