// The login page (5A-20 to 5A-26, 5A-31). The password lives in this component's state until
// submit and is cleared at once; it is never put in a URL, storage, the query cache or a log.
import { Alert, Button, PageHeader, Spinner, Status, TextField } from "@workbench/ui";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { useLocation, useSearchParams } from "react-router";
import type { ApiFailure } from "../api/client";
import { errorText, toFailure } from "../api/errors";
import { usePageTitle } from "../components/page-title";
import { useSingleFlight } from "../components/single-flight";
import { messages } from "../messages";
import {
  clearSignOutFailedWhenLoginLeft,
  requestLogout,
  signIn,
  signOutRetryDone,
  useSignOutFailed,
  type LoginState,
} from "../session";

export function LoginPage() {
  usePageTitle(messages.login.title);
  useEffect(() => clearSignOutFailedWhenLoginLeft, []);
  const { key } = useLocation();
  // Each navigation here gets a fresh form. A sign-out in another tab can bring the router back before it
  // has left, and the form that signed in keeps its guard: disabled until a reload.
  // A hash change can give a new key too and clear the fields: add no #link to this page.
  return <LoginForm key={key} />;
}

export function LoginForm() {
  const location = useLocation();
  const [params] = useSearchParams();
  const next = params.get("next");
  const ended = (location.state as LoginState | null)?.ended === true;
  // The sign-out request did not reach the server: the session may still be active there (M-2).
  const signOutFailed = useSignOutFailed();

  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [failure, setFailure] = useState<ApiFailure | null>(null);
  const { run: runSubmit, pending } = useSingleFlight();
  const passwordRef = useRef<HTMLInputElement>(null);
  const emailRef = useRef<HTMLInputElement>(null);
  const { run: runRetry, pending: retrying } = useSingleFlight();
  // Counts failed retries: a new key re-inserts the alert text so it is announced again (M-5).
  const [retryFailures, setRetryFailures] = useState(0);

  const signOutAgain = () =>
    runRetry(async () => {
      if ((await requestLogout()) === "clean") {
        signOutRetryDone();
        emailRef.current?.focus();
      } else {
        setRetryFailures((n) => n + 1);
      }
    });

  // The guard, not the pending state, blocks the second activation: two in one tick send one request (5A-23).
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    return runSubmit(async (hold) => {
      setFailure(null);
      const secret = password;
      setPassword("");
      try {
        await signIn(email, secret, next);
        hold(); // the router leaves this page: no second login from it
      } catch (e) {
        setFailure(toFailure(e));
        passwordRef.current?.focus();
      }
    });
  }

  return (
    <main className="mx-auto flex min-h-dvh w-full max-w-sm flex-col justify-center gap-6 p-6">
      <PageHeader title={messages.login.title} />
      {ended && <Status>{messages.login.sessionEnded}</Status>}
      {/* One alert at a time: a failed sign-in attempt below takes this place until the next submit. */}
      {signOutFailed && failure === null && (
        <Alert>
          <p key={retryFailures}>{messages.login.signOutFailed}</p>
          {/* aria-disabled, not isDisabled: a disabled button drops the keyboard focus. */}
          <Button
            variant="secondary"
            className="mt-2"
            aria-disabled={retrying || undefined}
            onPress={() => void signOutAgain()}
          >
            {retrying && <Spinner />}
            {messages.login.signOutAgain}
          </Button>
        </Alert>
      )}
      <form
        method="post"
        noValidate
        onSubmit={(e) => void submit(e)}
        className="flex flex-col gap-4"
      >
        <TextField
          name="email"
          label={messages.login.email}
          type="email"
          autoComplete="username"
          value={email}
          onChange={setEmail}
          validationBehavior="aria"
          inputRef={emailRef}
        />
        <TextField
          name="password"
          label={messages.login.password}
          type="password"
          autoComplete="current-password"
          value={password}
          onChange={setPassword}
          validationBehavior="aria"
          inputRef={passwordRef}
        />
        <div className="min-h-6">
          {failure && (
            <Alert>{failure.status === 401 ? messages.login.failed : errorText(failure)}</Alert>
          )}
        </div>
        {/* isDisabled, not isPending: RAC's pending announcer leaves unlabelled role="img" nodes (axe role-img-alt). */}
        <Button type="submit" isDisabled={pending}>
          {pending && <Spinner />}
          {messages.login.submit}
        </Button>
      </form>
    </main>
  );
}
