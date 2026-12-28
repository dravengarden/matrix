import { Button, type ButtonProps } from "@mui/material";
import { useEffect, useRef, useState } from "react";
import { authNavigationReady } from "../authNavigation";
import { lastSignInAnswer } from "./signInAnswer";
import { newServiceOnly } from "./probeLater";
import { rememberSubscriptionSignIn } from "../subscriptionSignInLink";

/** Keep ordinary redirects visible while the browser waits for the server. */
export function ExternalSignInButton({
  busy = false,
  onRedirectBusy,
  onRedirectError,
  children,
  ...props
}: ButtonProps & {
  busy?: boolean;
  onRedirectBusy?: ((busy: boolean) => void) | undefined;
  onRedirectError?: ((error: string | null) => void) | undefined;
}): React.JSX.Element {
  const [redirecting, setRedirecting] = useState(false);
  const pending = useRef(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const callbacks = useRef({ onRedirectBusy, onRedirectError });
  callbacks.current = { onRedirectBusy, onRedirectError };
  useEffect(() => {
    if (newServiceOnly() && props.href === "/auth/sign-in" && callbacks.current.onRedirectError) {
      const answer = lastSignInAnswer();
      if (answer) callbacks.current.onRedirectError(answer);
    }
    const reset = (): void => {
      if (!pending.current) return;
      pending.current = false;
      clearTimeout(timer.current);
      setRedirecting(false);
      callbacks.current.onRedirectBusy?.(false);
    };
    // Safari can restore the same React tree, including its busy state, from
    // the back/forward cache after cancelled or completed authentication.
    globalThis.addEventListener("pageshow", reset);
    return () => {
      globalThis.removeEventListener("pageshow", reset);
      clearTimeout(timer.current);
    };
  }, [props.href]);
  const loading = busy || redirecting;
  return (
    <Button
      {...props}
      loading={loading}
      loadingPosition="start"
      aria-busy={loading}
      onClick={(event) => {
        if (pending.current || busy) {
          event.preventDefault();
          return;
        }
        props.onClick?.(event);
        if (
          !props.href || event.defaultPrevented || event.metaKey ||
          event.ctrlKey || event.shiftKey || event.altKey
        ) return;
        try { rememberSubscriptionSignIn(); } catch {
          event.preventDefault();
          callbacks.current.onRedirectError?.("Could not save the subscription sign-in reference. Allow browser storage and try again.");
          return;
        }
        pending.current = true;
        setRedirecting(true);
        callbacks.current.onRedirectError?.(null);
        callbacks.current.onRedirectBusy?.(true);
        // An older worker of the new Matrix could answer the sign-in with the page.
        if (newServiceOnly() && navigator.serviceWorker?.controller) {
          event.preventDefault();
          const href = props.href;
          void authNavigationReady(navigator.serviceWorker).then((ready) => {
            if (!pending.current) return;
            if (ready) return globalThis.location.assign(href);
            pending.current = false;
            clearTimeout(timer.current);
            setRedirecting(false);
            callbacks.current.onRedirectBusy?.(false);
            callbacks.current.onRedirectError?.(
              "The app needs an update. Reload and try signing in again.",
            );
          });
        }
        timer.current = setTimeout(() => {
          pending.current = false;
          setRedirecting(false);
          callbacks.current.onRedirectBusy?.(false);
          callbacks.current.onRedirectError?.(
            "Sign-in is taking longer than expected. If this page hasn't changed, check your connection and try again.",
          );
        }, 20_000);
      }}
    >
      <span role="status" aria-live="polite">
        {redirecting ? "Opening sign-in…" : children}
      </span>
    </Button>
  );
}
