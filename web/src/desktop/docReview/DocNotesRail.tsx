import { Box, Stack } from "@mui/material";
import { Markdown } from "../../Markdown";
import {
  Action,
  StatusBadge,
  Text,
  UI_RADIUS,
  UI_TYPOGRAPHY_VARIANTS,
  useUiTokens,
  uiSize,
} from "../../ui";
import type { ReviewNote } from "./annotations";
import type { useDocReviewController } from "./useDocReviewController";

type Controller = ReturnType<typeof useDocReviewController>;

function NoteCard({
  c,
  note,
  active,
  select,
}: {
  c: Controller;
  note: ReviewNote & { orphaned?: boolean };
  active: boolean;
  select: () => void;
}) {
  const tokens = useUiTokens();
  return (
    <Box
      onClick={select}
      data-doc-note-current={active || undefined}
      sx={{
        p: uiSize(10),
        display: "flex",
        flexDirection: "column",
        gap: uiSize(6),
        borderRadius: `${UI_RADIUS.control}px`,
        border: `1px solid ${active ? tokens.border.strong : tokens.border.subtle}`,
        bgcolor: tokens.surface.panel,
        boxShadow: active ? tokens.shadow.control : "none",
        overflowWrap: "anywhere",
        cursor: "default",
      }}
    >
      <Stack direction="row" alignItems="center" sx={{ gap: uiSize(6), minWidth: 0 }}>
        <Text role="micro" as="div" tone="muted" truncate sx={{ flex: 1 }}>
          {note.section}
          {note.readingMode !== "en" ? " · Chinese view" : ""}
        </Text>
        {note.resolved && <StatusBadge label="Resolved" glyph="done" size="xs" />}
      </Stack>
      <Box
        sx={{
          ...UI_TYPOGRAPHY_VARIANTS.body,
          color: note.resolved ? tokens.text.muted : tokens.text.primary,
        }}
      >
        <Markdown text={note.comment} />
      </Box>
      {note.orphaned && (
        <>
          <Text role="caption" as="div" tone="warning">
            Orphaned · original passage
          </Text>
          <Box
            component="details"
            sx={{ ...UI_TYPOGRAPHY_VARIANTS.caption, color: tokens.text.secondary }}
          >
            <Box component="summary" sx={{ cursor: "pointer", color: tokens.text.muted }}>
              Canonical quote
            </Box>
            <Markdown text={note.quote} />
          </Box>
        </>
      )}
      {c.canAnnotate && (
        // The keys act on the current note only, so only it draws them.
        <Stack direction="row" justifyContent="flex-end" sx={{ gap: uiSize(2), mr: uiSize(-4) }}>
          <Action
            variant="ghost"
            {...(active ? { shortcut: "r" } : {})}
            onClick={() => c.model.resolve(note.id)}
          >
            {note.resolved ? "Reopen" : "Resolve"}
          </Action>
          <Action
            variant="ghost"
            {...(active ? { shortcut: "x" } : {})}
            onClick={() => c.model.remove(note.id)}
          >
            Remove
          </Action>
        </Stack>
      )}
    </Box>
  );
}

export function DocNotesRail({ c }: { c: Controller }) {
  const tokens = useUiTokens();
  if (!c.model.notes.length) return null;
  return (
    <Stack
      aria-label="Review notes"
      sx={{
        width: uiSize(264),
        maxWidth: "42%",
        flexShrink: 0,
        minWidth: 0,
        overflow: "auto",
        gap: uiSize(8),
        p: uiSize(10),
        borderLeft: `1px solid ${tokens.border.subtle}`,
        bgcolor: tokens.surface.subtle,
        "& > *": { flexShrink: 0 },
      }}
    >
      {c.model.notes.map((note, i) => (
        <NoteCard
          key={note.id}
          c={c}
          note={note}
          active={i === c.note}
          select={() => c.selectNote(i)}
        />
      ))}
    </Stack>
  );
}
