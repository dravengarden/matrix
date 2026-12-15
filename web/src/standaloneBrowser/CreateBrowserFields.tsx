/** The Create dialog's Browser form (chg-9c8gx3): an optional start page,
 * the Machine (hidden when only one can run it) and the network notice. The
 * name is the dialog's shared title field. Creating lands the browser in the
 * dialog's folder and opens it as a Desktop workspace item. */
import { MenuItem, Stack, Typography } from "@mui/material";
import { useEffect, useRef, useState } from "react";
import { CockpitTextField } from "../desktop/modalCockpitViews";
import { uiSize } from "../ui";
import { type StandaloneBrowser, createBrowser, normalizeStartUrl } from "./api";
import { openBrowserWorkspace } from "./route";
import {
  type BrowserListState,
  browsersCreatable,
  refreshBrowsers,
  useStandaloneBrowsers,
} from "./store";

export const CREATE_BROWSER_REQUEST = "cowboy:create-browser";

/** The sidebar opens the same mounted Create dialog as New Session. */
export function useBrowserRequest(enabled: boolean, open: boolean) {
  const requested = useRef(false);
  useEffect(() => {
    if (!enabled || open) return;
    const request = () => {
      requested.current = true;
    };
    globalThis.addEventListener(CREATE_BROWSER_REQUEST, request);
    return () => globalThis.removeEventListener(CREATE_BROWSER_REQUEST, request);
  }, [enabled, open]);
  return requested;
}

function capableMachines(state: BrowserListState): string[] {
  return state.status === "ready"
    ? state.list.capable_machines.map((machine) => machine.machine_id)
    : [];
}

/** The Browser tab's state, owned by the dialog: the shared list, the
 * fields and the create step. */
export function useCreateBrowser(open: boolean) {
  return useBrowserForm(useStandaloneBrowsers(open));
}

export function useBrowserForm(browsers: BrowserListState) {
  const machines = capableMachines(browsers);
  const [startPage, setStartPage] = useState("");
  const [machineChoice, setMachineChoice] = useState<string | null>(null);
  const preferred = browsers.status === "ready" ? browsers.list.default_machine : null;
  const machine =
    (machineChoice && machines.includes(machineChoice) ? machineChoice : null) ??
    (preferred && machines.includes(preferred) ? preferred : null) ??
    machines[0] ??
    null;
  const startUrl = startPage.trim() ? normalizeStartUrl(startPage) : undefined;
  const count = browsers.status === "ready" ? browsers.list.browsers.length : 0;
  const limit = browsers.status === "ready" ? browsers.list.limit : 0;
  const ready = machine !== null && startUrl !== null && count < limit;
  return {
    /** Whether the Browser tab exists (the Service gate is open). */
    available: browsersCreatable(browsers),
    machines,
    machine,
    guarded:
      browsers.status === "ready" &&
      browsers.list.capable_machines.some((row) => row.machine_id === machine && row.guarded),
    setMachine: setMachineChoice,
    startPage,
    setStartPage,
    startUrlInvalid: startUrl === null,
    defaultLabel: `Browser ${count + 1}`,
    blocked:
      machine === null
        ? "No Machine can run a browser right now."
        : count >= limit
          ? "You have reached the browser limit."
          : null,
    ready,
    reset: () => {
      setStartPage("");
      setMachineChoice(null);
    },
    create: async (label: string, folder: string | null): Promise<StandaloneBrowser> => {
      if (!machine || startUrl === null)
        throw new Error("Choose a Machine and an https:// start page.");
      const created = await createBrowser({
        machine_id: machine,
        ...(label.trim() ? { label: label.trim() } : {}),
        ...(startUrl ? { start_url: startUrl } : {}),
        folder_id: folder,
      });
      await refreshBrowsers();
      openBrowserWorkspace(created.browser_id);
      return created;
    },
  };
}

export type CreateBrowserState = ReturnType<typeof useCreateBrowser>;

export function CreateBrowserFields({
  state,
  disabled,
  desktop,
}: {
  state: CreateBrowserState;
  disabled: boolean;
  desktop: boolean;
}): React.JSX.Element {
  return (
    <Stack spacing={desktop ? uiSize(8) : 1.5} data-create-browser-fields>
      <CockpitTextField
        cockpit={desktop}
        size={desktop ? "small" : "medium"}
        label="Start page (optional)"
        placeholder="https://example.com"
        value={state.startPage}
        disabled={disabled}
        error={state.startUrlInvalid}
        helperText={
          state.startUrlInvalid
            ? "Use an https:// address."
            : "Opened once, the first time the browser starts."
        }
        onChange={(event) => state.setStartPage(event.target.value)}
        autoComplete="off"
      />
      {state.machines.length > 1 ? (
        <CockpitTextField
          cockpit={desktop}
          select
          size={desktop ? "small" : "medium"}
          label="Machine"
          value={state.machine ?? ""}
          disabled={disabled}
          onChange={(event) => state.setMachine(event.target.value)}
        >
          {state.machines.map((machine) => (
            <MenuItem key={machine} value={machine}>
              {machine}
            </MenuItem>
          ))}
        </CockpitTextField>
      ) : null}
      <Typography variant="caption" color="text.secondary" data-create-browser-notice>
        {state.blocked ??
          (state.guarded
            ? `Traffic leaves from ${state.machine}; Claude and Anthropic sites are blocked there.`
            : `Runs on ${state.machine}; pages can reach that Machine's network.`)}
      </Typography>
      <Typography variant="caption" color="text.secondary">
        Use one browser per signed-in account.
      </Typography>
    </Stack>
  );
}
