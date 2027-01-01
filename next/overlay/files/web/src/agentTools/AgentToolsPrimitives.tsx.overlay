import { uiSize } from "../ui/tokens/designTokens";
import { cssTint, tokenVar } from "../ui/themes/variables";
import Check from "@mui/icons-material/Check";
import ExpandMore from "@mui/icons-material/ExpandMore";
import {
  Box,
  ButtonBase,
  Chip,
  Collapse,
  MenuItem,
  Select,
  Stack,
  Switch,
  Typography,
} from "@mui/material";
import React, { useState } from "react";
import {
  agentLabel,
  choiceFor,
  choiceValues,
  DEFAULT_REVIEW_PREFERENCES,
  type ReviewEffort,
  type ReviewPreferences,
  type TargetChoice,
  type ToolOption,
  type ToolPreset,
} from "../agentTools";
import { ProviderIcon } from "../ProviderIcon";
import { desktopSize, glyphSize } from "../surface/desktopSize";

export function Row({
  label,
  description,
  children,
}: {
  label: string;
  description?: string;
  children: React.ReactNode;
}): React.JSX.Element {
  return (
    <Stack
      data-settings-row
      direction="row"
      alignItems="center"
      justifyContent="space-between"
      spacing={2}
      sx={{ py: 0.75, minHeight: 44 }}
    >
      <Stack sx={{ minWidth: 0 }}>
        <Typography variant="body2">{label}</Typography>
        {description && (
          <Typography variant="caption" color="text.secondary">
            {description}
          </Typography>
        )}
      </Stack>
      <Box sx={{ flexShrink: 0, display: "flex", alignItems: "center", gap: 1 }}>{children}</Box>
    </Stack>
  );
}

export function Heading({ children }: { children: React.ReactNode }): React.JSX.Element {
  return (
    <Typography
      variant="overline"
      color="text.secondary"
      sx={{ letterSpacing: 0.8, lineHeight: 1.6, display: "block", pt: 1 }}
    >
      {children}
    </Typography>
  );
}

/** Reviewer family order and routine effort for each agent kind. */
export function ReviewPreferenceRows({
  review: current,
  disabled,
  onChange,
}: {
  review: ReviewPreferences | undefined;
  disabled: boolean;
  onChange: (review: ReviewPreferences) => void;
}): React.JSX.Element {
  return (
    <>
      <Heading>Review preference</Heading>
      {(["claude", "gpt"] as const).map((family) => {
        const review = current ?? DEFAULT_REVIEW_PREFERENCES;
        const models: [string, string] = family === "claude" ? ["opus", "fable"] : ["sol", "astra"];
        const label = (model: string) =>
          ({ opus: "Opus", fable: "Fable", astra: "Astra", sol: "SOL" })[model];
        const choices = [models, [...models].reverse(), [models[0]], [models[1]]];
        return (
          <Row
            key={family}
            label={family === "claude" ? "Claude reviewer" : "GPT reviewer"}
            description="Preferred model first; alternatives only when quota or availability requires it"
          >
            <Select
              size="small"
              value={review[family].join(",")}
              disabled={disabled}
              inputProps={{
                "aria-label": `${family === "claude" ? "Claude" : "GPT"} review preference`,
              }}
              onChange={(event) => onChange({ ...review, [family]: event.target.value.split(",") })}
            >
              {choices.map((order) => (
                <MenuItem key={order.join(",")} value={order.join(",")}>
                  {order.length === 1 ? `${label(order[0]!)} only` : order.map(label).join(" → ")}
                </MenuItem>
              ))}
            </Select>
          </Row>
        );
      })}
      {/* Older Controllers omit effort and reject it on write. */}
      {current?.claude_effort !== undefined &&
        (["claude", "gpt"] as const).map((family) => {
          const review = current;
          const key = family === "claude" ? "claude_effort" : "gpt_effort";
          const name = family === "claude" ? "Claude" : "GPT";
          return (
            <Row
              key={key}
              label={`${name} review cost`}
              description={
                family === "gpt"
                  ? "Balanced and Economy use Astra 6.3 Medium, including for high-risk reviews. Only the critical class automatically selects High. Efforts above High require an explicit user request or approval."
                  : "Balanced: routine uses Opus High; high-risk uses Opus Max. Fable only when explicitly requested by the user. Economy: routine uses Opus default."
              }
            >
              <Select
                size="small"
                value={review[key] ?? "max"}
                disabled={disabled}
                inputProps={{ "aria-label": `${name} review cost` }}
                onChange={(event) =>
                  onChange({ ...review, [key]: event.target.value as ReviewEffort })
                }
              >
                <MenuItem value="max">Balanced</MenuItem>
                <MenuItem value="standard">Economy</MenuItem>
              </Select>
            </Row>
          );
        })}
    </>
  );
}

type Preset = ToolPreset;

/** One recommended choice inside a target card: a compact selectable row in
 * the Run configuration preset material. */
export function PresetChoice({
  name,
  detail,
  tag,
  selected,
  disabled,
  onSelect,
}: {
  name: string;
  detail: string;
  tag?: string | undefined;
  selected: boolean;
  disabled: boolean;
  onSelect: () => void;
}): React.JSX.Element {
  return (
    <ButtonBase
      role="radio"
      aria-checked={selected}
      aria-label={name}
      disabled={disabled}
      onClick={onSelect}
      sx={{
        width: "100%",
        minHeight: 44,
        px: 1.25,
        py: 0.5,
        gap: 1,
        borderRadius: 1,
        border: 1,
        borderColor: selected ? "primary.main" : "divider",
        bgcolor: (_theme) =>
          selected
            ? cssTint(tokenVar("accent.solid"), 0.13)
            : cssTint(tokenVar("surface.canvas"), 0.34),
        textAlign: "left",
        justifyContent: "flex-start",
        touchAction: "manipulation",
        "&.Mui-disabled": { opacity: 0.46 },
      }}
    >
      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Stack direction="row" spacing={0.75} alignItems="center">
          <Typography variant="body2" noWrap sx={{ fontWeight: 650 }}>
            {name}
          </Typography>
          {tag && (
            <Chip
              label={tag}
              size="small"
              color="primary"
              variant="outlined"
              sx={{ height: uiSize(18), fontSize: "0.625rem" }}
            />
          )}
        </Stack>
        {detail && (
          <Typography variant="caption" color="text.secondary" noWrap component="div">
            {detail}
          </Typography>
        )}
      </Box>
      <Box
        aria-hidden
        sx={{ width: desktopSize(18), display: "grid", placeItems: "center", flexShrink: 0 }}
      >
        {selected && <Check sx={{ fontSize: glyphSize(18) }} />}
      </Box>
    </ButtonBase>
  );
}

export function SectionLabel({ children }: { children: React.ReactNode }): React.JSX.Element {
  return (
    <Typography
      variant="overline"
      color="text.secondary"
      sx={{ display: "block", lineHeight: 1.6, letterSpacing: 0.6, pt: 0.5 }}
    >
      {children}
    </Typography>
  );
}

/** What a target's calls run with, in a few words for the folded card. */
function choiceSummary(
  choice: TargetChoice | undefined,
  presets: readonly Preset[],
  options: readonly ToolOption[],
): string {
  if (choice?.preset) {
    return presets.find((preset) => preset.id === choice.preset)?.name ?? choice.preset;
  }
  if (choice?.options) {
    const parts = options
      .filter((option) => choice.options?.[option.id] !== undefined)
      .map((option) => {
        const value = choice.options![option.id]!;
        return option.choices.find((c) => c.value === value)?.name ?? value;
      });
    return `Custom · ${parts.join(" · ")}`;
  }
  return "Agent default";
}

/** A callable agent, folded to one row: its name, what its calls run with
 * and its switch. Unfolded, the recommended presets come first; the finer
 * settings below them set each option directly. One card per Provider. */
function CallTargetCustomOptions({
  label,
  options,
  values,
  editable,
  onSetValue,
}: {
  label: string;
  options: readonly ToolOption[];
  values: Record<string, string>;
  editable: boolean;
  onSetValue: (id: string, value: string) => void;
}): React.JSX.Element | null {
  if (options.length === 0) return null;
  return (
    <>
      <SectionLabel>Custom</SectionLabel>
      <Stack spacing={1} data-call-target-options>
        {options.map((option) => (
          <Stack key={option.id} direction="row" alignItems="center" spacing={1.5}>
            <Typography variant="body2" sx={{ flex: 1, minWidth: 0 }}>
              {option.name}
            </Typography>
            <Select
              size="small"
              displayEmpty
              value={values[option.id] ?? ""}
              disabled={!editable}
              onChange={(event): void => onSetValue(option.id, String(event.target.value))}
              inputProps={{ "aria-label": `${label} ${option.name}` }}
              sx={{ minWidth: 168, maxWidth: "60%" }}
            >
              <MenuItem value="">
                <Typography component="span" color="text.secondary">
                  Agent default
                </Typography>
              </MenuItem>
              {option.choices.map((item) => (
                <MenuItem key={item.value} value={item.value}>
                  {item.name}
                </MenuItem>
              ))}
            </Select>
          </Stack>
        ))}
      </Stack>
    </>
  );
}

export function CallTargetCard({
  agent,
  own = false,
  presets,
  options,
  allowed,
  choice,
  disabled,
  onAllowed,
  onChoice,
}: {
  agent: string;
  /** The session's own agent family, which Auto tries last. */
  own?: boolean;
  presets: readonly Preset[];
  options: readonly ToolOption[];
  allowed: boolean;
  choice: TargetChoice | undefined;
  disabled: boolean;
  onAllowed: (allowed: boolean) => void;
  onChoice: (choice: TargetChoice) => void;
}): React.JSX.Element {
  const [open, setOpen] = useState(false);
  const label = agentLabel(agent);
  const values = choiceValues(choice, presets);
  const editable = !disabled && allowed;
  const setValue = (id: string, value: string): void => {
    const next = { ...values };
    if (value) next[id] = value;
    else delete next[id];
    onChoice(choiceFor(next, presets));
  };
  return (
    <Box
      data-call-target={agent}
      sx={{
        border: 1,
        borderColor: allowed && !disabled ? "primary.main" : "divider",
        borderRadius: 1.5,
        bgcolor: cssTint(tokenVar("surface.canvas"), 0.34),
        overflow: "hidden",
      }}
    >
      <Stack direction="row" alignItems="center" sx={{ pr: 1 }}>
        <ButtonBase
          aria-expanded={open}
          aria-label={`${label} call settings`}
          onClick={(): void => setOpen((value) => !value)}
          sx={{
            flex: 1,
            minWidth: 0,
            minHeight: 56,
            pl: 1.5,
            pr: 1,
            gap: 1.25,
            justifyContent: "flex-start",
            textAlign: "left",
            opacity: disabled ? 0.6 : 1,
          }}
        >
          <ProviderIcon provider={agent} sx={{ fontSize: "1.375rem" }} />
          <Box sx={{ flex: 1, minWidth: 0 }}>
            <Typography variant="body2" sx={{ fontWeight: 700 }}>
              {label}
              {own && (
                <Typography component="span" variant="caption" color="text.secondary">
                  {" · this agent"}
                </Typography>
              )}
            </Typography>
            <Typography variant="caption" color="text.secondary" noWrap component="div">
              {allowed ? choiceSummary(choice, presets, options) : "Not called"}
            </Typography>
          </Box>
          <ExpandMore
            fontSize="small"
            sx={{
              color: "text.secondary",
              transition: "transform 160ms",
              transform: open ? "rotate(180deg)" : "none",
            }}
          />
        </ButtonBase>
        <Switch
          checked={allowed}
          disabled={disabled}
          onChange={(_, checked): void => onAllowed(checked)}
          slotProps={{ input: { "aria-label": `Allow calls to ${label}` } }}
        />
      </Stack>
      <Collapse in={open} unmountOnExit>
        <Box sx={{ px: 1.5, pb: 1.5 }}>
          <SectionLabel>Recommended</SectionLabel>
          <Stack role="radiogroup" aria-label={`${label} model and reasoning`} spacing={0.75}>
            <PresetChoice
              name="Agent default"
              detail={`${label}'s own default model and reasoning`}
              selected={!choice?.preset && !choice?.options}
              disabled={!editable}
              onSelect={(): void => onChoice({})}
            />
            {presets.map((candidate) => (
              <PresetChoice
                key={candidate.id}
                name={candidate.name}
                detail={candidate.detail}
                tag={candidate.is_default ? "Provider default" : undefined}
                selected={candidate.id === choice?.preset}
                disabled={!editable}
                onSelect={(): void => onChoice({ preset: candidate.id })}
              />
            ))}
          </Stack>
          <CallTargetCustomOptions
            label={label}
            options={options}
            values={values}
            editable={editable}
            onSetValue={setValue}
          />
        </Box>
      </Collapse>
    </Box>
  );
}

export function choices(values: readonly number[], current: number): number[] {
  return [...new Set([...values, current])].sort((left, right) => left - right);
}

/** One editor for a session's effective tools and an agent kind's defaults. */
