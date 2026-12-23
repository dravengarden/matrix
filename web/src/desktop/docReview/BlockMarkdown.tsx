import { memo, useMemo, useState } from "react";
import { Box, Chip, Skeleton, Stack } from "@mui/material";
import { Markdown } from "../../Markdown";
import { Action, StatusBadge, UI_FONT_FAMILY, uiSize } from "../../ui";
import { hasProse, type DocumentBlock, type DocumentDefinition } from "./blockSegmenter";
import { markdownWithDefinitions, verificationAnchors } from "./blockReferences";
import { type TranslationState, translationFailureReason } from "./translationModel";

export interface BlockRenderContext {
  definitions: readonly DocumentDefinition[];
  onLinkClick: (href: string, event: React.MouseEvent) => boolean;
  openPath?: (path: string) => void;
  /** The route is degraded: untranslated text is not on its way. */
  paused?: boolean;
}

export const BlockMarkdown = memo(function BlockMarkdown({
  text,
  context,
}: {
  text: string;
  context: BlockRenderContext;
}) {
  const markdown = useMemo(
    () => markdownWithDefinitions(text, context.definitions),
    [text, context.definitions],
  );
  return <Markdown text={markdown} onLinkClick={context.onLinkClick} />;
});

export function CanonicalBlock({
  block,
  context,
}: {
  block: DocumentBlock;
  context: BlockRenderContext;
}) {
  if (
    ["frontmatter", "html", "definition"].includes(block.kind) ||
    (!block.translatable && context.definitions.some((d) => d.index === block.index))
  ) {
    return (
      <Box
        component="pre"
        sx={{
          m: 0,
          px: "1em",
          py: "0.7em",
          borderRadius: 1,
          bgcolor: "action.hover",
          whiteSpace: "pre-wrap",
          overflowWrap: "anywhere",
          fontFamily: UI_FONT_FAMILY.mono,
          fontSize: "0.82em",
          lineHeight: 1.55,
          color: "text.secondary",
        }}
      >
        {block.enMarkdown}
      </Box>
    );
  }
  // Do not append definitions to a fenced or truncated code/math block.
  // Those opaque slices must render from their exact source once.
  if (["code", "math", "thematicBreak"].includes(block.kind))
    return <Markdown text={block.enMarkdown} />;
  const anchors =
    block.translatable || !hasProse(block.enMarkdown) ? verificationAnchors(block.enMarkdown) : [];
  return (
    <>
      <BlockMarkdown text={block.enMarkdown} context={context} />
      {anchors.length > 0 && (
        <Stack
          direction="row"
          flexWrap="wrap"
          aria-label="Declared verification anchors"
          sx={{ gap: "0.4em", mt: "0.35em", pl: "1.6em" }}
        >
          {anchors.map((a, i) => (
            <Chip
              key={i}
              size="small"
              variant="outlined"
              label={`${a.kind}: ${a.identity}`}
              title="Declared verification anchor (not executed by the reader)"
              {...(a.path && context.openPath
                ? { onClick: () => context.openPath?.(a.path!) }
                : {})}
            />
          ))}
        </Stack>
      )}
    </>
  );
}

export function TranslatedCell({
  enMarkdown,
  state,
  context,
  retry,
  englishVisible,
}: {
  enMarkdown: string;
  state: TranslationState;
  context: BlockRenderContext;
  retry: () => void;
  englishVisible: boolean;
}) {
  // Text that failed verification is shown only beside or after its source.
  const [inspectChoice, setInspectEnglish] = useState<boolean>();
  const inspectEnglish = inspectChoice ?? !englishVisible;
  // Alone, the source stays until the checked translation takes its place: a
  // draft that starts short would move everything below it.
  if (state.status === "pending" || (state.status === "draft" && !englishVisible))
    return (
      // The source is readable meanwhile and takes the translation's place, so
      // nothing is added that would move the text when the translation comes.
      <Box aria-label="Translation pending" aria-busy={!context.paused} lang="en">
        {!englishVisible ? (
          <BlockMarkdown text={enMarkdown} context={context} />
        ) : (
          !context.paused && <Skeleton animation="wave" width="62%" />
        )}
      </Box>
    );
  if (state.status === "draft")
    return (
      // Unchecked and possibly cut inside a link or code span, so never Markdown.
      <Box
        // Beside its source, text that changes many times is noise when read aloud.
        aria-hidden
        data-doc-translation-draft
        sx={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere", color: "text.secondary" }}
      >
        {state.translated_md}
      </Box>
    );
  if (state.status === "failed") {
    const reason = translationFailureReason(state);
    return (
      <Stack gap={0.5} alignItems="flex-start">
        {!englishVisible && <BlockMarkdown text={enMarkdown} context={context} />}
        <Action
          variant="ghost"
          shortcut="R"
          onClick={retry}
          dataAttributes={{ "data-doc-translation-failure": state.failure_code ?? "upstream" }}
          sx={{
            color: "text.secondary",
            height: "auto",
            ml: uiSize(-8),
            whiteSpace: "normal",
            textAlign: "left",
          }}
        >
          Translation failed · {reason}
        </Action>
      </Stack>
    );
  }
  return (
    <Stack gap={0.5}>
      <BlockMarkdown
        text={
          inspectEnglish && state.status === "unverified"
            ? enMarkdown
            : state.translated_md || enMarkdown
        }
        context={context}
      />
      {/* Below the text, so a pair keeps one baseline. */}
      {state.status === "updating" && (
        <Box
          component="span"
          title="The source changed; this is the last version's translation"
          sx={{ display: "inline-flex" }}
        >
          <StatusBadge label="Updating" tone="neutral" size="xs" />
        </Box>
      )}
      {state.status === "unverified" && (
        <Stack direction="row" gap={uiSize(4)} alignItems="center" flexWrap="wrap">
          <Box
            component="span"
            title={state.unverified_reason ?? "Preservation could not be verified"}
            sx={{ display: "inline-flex" }}
          >
            <StatusBadge label="Unverified" tone="warning" size="xs" />
          </Box>
          <Action variant="ghost" onClick={() => setInspectEnglish(!inspectEnglish)}>
            {inspectEnglish ? "ZH" : "EN"}
          </Action>
          <Action variant="ghost" shortcut="R" onClick={retry}>
            Retry
          </Action>
        </Stack>
      )}
    </Stack>
  );
}
