// The shared pieces of the four states of a region (loading, empty, error, data).
import { Alert, Button, Spinner, Status } from "@workbench/ui";
import { errorText } from "../api/errors";
import type { ApiFailure } from "../api/client";
import { messages } from "../messages";

export function LoadingState() {
  return (
    <Status>
      <span className="flex items-center gap-2">
        <Spinner />
        {messages.state.loading}
      </span>
    </Status>
  );
}

/** A 404: the same text whether the item does not exist or the caller may not see it (5A-39). */
export function NotFoundState() {
  return <p className="text-sm text-fg wrap-anywhere">{messages.state.notFound}</p>;
}

/** A 403 on a read (5A-67). */
export function NotAllowedState() {
  return <p className="text-sm text-fg wrap-anywhere">{messages.state.notAllowed}</p>;
}

export function ErrorState({ failure, onRetry }: { failure: ApiFailure; onRetry: () => void }) {
  return (
    <div className="flex flex-col items-start gap-3">
      <Alert>{errorText(failure)}</Alert>
      <Button variant="secondary" onPress={onRetry}>
        {messages.state.retry}
      </Button>
    </div>
  );
}

/** What to show for a failed read: 404 and 403 are states, anything else is an error with Retry. */
export function FailureState({ failure, onRetry }: { failure: ApiFailure; onRetry: () => void }) {
  if (failure.status === 404) return <NotFoundState />;
  if (failure.status === 403) return <NotAllowedState />;
  return <ErrorState failure={failure} onRetry={onRetry} />;
}
