import { heldReason } from "./service/serviceFunctions";
import { Box } from "@mui/material";
import { ChatBubbleOutline, FolderOutlined, PublicOutlined } from "@mui/icons-material";
import { type SegmentedTabChangeSource, SegmentedTabs } from "./SegmentedTabs";
import { Kbd } from "./Kbd";
import { Keycap } from "./ui/primitives/Keycap";
import { tokenVar } from "./ui/themes/variables";
import { UI_ICON, UI_TYPE, uiSize } from "./ui/tokens/designTokens";

export type CreateVariant = "session" | "folder" | "browser";

const CREATE_VARIANTS: readonly {
  value: CreateVariant;
  label: string;
  icon: React.JSX.Element;
}[] = [
  { value: "session", label: "Session", icon: <ChatBubbleOutline /> },
  { value: "folder", label: "Folder", icon: <FolderOutlined /> },
  { value: "browser", label: "Browser", icon: <PublicOutlined /> },
];

export function createVariantTabId(variant: CreateVariant): string {
  return `create-${variant}-tab`;
}

export function CreateVariantPicker({
  value,
  disabled,
  onChange,
  keyboard = false,
  digitsAvailable = false,
  cockpit = false,
  browser = false,
}: {
  value: CreateVariant;
  disabled: boolean;
  onChange: (value: CreateVariant, source: SegmentedTabChangeSource) => void;
  /** Desktop: the modal grammar's tab keys (FOCUS.md "Modals"): `1`–`3`
   *  and `H/L`, each tab showing its digit. */
  keyboard?: boolean;
  /** The dialog is in Normal, where digits pick a tab. */
  digitsAvailable?: boolean;
  /** Create on Desktop: keep SegmentedTabs' roving/event contract. */
  cockpit?: boolean;
  /** Offer the standalone Browser tab (`3`; Desktop, Service gate open). */
  browser?: boolean;
}): React.JSX.Element {
  return (
    <SegmentedTabs
      value={value}
      onChange={onChange}
      aria-label="Create type"
      disabled={disabled}
      vimKeys={keyboard}
      fullWidth={!cockpit}
      {...(cockpit ? { sx: cockpitSegmentsSx } : {})}
      options={CREATE_VARIANTS.filter((variant) => browser || variant.value !== "browser").map(({ value, label, icon }, index) => ({
        value,
        icon,
        held: value === "session" ? undefined : heldReason(value === "folder" ? "page.folders" : "page.browsers"),
        label: keyboard ? (
          <Box component="span" sx={{ display: "inline-flex", alignItems: "center" }}>
            {label}
            {cockpit ? (
              <Keycap
                keys={String(index + 1)}
                state={digitsAvailable ? "available" : "inactive"}
                scope="global"
                size="xs"
                sx={{ ml: uiSize(4) }}
              />
            ) : (
              <Kbd
                keys={String(index + 1)}
                availability={digitsAvailable ? "available" : "inactive"}
              />
            )}
          </Box>
        ) : (
          label
        ),
        ...(keyboard ? { keyShortcuts: String(index + 1) } : {}),
        id: createVariantTabId(value),
        controls: "create-variant-panel",
        ariaLabel: label,
      }))}
    />
  );
}

const cockpitSegmentsSx = {
  "&& [data-segmented-tab]": {
    px: uiSize(8),
    gap: uiSize(6),
    fontSize: UI_TYPE.md,
    "& .segmented-tab-icon .MuiSvgIcon-root": { fontSize: UI_ICON.sm },
  },
  "&& [data-segmented-tab].Mui-disabled": { color: tokenVar("text.muted") },
} as const;
