import { Alert, Button, CircularProgress, Stack, Typography } from "@mui/material";
import { lazy, Suspense, useEffect, useState } from "react";
import { type Place, rememberPlace, takePlace } from "./freshSignInReturn";
import { ExternalSignInButton } from "./src/auth/ExternalSignInButton";
import { lastSignInAnswer } from "./src/auth/probeLater";
import { ConfirmSheet, Sheet } from "./src/Sheet";

const ChangePlace = lazy(() => import("./ChangePlace"));

const TITLES: Record<Exclude<Place["place"], "agents">, string> = {
  defaults: "Agent defaults",
  extensions: "Extensions",
  skills: "Matrix Integration",
  tools: "Session settings",
  translation: "Translation settings",
};

function takeBack(): { where: Place; answer: string | null } | undefined {
  try {
    const where = takePlace(sessionStorage, Date.now());
    return where && { where, answer: lastSignInAnswer() };
  } catch {
    return undefined; // Without storage the page opens as usual.
  }
}

/** Leads to a new sign-in when a change needs one, and back to its place. */
export function FreshSignIn() {
  const [asked, ask] = useState<Place>();
  const [failure, setFailure] = useState<string | null>(null);
  const [back, setBack] = useState<ReturnType<typeof takeBack>>();
  useEffect(() => {
    const host = window as Window & { matrixFreshSignIn?: (where: Place) => void };
    host.matrixFreshSignIn = (where) => {
      setFailure(null);
      ask(where);
    };
    const found = takeBack();
    if (found) setBack(found);
    return () => { delete host.matrixFreshSignIn; };
  }, []);
  const close = () => setBack(undefined);
  const content = back && (
    <Suspense fallback={<CircularProgress sx={{ m: 3 }} />}>
      <ChangePlace where={back.where} onClose={close} />
    </Suspense>
  );
  return (
    <>
      {back?.where.place === "agents" ? content : back && (
        <Sheet open onClose={close} title={TITLES[back.where.place]} desktopDialogWidth={720}>
          <Stack spacing={2} sx={{ p: 2, maxHeight: "75dvh", overflow: "auto" }}>
            {back.answer && <Alert severity="warning">{back.answer}</Alert>}
            {content}
          </Stack>
        </Sheet>
      )}
      <ConfirmSheet
        open={asked !== undefined}
        onClose={() => ask(undefined)}
        title="Verify with Cardea"
        actions={
          <>
            <Button onClick={() => ask(undefined)}>Cancel</Button>
            <ExternalSignInButton
              href="/auth/sign-in"
              variant="contained"
              onRedirectError={setFailure}
              onClick={() => {
                try {
                  if (asked) rememberPlace(asked, sessionStorage, Date.now());
                } catch { /* The sign-in works without the way back. */ }
              }}
            >
              Continue to Cardea
            </ExternalSignInButton>
          </>
        }
      >
        <Typography>
          Nothing was changed. This needs a sign-in from the last five minutes. You come back here
          and make the change again.
        </Typography>
        {failure && <Alert severity="warning">{failure}</Alert>}
      </ConfirmSheet>
    </>
  );
}
