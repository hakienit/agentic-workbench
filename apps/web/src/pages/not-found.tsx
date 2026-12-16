import { Link, PageHeader } from "@workbench/ui";
import { usePageTitle } from "../components/page-title";
import { NotFoundState } from "../components/states";
import { messages } from "../messages";

export function NotFoundPage() {
  usePageTitle(messages.state.notFoundTitle);
  return (
    <>
      <PageHeader title={messages.state.notFoundTitle} />
      <NotFoundState />
      <p>
        <Link href="/">{messages.nav.organizations}</Link>
      </p>
    </>
  );
}
