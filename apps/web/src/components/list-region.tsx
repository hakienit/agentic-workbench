// One list region with its four states in one fixed place (5A-51 to 5A-53, 5A-68, 5A-41).
// The heading and the actions stay mounted in every state; the body reserves height so the page
// does not jump between loading, empty, error and data.
import type { InfiniteData, UseInfiniteQueryResult } from "@tanstack/react-query";
import { Button } from "@workbench/ui";
import { useId, useMemo, useState, type ReactNode } from "react";
import type { ApiFailure } from "../api/client";
import { toFailure } from "../api/errors";
import { messages } from "../messages";
import { ErrorState, FailureState, LoadingState } from "./states";

/** The shape of every list answer of the API (`*Page` schemas). */
export interface Page<T> {
  items: T[];
  nextCursor?: string;
}

export interface ListRegionProps<T> {
  /** Text of the region's h2, from the catalogue. */
  title: string;
  /** An infinite query whose pages use `limit=PAGE_LIMIT` and the `cursor` of the previous page. */
  query: UseInfiniteQueryResult<InfiniteData<Page<T>>, Error>;
  /** Text for an empty list: names the next action. */
  empty: string;
  renderRows: (items: readonly T[]) => ReactNode;
  /** Controls of the region (for example a CreateDialog); always shown. */
  actions?: ReactNode;
}

/**
 * The failure to show: the first one of a run of failures with the same status and code, null after a
 * success. A list that refreshes itself would else change the alert (a new request id) and have it
 * read out every time.
 */
export function firstFailure(held: ApiFailure | null, error: Error | null): ApiFailure | null {
  if (error === null) return null;
  const next = toFailure(error);
  return held?.status === next.status && held.code === next.code ? held : next;
}

export function ListRegion<T>({ title, query, empty, renderRows, actions }: ListRegionProps<T>) {
  const headingId = useId();
  const items = useMemo(() => query.data?.pages.flatMap((p) => p.items) ?? [], [query.data]);
  const { fetchNextPage, refetch, isFetchNextPageError } = query;
  const [held, setHeld] = useState<ApiFailure | null>(null);
  const failure = firstFailure(held, query.error);
  if (failure !== held) setHeld(failure);

  let body: ReactNode;
  if (query.data === undefined) {
    body = query.isError ? (
      <FailureState failure={toFailure(query.error)} onRetry={() => void refetch()} />
    ) : (
      <LoadingState />
    );
  } else if (items.length === 0 && !query.isError) {
    body = <p className="text-sm text-fg wrap-anywhere">{empty}</p>;
  } else {
    body = (
      <div className="flex flex-col gap-3">
        {renderRows(items)}
        {failure !== null && (
          <ErrorState
            failure={failure}
            onRetry={() => void (isFetchNextPageError ? fetchNextPage() : refetch())}
          />
        )}
        {query.hasNextPage && !query.isError && (
          <div>
            <Button
              variant="secondary"
              onPress={() => void fetchNextPage()}
              isDisabled={query.isFetchingNextPage}
            >
              {messages.state.loadMore}
            </Button>
          </div>
        )}
      </div>
    );
  }

  return (
    <section aria-labelledby={headingId} className="flex min-w-0 flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id={headingId} className="text-lg font-semibold text-heading wrap-anywhere">
          {title}
        </h2>
        {actions}
      </div>
      <div className="min-h-24 min-w-0">{body}</div>
    </section>
  );
}
