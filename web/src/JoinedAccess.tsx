import { useState, useSyncExternalStore } from "react";
import { Button, Typography } from "@mui/material";
import { authNavigationReady } from "./authNavigation";
import { newServiceOnly } from "./service/serviceFunctions";

function subscribe(change: () => void) {
  window.addEventListener("matrix-new-access", change);
  return () => window.removeEventListener("matrix-new-access", change);
}

function access() {
  return (window as Window & { matrixNewAccess?: string }).matrixNewAccess;
}

export function JoinedAccess() {
  const state = useSyncExternalStore(subscribe, access, () => undefined);
  const [phase, setPhase] = useState<"idle" | "waiting" | "failed">("idle");
  // Beside the old service only. Alone, the page has its connection mark and lock.
  if (newServiceOnly()) return null;
  if (state === "away") {
    return <Typography variant="caption" role="status">New service cannot be reached</Typography>;
  }
  if (state !== "signed-out") return null;
  const signIn = async () => {
    setPhase("waiting");
    if (await authNavigationReady(navigator.serviceWorker)) {
      if (access() === "signed-out") window.location.assign("/auth/sign-in");
      setPhase("idle");
    } else setPhase("failed");
  };
  return (
    <Button disabled={phase === "waiting"} onClick={() => void signIn()}>
      {phase === "waiting" ? "Preparing sign-in…" : phase === "failed" ? "Update pending. Retry sign-in" : "Sign in to new sessions"}
    </Button>
  );
}
