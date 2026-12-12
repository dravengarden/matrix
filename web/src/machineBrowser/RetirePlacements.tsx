import { Alert, Button, Stack } from "@mui/material";
import { useState } from "react";
import { machineBrowserApi } from "./api";
import type { MachineBrowserController } from "./useMachineBrowser";

export function RetirePlacements({
  browser,
  account,
  dataset,
}: {
  browser: MachineBrowserController;
  account: string;
  dataset: string;
}) {
  const [pending, setPending] = useState(false);
  const [failed, setFailed] = useState(false);
  const [confirm, setConfirm] = useState("");
  const read = browser.model.read;
  const identity = read?.browser_identity;
  if (!read || !identity || !read.restricted_placements?.length) return null;
  const retire = async (machine: string, revision: number) => {
    setPending(true);
    setFailed(false);
    try {
      await machineBrowserApi.reset(
        account,
        dataset,
        machine,
        revision,
        new AbortController().signal,
        identity,
        true,
      );
    } catch {
      setFailed(true);
    } finally {
      setPending(false);
      setConfirm("");
      browser.refresh();
    }
  };
  return (
    <Alert severity="warning">
      This browser requires a Machine pinned for its Provider. Retiring a placement permanently
      deletes its {read.share ? "shared profile for all members" : "profile"} on that Machine. You
      can then start fresh on the pinned Machine.
      {read.placements
        .filter((row) => read.restricted_placements?.includes(row.machine_id))
        .map((row) => {
          const key = JSON.stringify([identity, row.machine_id, row.profile_revision]);
          return (
            <Stack key={key} direction="row">
              {confirm === key ? (
                <>
                  <Button
                    disabled={pending}
                    color="error"
                    onClick={() => void retire(row.machine_id, row.profile_revision)}
                  >
                    Delete profile on {row.machine_id}
                  </Button>
                  <Button disabled={pending} onClick={() => setConfirm("")}>
                    Cancel
                  </Button>
                </>
              ) : (
                <Button disabled={pending} onClick={() => setConfirm(key)}>
                  Retire placement on {row.machine_id}
                </Button>
              )}
            </Stack>
          );
        })}
      {failed && (
        <div role="alert">
          Retirement could not be confirmed. Check the Machine connection and retry.
        </div>
      )}
    </Alert>
  );
}
