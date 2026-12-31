/** Browser profiles of accounts that are no longer configured. Nothing opens
 * them any more, but each may still hold a sign-in until it is deleted. */
import { Alert, Button, Stack } from "@mui/material";
import { useState } from "react";
import { deleteLeftBrowser, type LeftBrowser } from "./leftBrowserApi";

export function LeftBrowsers({
  profiles,
  dataset,
  onChange,
}: {
  profiles: readonly LeftBrowser[] | undefined;
  dataset: string;
  onChange: () => void;
}): React.JSX.Element | null {
  const [confirm, setConfirm] = useState("");
  const [pending, setPending] = useState(false);
  const [failed, setFailed] = useState(false);
  if (!profiles?.length) return null;
  const remove = async (profile: LeftBrowser) => {
    setPending(true);
    setFailed(false);
    try {
      await deleteLeftBrowser(profile, dataset);
    } catch {
      setFailed(true);
    } finally {
      setPending(false);
      setConfirm("");
      onChange();
    }
  };
  return (
    <Alert severity="warning" data-left-browsers>
      These accounts no longer have a browser here, but their saved browser sign-ins are still on
      the Machine. Deleting one cannot be undone.
      {profiles.map((profile) => {
        const key = `${profile.machine_id} ${profile.account_id}`;
        const place = `${profile.scope} on ${profile.machine_id}`;
        return (
          <Stack key={key} direction="row" flexWrap="wrap">
            {confirm === key ? (
              <>
                <Button disabled={pending} color="error" onClick={() => void remove(profile)}>
                  Delete {place}
                </Button>
                <Button disabled={pending} onClick={() => setConfirm("")}>
                  Cancel
                </Button>
              </>
            ) : (
              <Button disabled={pending} onClick={() => setConfirm(key)}>
                Reset browser of {place}
              </Button>
            )}
          </Stack>
        );
      })}
      {failed && (
        <div role="alert">
          The deletion could not be confirmed. Check the Machine connection and retry.
        </div>
      )}
    </Alert>
  );
}
