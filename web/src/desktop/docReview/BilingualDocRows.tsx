import { resolveReviewLink } from "../../mobile/review/reviewLinkTarget";
import { useMemo } from "react";
import { Box, Stack } from "@mui/material";
import { Markdown } from "../../Markdown";
import { Notice, useUiTokens } from "../../ui";
import { BilingualTable } from "./BilingualTable";
import { CanonicalBlock, TranslatedCell, type BlockRenderContext } from "./BlockMarkdown";
import type { useDocReviewController } from "./useDocReviewController";
import { blockId, blockTranslation } from "./translationModel";
import type { DocumentBlock } from "./blockSegmenter";
import type { ReadingMode } from "./annotations";

type ReviewController = ReturnType<typeof useDocReviewController>;
type Controller = Pick<
  ReviewController,
  "viewport" | "translation" | "parsed" | "blocks" | "reviewed" | "current" | "move"
> & {
  reading: Pick<ReviewController["reading"], "mode">;
};
/** Space above a block, in the reader's own em: sections separate, a heading
 * stays with its text, and consecutive items read as one list. */
export function blockGap(
  block: Pick<DocumentBlock, "kind" | "enMarkdown">,
  previous: Pick<DocumentBlock, "kind"> | undefined,
): string {
  if (!previous) return "0";
  if (block.kind === "heading") {
    const level = /^ {0,3}(#{1,6})/.exec(block.enMarkdown)?.[1]?.length ?? 2;
    return level <= 2 ? "1.7em" : "1.1em";
  }
  if (previous.kind === "heading") return "0.3em";
  if (block.kind === "listItem" && previous.kind === "listItem") return "0";
  if (block.kind === "thematicBreak" || previous.kind === "thematicBreak") return "1em";
  return "0.45em";
}

function DocBlock({
  block,
  c,
  context,
  mode,
}: {
  block: DocumentBlock;
  c: Controller;
  context: BlockRenderContext;
  mode: ReadingMode;
}) {
  if (block.table)
    return (
      <BilingualTable
        block={block}
        mode={mode}
        wide={c.viewport.wide}
        results={c.translation.results}
        context={context}
        retry={() => c.translation.retry(block.index)}
      />
    );
  if (!block.translatable || mode === "en")
    return <CanonicalBlock block={block} context={context} />;
  const translated = (
    <TranslatedCell
      enMarkdown={block.enMarkdown}
      state={blockTranslation(c.translation.results, blockId(block.index))}
      context={context}
      retry={() => c.translation.retry(block.index)}
      englishVisible={mode === "bilingual"}
    />
  );
  return (
    <Box
      data-doc-pair
      sx={{
        display: "grid",
        gridTemplateColumns:
          mode === "bilingual" && c.viewport.wide
            ? "minmax(0, 1fr) minmax(0, 1fr)"
            : "minmax(0, 1fr)",
        columnGap: "2.4em",
        rowGap: "0.4em",
        minWidth: 0,
      }}
    >
      {mode === "bilingual" && (
        <Box lang="en" sx={{ minWidth: 0 }}>
          <CanonicalBlock block={block} context={context} />
        </Box>
      )}
      <Box
        lang="zh-CN"
        sx={{
          minWidth: 0,
          // Interleaved, the fill says which line is the translation; side by
          // side, the column already does.
          ...(mode === "bilingual" && !c.viewport.wide
            ? { bgcolor: "action.hover", borderRadius: 1, px: "0.7em", py: "0.4em" }
            : {}),
        }}
      >
        {translated}
      </Box>
    </Box>
  );
}

export function BilingualDocRows({
  c,
  path,
  openPath,
}: {
  c: Controller;
  /** The file in the workspace, which its relative links start from. */
  path?: string;
  openPath?: (path: string) => void;
}) {
  const tokens = useUiTokens();
  const definitions = c.parsed?.document?.definitions;
  const paused = c.translation.degradedReason !== null;
  const context = useMemo<BlockRenderContext>(
    () => ({
      definitions: definitions ?? [],
      paused,
      onLinkClick: (href) => {
        const footnote = /^#doc-footnote-(\d+)$/.exec(href);
        if (footnote) {
          c.viewport.rowRefs.current[Number(footnote[1])]?.scrollIntoView({ block: "nearest" });
          return true;
        }
        const target = path && openPath ? resolveReviewLink(path, href) : undefined;
        if (target?.kind !== "file") return false;
        openPath?.(target.path);
        return true;
      },
      ...(openPath ? { openPath } : {}),
    }),
    [definitions, openPath, path, paused, c.viewport.rowRefs],
  );
  const mode = c.translation.englishOnly ? "en" : c.reading.mode;
  if (!c.parsed?.document)
    return (
      <>
        {c.parsed?.error && (
          <Notice tone="warning">
            Block indexing unavailable; showing English. {c.parsed.error}
          </Notice>
        )}
        <Markdown text={c.reviewed.text} />
      </>
    );
  return (
    <Stack ref={c.viewport.contentRef} sx={{ minWidth: 0 }}>
      {c.blocks.map((block, i) => (
        <Box
          key={`${block.blockHash}:${block.occurrence}`}
          data-doc-block-index={block.index}
          data-doc-block-kind={block.kind}
          data-doc-current={block.index === c.current ? "true" : undefined}
          id={block.kind === "definition" ? `doc-footnote-${block.index}` : undefined}
          ref={(el) => {
            c.viewport.rowRefs.current[block.index] = el as HTMLElement | null;
          }}
          onClick={() => c.move(block.index, false)}
          sx={{
            // The cursor's fill extends past the text, so selecting a block
            // never shifts the page's left edge.
            px: "0.7em",
            mx: "-0.7em",
            py: "0.25em",
            mt: blockGap(block, c.blocks[i - 1]),
            scrollMarginBlock: "1.6em",
            borderRadius: 1,
            minWidth: 0,
            overflowWrap: "anywhere",
            bgcolor: block.index === c.current ? tokens.surface.subtle : undefined,
          }}
        >
          <DocBlock block={block} c={c} context={context} mode={mode} />
        </Box>
      ))}
    </Stack>
  );
}
