import { useId, useState } from "react";
import {
  Box,
  Button,
  FormControl,
  FormHelperText,
  InputLabel,
  LinearProgress,
  MenuItem,
  Select,
  Typography,
} from "@mui/material";
import { ExpandMore } from "@mui/icons-material";
import { SessionToolsSection } from "./AgentToolsPanel";
import { SessionContextSettings } from "./SessionContextSettings";
import { heldOption, OptionGate } from "./service/OptionGate";
import { ServiceGate } from "./service/ServiceGate";
import { desktopSize } from "./surface/desktopSize";
import { useNetworkActionState } from "./NetworkActionFeedback";
import { isManagedChild } from "./managedCalls";
import type { ConfigOption } from "./protocol";
import { useProviderCatalog } from "./providerCatalog";
import {
  providerConfigOptionDisabled,
  providerConfigOptionOrder,
  providerConfigOptionPresentations,
} from "./providerConfigOptions";
import {
  activeRunConfigPreset,
  isReasoningOptionId,
  runConfigPresetChanges,
  runConfigPresets,
} from "./runConfigPresets";
import { setSessionConfigOptions, useSessionStartStore } from "./useSessionStartController";


// Provider categories are portable; ids cover older declarations without a category.
function isCoreOption(option: ConfigOption): boolean {
  return option.category === "model" || option.category === "thought_level" ||
    ["model", "effort", "reasoning_effort"].includes(option.id);
}

function isPresetDisabled(
  preset: ReturnType<typeof runConfigPresets>[number],
  options: readonly ConfigOption[],
  optionDisabled: (option: ConfigOption) => boolean,
): boolean {
  const changes = runConfigPresetChanges(preset, options);
  const changingModel = changes.some((change) => {
    const option = options.find((item) => item.id === change.configId);
    return option?.category === "model" || option?.id === "model";
  });
  return changes.some((change) => {
    const option = options.find((item) => item.id === change.configId);
    return option ? optionDisabled(option) : !(changingModel && isReasoningOptionId(change.configId));
  });
}

const compactSelect = {
  // Keep spacing explicit instead of inheriting MUI's floating-label margin.
  "label + &": { marginTop: 0 },
  minHeight: desktopSize(44),
  maxWidth: "100%",
  borderRadius: "6px",
  bgcolor: "transparent",
  fontSize: "1rem",
  "& select, & .MuiSelect-select": {
    py: 1,
    pl: 0,
    pr: "24px !important",
    textAlign: "left",
    borderRadius: "6px",
  },
  "&:focus-within": { outline: "2px solid", outlineColor: "primary.main" },
};

/** A choice that cannot be made right now stays focusable: `disabled` drops
 * focus and the ring with it, so a save or a reconnect would take the place
 * of the person using the field. */
const heldSelect = (held: boolean, dimmed: boolean) => ({
  ...(held && { pointerEvents: "none" }),
  ...(dimmed && { opacity: 0.55 }),
});

const fieldProps = (desktop: boolean, id: string, held: boolean) =>
  desktop
    ? { readOnly: held, SelectDisplayProps: { id, "aria-disabled": held || undefined } }
    : {};

const inputProps = (desktop: boolean, id: string, held: boolean) =>
  desktop ? {} : { id, "aria-disabled": held || undefined };

/** Its line is kept: the page is centred, so a row that comes and goes would
 * move every field under the pointer. */
function StartStatus(
  { connected, saving }: { connected: boolean; saving: boolean },
): React.JSX.Element {
  return (
    <Box
      role="status"
      sx={{ textAlign: "center", position: "relative", minHeight: "1.25rem", lineHeight: 1 }}
    >
      {(!connected || saving) && (
        <Typography variant="caption" color="text.secondary" sx={{ lineHeight: "1.25rem" }}>
          {!connected ? "Reconnect to change settings." : "Saving settings…"}
        </Typography>
      )}
      {saving && (
        <LinearProgress sx={{ position: "absolute", left: 0, right: 0, bottom: 0 }} />
      )}
    </Box>
  );
}

function StartToggle({ name, label, open, controls, onToggle }: {
  name: string;
  label: string;
  open: boolean;
  controls: string;
  onToggle: () => void;
}): React.JSX.Element {
  return (
    <Button
      data-start-toggle={name}
      aria-keyshortcuts="Enter"
      aria-expanded={open}
      aria-controls={controls}
      onClick={onToggle}
      endIcon={<ExpandMore sx={{ transform: open ? "rotate(180deg)" : undefined }} />}
      sx={{
        minHeight: desktopSize(44),
        textTransform: "none",
        color: open ? "primary.main" : "text.secondary",
      }}
    >
      {label}
    </Button>
  );
}

const coreRow = {
  minWidth: 0,
  width: "100%",
  display: "flex",
  flexDirection: "column",
  "& > label": { fontSize: "0.75rem", lineHeight: 1.5 },
};

/** Touch retains the native OS pickers; Desktop uses the shared MUI option
 * popup grammar. All edits keep the same signed options and acknowledged writers. */
export function SessionStartSettings(
  { sessionId, desktop }: { sessionId: string; desktop: boolean },
): React.JSX.Element | null {
  const id = useId();
  const StartOption = desktop ? MenuItem : "option";
  const [showOptions, setShowOptions] = useState(false);
  const [showTools, setShowTools] = useState(false);
  useProviderCatalog();
  const { session, rawOptions, connected } = useSessionStartStore(sessionId);
  const action = useNetworkActionState();
  if (isManagedChild(session)) return null;
  const presentations = providerConfigOptionPresentations(
    session?.provider,
    session?.provider_version,
    session?.provider_generation_digest,
  );
  const options = [...rawOptions].sort((a, b) =>
    providerConfigOptionOrder(a, presentations.get(a.id)) -
      providerConfigOptionOrder(b, presentations.get(b.id)) ||
    a.id.localeCompare(b.id)
  );
  const core = options.filter(isCoreOption);
  const advanced = options.filter((option) => !isCoreOption(option));
  const presets = runConfigPresets(
    session?.provider,
    options,
    session?.provider_version,
    session?.provider_generation_digest,
  );
  const active = activeRunConfigPreset(presets, options);
  // Passing states. They hold the fields without greying the choices of a menu
  // that is open, and a save shows only once it is slow enough to notice.
  const waiting = !session || !connected || action.pending;
  const dimmed = !session || !connected || action.progress;
  const optionDisabled = (option: ConfigOption): boolean =>
    !session || heldOption(sessionId, session, option) !== undefined || providerConfigOptionDisabled(session.status, presentations.get(option.id));
  const presetDisabled = (preset: (typeof presets)[number]): boolean =>
    isPresetDisabled(preset, options, optionDisabled);
  const renderOption = (
    option: ConfigOption,
    compact: boolean,
  ): React.JSX.Element => {
    const inputId = `${id}-${option.id}`;
    const current = String(option.currentValue);
    const held = waiting || optionDisabled(option);
    return (
      <FormControl
        key={option.id}
        fullWidth={!compact}
        size="small"
        sx={compact ? coreRow : { minWidth: 0, maxWidth: "100%" }}
      >
        {compact && (
          <Typography
            component="label"
            htmlFor={inputId}
            variant="body2"
            color="text.secondary"
          >
            {option.name}
          </Typography>
        )}
        {!compact && (
          <InputLabel htmlFor={inputId} shrink>{option.name}</InputLabel>
        )}
        <Select
          {...fieldProps(desktop, inputId, held)}
          native={!desktop}
          variant={compact ? "standard" : "outlined"}
          {...(compact ? { disableUnderline: true } : { label: option.name })}
          value={current}
          disabled={option.options.length === 0}
          inputProps={{
            ...inputProps(desktop, inputId, held),
            "aria-label": option.name,
            "data-start-option": option.id,
          }}
          onChange={(event): void => {
            const selected = option.options.find((item) =>
              String(item.value) === event.target.value
            );
            if (!selected || optionDisabled(option)) return;
            void action.run(() =>
              setSessionConfigOptions(sessionId, [{
                configId: option.id,
                value: selected.value,
              }])
            );
          }}
          sx={{
            ...(compact ? compactSelect : { minHeight: 44 }),
            ...heldSelect(held, dimmed || optionDisabled(option)),
          }}
        >
          {!option.options.some((item) => String(item.value) === current) && (
            <StartOption value={current} disabled>{current || "Not set"}</StartOption>
          )}
          {option.options.map((item) => (
            <StartOption key={String(item.value)} value={String(item.value)}>
              {item.name}
            </StartOption>
          ))}
        </Select>
        {!compact && option.description && (
          <FormHelperText>{option.description}</FormHelperText>
        )}
      </FormControl>
    );
  };

  return (
    <Box
      data-session-start-settings
      onClick={(event): void => event.stopPropagation()}
      onKeyDown={(event): void => event.stopPropagation()}
      sx={{
        width: "100%",
        maxWidth: 360,
        textAlign: "left",
        cursor: "default",
      }}
    >
      <Box
        data-start-core
        sx={{
          display: core.length || presets.length ? "grid" : "none",
          gridTemplateColumns: "repeat(2, minmax(0, 1fr))",
          columnGap: 2,
          rowGap: 1.5,
        }}
      >
        {presets.length > 0 && (
          <FormControl
            size="small"
            sx={{
              ...coreRow,
              gridColumn: "1 / -1",
              px: 1.5,
              pt: 1,
              pb: 0.25,
              borderRadius: "10px",
              bgcolor: "action.hover",
            }}
          >
            <Typography
              component="label"
              htmlFor={`${id}-preset`}
              variant="body2"
              color="text.secondary"
            >
              Preset
            </Typography>
            <Select
              {...fieldProps(desktop, `${id}-preset`, waiting)}
              native={!desktop}
              variant="standard"
              disableUnderline
              value={active?.id ?? ""}
              inputProps={{
                ...inputProps(desktop, `${id}-preset`, waiting),
                "aria-label": "Preset",
                "data-start-preset": true,
              }}
              onChange={(event): void => {
                const preset = presets.find((item) =>
                  item.id === event.target.value
                );
                if (!preset || presetDisabled(preset)) {
                  return;
                }
                void action.run(() =>
                  setSessionConfigOptions(
                    sessionId,
                    runConfigPresetChanges(preset, options),
                  )
                );
              }}
              sx={{
                ...compactSelect,
                fontWeight: 600,
                fontSize: "1.0625rem",
                ...heldSelect(waiting, dimmed),
              }}
            >
              <StartOption value="" disabled>Custom</StartOption>
              {presets.map((preset) => (
                <StartOption
                  key={preset.id}
                  value={preset.id}
                  disabled={presetDisabled(preset)}
                >
                  {preset.name}
                </StartOption>
              ))}
            </Select>
          </FormControl>
        )}
        {core.map((option) => <OptionGate key={option.id} session={sessionId} option={option}>{renderOption(option, true)}</OptionGate>)}
      </Box>
      <StartStatus connected={connected} saving={action.progress} />
      <Box
        sx={{
          display: "flex",
          justifyContent: advanced.length > 0 ? "space-between" : "center",
          flexWrap: "wrap",
          gap: 0.5,
          pt: core.length || presets.length ? 0.5 : 0,
          borderTop: core.length || presets.length ? "1px solid" : "none",
          borderColor: "divider",
        }}
      >
        {advanced.length > 0 && (
          <StartToggle
            name="run"
            label="More options"
            open={showOptions}
            controls={`${id}-options`}
            onToggle={(): void => setShowOptions(!showOptions)}
          />
        )}
        <StartToggle
          name="tools"
          label="Tools & memory"
          open={showTools}
          controls={`${id}-tools`}
          onToggle={(): void => setShowTools(!showTools)}
        />
      </Box>
      <Box id={`${id}-options`} hidden={!showOptions}>
        {showOptions && (
          <Box
            sx={{
              pt: 1.5,
              pb: 1,
              display: "grid",
              gridTemplateColumns:
                "repeat(auto-fit, minmax(min(100%, 250px), 1fr))",
              gap: 1.5,
            }}
          >
            {advanced.map((option) => <OptionGate key={option.id} session={sessionId} option={option}>{renderOption(option, false)}</OptionGate>)}
          </Box>
        )}
      </Box>
      <Box id={`${id}-tools`} hidden={!showTools}>
        {showTools && session && (
          <ServiceGate fn="session.tools" session={sessionId} block>
            <SessionToolsSection sessionId={sessionId} disabled={!connected} />
          </ServiceGate>
        )}
      </Box>
      {
        /* The empty conversation above already shows the handoff. */
      }
      {session && (
        <ServiceGate fn="session.context" session={sessionId} block>
          <SessionContextSettings session={session} provenance={false} allowFork={false} />
        </ServiceGate>
      )}
    </Box>
  );
}
