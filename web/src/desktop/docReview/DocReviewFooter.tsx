import { Box, Stack, TextField } from "@mui/material";
import { Action, Keycap, Text, UI_TYPE, useUiTokens, uiSize } from "../../ui";
import { shortcutKey } from "../commands/imeShortcut";
import { desktopCompositionActive } from "../commands/keyIntent";
import type { useDocReviewController } from "./useDocReviewController";

type Controller = ReturnType<typeof useDocReviewController>;

const MOTIONS = [
  { keys: ["j", "k"], label: "block" },
  { keys: ["[[", "]]"], label: "heading" },
  { keys: ["gg", "G"], label: "ends" },
  { keys: ["n", "N"], label: "notes" },
] as const;

function MotionLegend({ notes }: { notes: boolean }) {
  return (
    <Stack
      direction="row"
      alignItems="center"
      sx={{
        gap: uiSize(12),
        ml: uiSize(4),
        "@container (max-width: 76rem)": { display: "none" },
      }}
    >
      {MOTIONS.filter((motion) => notes || motion.label !== "notes").map((motion) => (
        <Stack key={motion.label} direction="row" alignItems="center" sx={{ gap: uiSize(3) }}>
          {motion.keys.map((keys) => (
            <Keycap key={keys} keys={keys} size="xs" />
          ))}
          <Text role="caption" tone="muted" sx={{ ml: uiSize(2) }}>
            {motion.label}
          </Text>
        </Stack>
      ))}
    </Stack>
  );
}

function CommentEditor({
  c,
  comment,
  close,
  save,
}: {
  c: Controller;
  comment: NonNullable<Controller["comment"]>;
  close: () => void;
  save: () => void;
}) {
  return (
    <Stack sx={{ gap: uiSize(6), px: uiSize(12), pt: uiSize(10) }}>
      <Text role="caption" as="div" tone="muted" truncate>
        Comment on “{comment.block.enMarkdown.replace(/^#+\s*/, "").replace(/\s+/g, " ").slice(0, 200)}”
      </Text>
      <TextField
        autoFocus
        multiline
        fullWidth
        size="small"
        minRows={2}
        maxRows={8}
        disabled={!c.canAnnotate}
        placeholder="What should change here?"
        slotProps={{ htmlInput: { "aria-label": "Comment" } }}
        value={comment.text}
        onChange={(e) =>
          c.setComment((draft) => (draft ? { ...draft, text: e.target.value } : null))
        }
        onKeyDown={(e) => {
          const key = shortcutKey(e.nativeEvent);
          if (key === null) return;
          if (key === "Escape" && !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey) {
            e.preventDefault();
            e.stopPropagation();
            close();
          } else if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && key === "Enter") {
            e.preventDefault();
            e.stopPropagation();
            save();
          }
        }}
        sx={{
          "& .MuiInputBase-root": {
            fontSize: UI_TYPE.base,
            lineHeight: 1.5,
            px: uiSize(10),
            py: uiSize(8),
          },
        }}
      />
      <Stack direction="row" justifyContent="flex-end" sx={{ gap: uiSize(6) }}>
        <Action variant="ghost" shortcut="Esc" onClick={close}>
          Cancel
        </Action>
        <Action
          variant="primary"
          shortcut="⌘↵"
          disabled={!c.canAnnotate || !comment.text.trim()}
          onClick={save}
        >
          Add comment
        </Action>
      </Stack>
    </Stack>
  );
}

export function DocReviewFooter({ c, focusReader }: { c: Controller; focusReader: () => void }) {
  const tokens = useUiTokens();
  const close = () => {
    if (desktopCompositionActive()) return;
    c.setComment(null);
    focusReader();
  };
  const save = () => {
    if (desktopCompositionActive()) return;
    c.save();
    focusReader();
  };
  const hasNotes = Boolean(c.compiled);
  return (
    <Box
      sx={{
        flexShrink: 0,
        containerType: "inline-size",
        borderTop: `1px solid ${tokens.border.subtle}`,
      }}
    >
      {c.comment && <CommentEditor c={c} comment={c.comment} close={close} save={save} />}
      <Stack
        direction="row"
        alignItems="center"
        flexWrap="wrap"
        sx={{ gap: uiSize(6), px: uiSize(12), py: uiSize(8) }}
      >
        <Action
          shortcut="c"
          disabled={!c.canAnnotate || !c.blocks.length || c.comment !== null}
          onClick={c.startComment}
        >
          Comment
        </Action>
        <MotionLegend notes={c.model.notes.length > 0} />
        <Box sx={{ flex: "1 1 0", minWidth: 0, textAlign: "right" }}>
          {c.reason && (
            <Text role="caption" tone="muted">
              {c.reason}
            </Text>
          )}
        </Box>
        {hasNotes && (
          <>
            <Action variant="ghost" shortcut="␣Y" onClick={() => c.target.copy(c.compiled)}>
              Copy notes
            </Action>
            <Action
              variant="primary"
              shortcut="s"
              disabled={!c.canStageNotes}
              onClick={c.stageNotes}
            >
              Stage notes
            </Action>
          </>
        )}
        <Action shortcut="a" disabled={!c.canApprove} onClick={c.approve}>
          Approve
        </Action>
        {c.supportsQuickApprove && (
          <Action
            // Open feedback makes sending it the main step, not approving.
            variant={hasNotes ? "secondary" : "primary"}
            shortcut="A"
            disabled={!c.canQuickApprove}
            onClick={c.openQuickApproval}
          >
            Approve &amp; send
          </Action>
        )}
      </Stack>
    </Box>
  );
}
