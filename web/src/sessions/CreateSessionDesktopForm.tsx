import { Box, type BoxProps, ButtonBase, Chip } from "@mui/material";
import { type ReactNode, type Ref, useId } from "react";
import { DesktopModal, DesktopModalBody, DesktopModalFooter } from "../desktop/DesktopModal";
import { desktopImeOwnsKey } from "../desktop/commands/imeShortcut";
import {
  cockpitFieldLabelSx,
  cockpitInsetControlSx,
  DesktopOnlyModalPane,
} from "../desktop/modalCockpitViews";
import { MOD_LABEL } from "../platform";
import { Action } from "../ui/primitives/Action";
import { OpensChevron } from "../ui/primitives/OpensChevron";
import { uiFocusControlChromeSx } from "../ui/primitives/focusStyles";
import { Text } from "../ui/primitives/layout";
import { tokenVar } from "../ui/themes/variables";
import { UI_BORDER, UI_RADIUS, uiSize, UI_TYPE } from "../ui/tokens/designTokens";

/** Desktop keeps the form in one modal layer. The only submit command is
 * Mod+Enter (via CreateDialog's existing useConfirmEnter), not bare Enter
 * on a focused primary button. CloseAction owns close/back in the header. */
export function CreateSessionDesktopForm({
  open,
  title,
  paperRef,
  wide,
  threeTabs,
  onClose,
  onCreate,
  canCreate,
  creating,
  editingFolderDefault,
  createLabel,
  children,
}: {
  open: boolean;
  title: string;
  paperRef: Ref<HTMLDivElement>;
  wide: boolean;
  threeTabs?: boolean;
  onClose: () => void;
  onCreate: () => void;
  canCreate: boolean;
  creating: boolean;
  editingFolderDefault: boolean;
  createLabel: string;
  children: ReactNode;
}) {
  const shortcut = MOD_LABEL === "⌘" ? "⌘↵" : "Ctrl+↵";
  return (
    <DesktopModal
      open={open}
      title={title}
      onClose={onClose}
      paperRef={paperRef}
      width={wide ? 860 : threeTabs ? 560 : 444}
      actionHints={[
        {
          keys: shortcut,
          label: editingFolderDefault ? "Back" : "Create",
          state: canCreate ? "available" : "inactive",
        },
      ]}
      footer={
        <DesktopModalFooter>
          <Box
            onKeyDown={(event) => {
              if (
                !desktopImeOwnsKey(event.nativeEvent) &&
                (event.key === "Enter" || event.code === "Enter" || event.code === "NumpadEnter")
              )
                event.preventDefault();
            }}
          >
            <Action
              variant="primary"
              shortcut={shortcut}
              disabled={!canCreate && !creating}
              pending={creating}
              onClick={onCreate}
              sx={{
                "&.Mui-disabled:not([aria-busy='true'])": {
                  bgcolor: tokenVar("surface.subtle"),
                  color: tokenVar("text.muted"),
                  border: UI_BORDER.subtle,
                  boxShadow: "none",
                  opacity: 1,
                  "& [data-ui-keycap]": {
                    color: tokenVar("text.muted"),
                    bgcolor: tokenVar("surface.inset"),
                    border: UI_BORDER.subtle,
                    boxShadow: "none",
                  },
                },
              }}
            >
              {creating ? "Creating…" : createLabel}
            </Action>
          </Box>
        </DesktopModalFooter>
      }
    >
      <DesktopModalBody>{children}</DesktopModalBody>
    </DesktopModal>
  );
}

/** A section's fill groups its fields. The surrounding pane has no resting
 * outline; the shared focus frame appears only while it owns the keyboard. */
export function CreateFormPane({
  desktop,
  pane,
  label,
  entry,
  entryMode,
  section,
  children,
}: {
  desktop: boolean;
  pane: string;
  label: string;
  entry?: string;
  entryMode?: "input" | "normal";
  section?: string;
  children: ReactNode;
}) {
  return (
    <DesktopOnlyModalPane
      desktop={desktop}
      pane={pane}
      label={label}
      entry={entry}
      entryMode={entryMode}
      flat
      modalWideKeys={pane === "type"}
      sx={{
        p: uiSize(section ? 12 : pane === "type" ? 4 : 6),
        ...(section && {
          display: "flex",
          flexDirection: "column",
          gap: uiSize(8),
          bgcolor: tokenVar("surface.subtle"),
        }),
      }}
    >
      {desktop && section && (
        <Text role="section" as="h3" sx={{ m: 0 }}>
          {section}
        </Text>
      )}
      {children}
    </DesktopOnlyModalPane>
  );
}

export function CreateSessionGrid({
  desktop,
  children,
}: {
  desktop: boolean;
  children: ReactNode;
}) {
  const sx: BoxProps["sx"] = desktop
    ? {
        display: "grid",
        gap: uiSize(12),
        gridTemplateColumns: "minmax(0, 1fr)",
        "@media (min-width: 780px)": {
          gridTemplateColumns: "minmax(0, 1fr) minmax(0, 1fr)",
          alignItems: "start",
        },
      }
    : { display: "flex", flexDirection: "column", gap: 1.5 };
  return (
    <Box data-create-session-grid sx={sx}>
      {children}
    </Box>
  );
}

/** Context is a drill-down modal, not an in-place Select. The removable
 * chips remain sibling controls over (not nested in) its opener. */
export function CreateContextSelectionField({
  open,
  disabled,
  labels,
  onOpen,
  onRemove,
}: {
  open: boolean;
  disabled: boolean;
  labels: { id: string; label: string }[];
  onOpen: () => void;
  onRemove: (id: string) => void;
}) {
  const id = useId();
  return (
    <Box data-cockpit-field sx={{ display: "grid", gap: uiSize(4), minWidth: 0 }}>
      <Box component="label" htmlFor={id} sx={cockpitFieldLabelSx}>
        Context sessions (optional)
      </Box>
      <Box
        sx={{
          position: "relative",
          display: "flex",
          flexWrap: "wrap",
          alignItems: "center",
          gap: uiSize(4),
          minHeight: uiSize(32),
          minWidth: 0,
          boxSizing: "border-box",
          pl: uiSize(8),
          pr: uiSize(28),
          py: uiSize(4),
        }}
      >
        <ButtonBase
          id={id}
          disabled={disabled}
          aria-label="Select sessions"
          aria-haspopup="dialog"
          aria-expanded={open}
          onClick={onOpen}
          sx={{
            ...cockpitInsetControlSx,
            position: "absolute",
            inset: 0,
            justifyContent: "space-between",
            px: uiSize(8),
            fontSize: UI_TYPE.base,
            ...uiFocusControlChromeSx(),
          }}
        >
          {labels.length ? null : <span>Select sessions</span>}
          <Box sx={{ display: "inline-flex", ml: "auto" }}>
            <OpensChevron />
          </Box>
        </ButtonBase>
        {labels.map(({ id, label }) => (
          <Chip
            key={id}
            size="small"
            label={label}
            disabled={disabled}
            onDelete={() => onRemove(id)}
            sx={{
              position: "relative",
              maxWidth: "100%",
              borderRadius: uiSize(UI_RADIUS.inset),
              pointerEvents: "none",
              "& .MuiChip-deleteIcon": { pointerEvents: "auto" },
            }}
          />
        ))}
      </Box>
    </Box>
  );
}
