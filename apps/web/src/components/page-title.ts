import { useEffect } from "react";
import { messages } from "../messages";

/** Sets document.title to "<page name> - Workbench" (5A-57). Call once per page with its name. */
export function usePageTitle(pageName: string): void {
  useEffect(() => {
    document.title = `${pageName} - ${messages.app.name}`;
  }, [pageName]);
}
