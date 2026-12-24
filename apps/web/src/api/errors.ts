// Error to text (5A-04). Server messages are never shown: only the stable `code` is looked up.
import { messages } from "../messages";
import { ApiFailure } from "./client";

/** Exactly the codes of DEP-6. */
export const ERROR_CODES = [
  "input.invalid",
  "auth.unauthenticated",
  "auth.forbidden",
  "request.origin_mismatch",
  "not_found",
  "conflict.duplicate",
  "conflict.last_admin",
  "conflict.concurrent_change",
  "conflict.user_disabled",
  "request.too_large",
  "request.unsupported_media_type",
  "request.misdirected",
  "rate.limited",
  "internal.error",
  "service.not_ready",
] as const satisfies readonly (keyof typeof messages.errors)[];

export type ErrorCode = (typeof ERROR_CODES)[number];

const known: ReadonlySet<string> = new Set(ERROR_CODES);

function isErrorCode(code: string): code is ErrorCode {
  return known.has(code);
}

/**
 * - `rate.limited` with a Retry-After: `errors.rateLimited(seconds)`; without one: `errors["rate.limited"]`.
 * - `internal.error`, an unknown code (also "generic", "constructor") and a body that is not the
 *   error shape: `errors.generic(requestId)`.
 * - any other known code: its catalogue text.
 */
export function errorText(f: ApiFailure): string {
  const code = f.code;
  if (code === "rate.limited" && f.retryAfter !== null) {
    return messages.errors.rateLimited(f.retryAfter);
  }
  if (code === null || code === "internal.error" || !isErrorCode(code)) {
    return messages.errors.generic(f.requestId);
  }
  return messages.errors[code];
}

/**
 * Text of a failed write. Any 403 is "not allowed" (5A-37), except the Origin refusal, whose own
 * text says what to do. A 404 on `userId` of a role write is a user who is not active.
 * 409 `conflict.last_admin` and `conflict.concurrent_change` use their catalogue texts. Without an
 * answer (status 0) the outcome is unknown; the caller reloads its list.
 */
export function actionFailureText(f: ApiFailure, setsMember = false): string {
  if (f.status === 0) return messages.form.noAnswer;
  if (f.status === 403 && f.code !== "request.origin_mismatch")
    return messages.errors["auth.forbidden"];
  if (setsMember && f.status === 404 && f.field === "userId") return messages.members.userNotActive;
  return errorText(f);
}

/** Anything thrown by a request becomes an ApiFailure (a programming error reads as a generic one). */
export function toFailure(e: unknown): ApiFailure {
  return e instanceof ApiFailure ? e : new ApiFailure({ status: 0 });
}
