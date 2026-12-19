import { Box, useMediaQuery } from "@mui/material";
import { identityWindows, type AboutValues, type OrderChoice } from "./aboutPreferences";
import { SettingsSelect } from "./settings/SettingsSelect";
import { Text, useUiTokens } from "./ui/primitives";
import {
  UI_MOTION,
  UI_RADIUS,
  UI_TOUCH_TARGET,
  UI_WEIGHT,
  uiSize,
} from "./ui/tokens/designTokens";

function inheritedExclusionNote(
  values: AboutValues,
  id: string,
  name: string,
  meters: readonly { id: string; name: string }[],
): string | undefined {
  const hidden = new Set(values.usage_top_bar_hidden);
  if (hidden.has(id)) return undefined;
  const hiddenGroups = meters.filter((m) => hidden.has(`${id}::${m.id}`));
  if (hiddenGroups.length > 0) {
    return hiddenGroups.length === meters.length
      ? "All meters hidden by group filter"
      : `${hiddenGroups.length} meter${hiddenGroups.length === 1 ? "" : "s"} hidden by group filter`;
  }
  if (hidden.has(name)) return "Hidden by legacy account filter";
  return undefined;
}

function StatusBarToggle({
  checked,
  disabled,
  ariaLabel,
  onChange,
}: {
  checked: boolean;
  disabled: boolean;
  ariaLabel: string;
  onChange: () => void;
}) {
  const tokens = useUiTokens();
  const coarse = useMediaQuery("(pointer: coarse)");
  const trackW = coarse ? "36px" : uiSize(28);
  const trackH = coarse ? "20px" : uiSize(16);
  const thumb = coarse ? "16px" : uiSize(12);
  const offset = coarse ? "16px" : uiSize(12);
  return (
    <Box
      component="label"
      sx={{
        position: "relative",
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        minWidth: coarse ? `${UI_TOUCH_TARGET.frequent}px` : uiSize(28),
        minHeight: coarse ? `${UI_TOUCH_TARGET.frequent}px` : uiSize(24),
        cursor: disabled ? "default" : "pointer",
        flexShrink: 0,
      }}
    >
      <Box
        component="input"
        type="checkbox"
        checked={checked}
        disabled={disabled}
        aria-label={ariaLabel}
        onChange={onChange}
        sx={{
          position: "absolute",
          inset: 0,
          m: 0,
          opacity: 0,
          cursor: "inherit",
          "&:focus-visible + [data-switch-track]": {
            boxShadow: `0 0 0 2px ${tokens.border.focusItem}`,
          },
        }}
      />
      <Box
        data-switch-track
        sx={{
          position: "relative",
          width: trackW,
          height: trackH,
          borderRadius: `${UI_RADIUS.pill}px`,
          bgcolor: checked ? tokens.accent.main : tokens.border.strong,
          opacity: disabled ? 0.48 : 1,
          transition: `background-color ${UI_MOTION.fast}ms ease`,
        }}
      >
        <Box
          sx={{
            position: "absolute",
            top: "2px",
            left: "2px",
            width: thumb,
            height: thumb,
            borderRadius: "50%",
            bgcolor: tokens.surface.panel,
            boxShadow: tokens.shadow.control,
            transform: checked ? `translateX(${offset})` : "translateX(0)",
            transition: `transform ${UI_MOTION.fast}ms ease`,
          }}
        />
      </Box>
    </Box>
  );
}

const WINDOW_ORDERS = ["5h", "W"] as const;
const WINDOW_ORDER_LABELS: Record<(typeof WINDOW_ORDERS)[number], string> = {
  "5h": "5h then weekly",
  W: "Weekly then 5h",
};

function IdentityChoiceRow({
  id,
  item,
  index,
  choices,
  values,
  disabled,
  onChange,
}: {
  id: string;
  item: OrderChoice;
  index: number;
  choices: { usage_order: OrderChoice[] };
  values: AboutValues;
  disabled: boolean;
  onChange: (changes: Partial<AboutValues>) => void;
}) {
  const tokens = useUiTokens();
  const name = item.identity_name ?? item.name;
  const { meter, first } = identityWindows(values, id, name);
  const meters = [
    ...new Map(
      choices.usage_order
        .filter((v) => v.identity_id === id)
        .flatMap((v) => v.groups ?? [])
        .map((g) => [g.id, g]),
    ).values(),
  ];
  const meterValues = ["auto", ...meters.map((m) => m.id)];
  const meterLabels = new Map([
    ["auto", "Default meter"],
    ...meters.map((m) => [m.id, m.name] as const),
  ]);
  const save = (next: string, order: string) =>
    onChange({
      usage_windows: [
        ...(values.usage_windows ?? []).filter((entry) => !entry.startsWith(id + "::")),
        [id, next, order, order === "W" ? "5h" : "W"].join("::"),
      ],
    });
  const visible = !values.usage_top_bar_hidden.includes(id);
  const exclusionNote = inheritedExclusionNote(values, id, name, meters);
  const orderValue: (typeof WINDOW_ORDERS)[number] = first === "W" ? "W" : "5h";
  return (
    <Box
      data-status-bar-identity={id}
      sx={{
        display: "grid",
        gridTemplateColumns: `minmax(0, 1fr) ${uiSize(152)} ${uiSize(140)}`,
        alignItems: "center",
        gap: uiSize(10),
        minHeight: uiSize(36),
        px: uiSize(10),
        py: uiSize(5),
        borderTop: index === 0 ? 0 : `1px solid ${tokens.border.subtle}`,
        "&:hover": { bgcolor: tokens.surface.hover },
        "@container identity-choices (max-width: 440px)": {
          gridTemplateColumns: "minmax(0, 1fr)",
          gap: uiSize(6),
          py: uiSize(8),
        },
      }}
    >
      <Box sx={{ display: "flex", alignItems: "center", gap: uiSize(10), minWidth: 0 }}>
        <StatusBarToggle
          checked={visible}
          disabled={disabled}
          ariaLabel={`Show ${name} in Status Bar`}
          onChange={() =>
            onChange({
              usage_top_bar_hidden: visible
                ? [...values.usage_top_bar_hidden, id]
                : values.usage_top_bar_hidden.filter((v) => v !== id),
            })
          }
        />
        <Box sx={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
          <Text
            role="body"
            weight={UI_WEIGHT.medium}
            tone={visible ? "primary" : "muted"}
            truncate
          >
            {name}
          </Text>
          {exclusionNote && (
            <Text role="micro" tone="warning" truncate>
              {exclusionNote}
            </Text>
          )}
        </Box>
      </Box>
      <Box
        sx={{
          display: "contents",
          "@container identity-choices (max-width: 440px)": {
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 140px), 1fr))",
            gap: uiSize(6),
            pl: uiSize(38),
          },
        }}
      >
        <SettingsSelect
          name={`${name} meter`}
          values={meterValues}
          value={meterLabels.has(meter) ? meter : "auto"}
          disabled={disabled || !visible}
          width="100%"
          label={(v) => meterLabels.get(v) ?? v}
          change={(next) => save(next, orderValue)}
        />
        <SettingsSelect
          name={`${name} window order`}
          values={WINDOW_ORDERS}
          value={orderValue}
          disabled={disabled || !visible}
          width="100%"
          label={(v) => WINDOW_ORDER_LABELS[v]}
          change={(next) => save(meter, next)}
        />
      </Box>
    </Box>
  );
}

export function IdentityChoices({
  choices,
  values,
  onChange,
  disabled,
}: {
  choices: { usage_order: OrderChoice[] };
  values: AboutValues;
  disabled: boolean;
  onChange: (changes: Partial<AboutValues>) => void;
}) {
  const tokens = useUiTokens();
  const identities = [
    ...new Map(
      choices.usage_order.flatMap((item) =>
        item.identity_id ? [[item.identity_id, item] as const] : [],
      ),
    ),
  ];
  if (identities.length === 0) {
    return (
      <Text role="caption" tone="muted" sx={{ px: uiSize(10), py: uiSize(6) }}>
        No accounts available for the Status Bar.
      </Text>
    );
  }
  return (
    <Box
      data-status-bar-matrix
      sx={{
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.control}px`,
        bgcolor: tokens.surface.panel,
        overflow: "hidden",
        containerType: "inline-size",
        containerName: "identity-choices",
      }}
    >
      <Box
        sx={{
          display: "grid",
          gridTemplateColumns: `minmax(0, 1fr) ${uiSize(152)} ${uiSize(140)}`,
          alignItems: "center",
          gap: uiSize(10),
          px: uiSize(10),
          py: uiSize(6),
          bgcolor: tokens.surface.subtle,
          borderBottom: `1px solid ${tokens.border.subtle}`,
          "@container identity-choices (max-width: 440px)": {
            display: "none",
          },
        }}
      >
        <Text role="overline" tone="muted">
          Account
        </Text>
        <Text role="overline" tone="muted">
          Meter
        </Text>
        <Text role="overline" tone="muted">
          Window order
        </Text>
      </Box>
      {identities.map(([id, item], index) => (
        <IdentityChoiceRow
          key={id}
          id={id}
          item={item}
          index={index}
          choices={choices}
          values={values}
          disabled={disabled}
          onChange={onChange}
        />
      ))}
    </Box>
  );
}
