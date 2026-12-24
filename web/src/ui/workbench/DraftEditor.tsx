import "../primitives/sharedEditorThemes";
import { Box, InputBase } from "@mui/material";
import {
  CodeRounded,
  ContentCopyOutlined,
  EditNoteOutlined,
  FileDownloadOutlined,
  HistoryOutlined,
  MoreHorizRounded,
  TitleOutlined,
  WidthWideOutlined,
} from "@mui/icons-material";
import { markdown } from "@codemirror/lang-markdown";
import CodeMirror from "@uiw/react-codemirror";
import { Prec, type Extension } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { Fragment, useMemo, useRef, useState, type ReactNode } from "react";
import { UI_FONT_FAMILY, uiSize, UI_TYPE, UI_WEIGHT } from "../tokens/designTokens";
import { Text } from "../primitives/layout";
import { useUiTokens } from "../primitives/useUiTokens";
import { ChoiceMenu } from "./ChoiceMenu";
import { ChromeAction } from "./ChromeAction";

export interface DraftProperty {
  readonly key: string;
  readonly value: string;
  readonly icon?: ReactNode | undefined;
}

export interface DraftEditorProps {
  /** Live-preview extensions supplied by the host; defaults to plain Markdown. */
  editorExtensions?: (() => Extension[]) | undefined;
  /** Host theme extension for the current source/live-preview mode. */
  editorTheme?: ((source: boolean) => Extension) | undefined;
  title: string;
  onTitleChange: (title: string) => void;
  body: string;
  onBodyChange: (body: string) => void;
  /** View-header path, e.g. `["Garden"]` (the title is appended). */
  breadcrumb?: readonly string[] | undefined;
  /** Obsidian-style properties shown under the title. */
  properties?: readonly DraftProperty[] | undefined;
  /** Quiet status, e.g. `Saved`. */
  status?: string | undefined;
  onCopyToSession?: (() => void) | undefined;
  onHistory?: (() => void) | undefined;
  onExport?: (() => void) | undefined;
}

type DocAction = "title" | "copy" | "history" | "export" | "width";

/**
 * Draft document (FOCUS.md "Draft document"), modelled on Obsidian and drawn
 * in Matrix's language:
 * - a quiet view header: breadcrumb on the left; on the right the Source /
 *   Live preview toggle (`␣UE`) and the `⋯` document menu (`␣M`: title `R`,
 *   copy to a session `Y`, history `H`, export `E`, width `W`);
 * - a frameless centred column: inline title as the first line, then a
 *   compact Properties block, then the body in CM6 live preview;
 * - no toolbar or bottom bar: a faint status line floats bottom-right.
 */
export function DraftEditor({
  editorExtensions,
  editorTheme,
  title,
  onTitleChange,
  body,
  onBodyChange,
  breadcrumb = [],
  properties = [],
  status = "Saved",
  onCopyToSession,
  onHistory,
  onExport,
}: DraftEditorProps): React.JSX.Element {
  const tokens = useUiTokens();
  const titleRef = useRef<HTMLInputElement | null>(null);
  const [wide, setWide] = useState(false);
  const [source, setSource] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);

  const extensions = useMemo(
    () => [
      ...(source ? [markdown()] : (editorExtensions?.() ?? [markdown()])),
      editorTheme?.(source) ?? [],
      EditorView.lineWrapping,
      // Earlier CM extensions win; this theme must beat `cmTheme`.
      Prec.highest(
        EditorView.theme({
          "&": { backgroundColor: "transparent", fontSize: source ? UI_TYPE.base : UI_TYPE.lg },
          // cmTheme pins `.cm-content`/`.cm-scroller` to 1rem; the draft body
          // follows the type scale instead.
          "& .cm-scroller, & .cm-content": { fontSize: "inherit" },
          ".cm-content": { padding: "0", lineHeight: "1.6", caretColor: tokens.accent.fg },
          ".cm-line": { padding: "0" },
          "&.cm-focused": { outline: "none" },
          ".cm-scroller": {
            overflow: "visible",
            fontFamily: source ? UI_FONT_FAMILY.mono : "inherit",
          },
        }),
      ),
    ],
    [source, editorExtensions, editorTheme, tokens.accent.fg],
  );
  const words = body.trim() ? body.trim().split(/\s+/).length : 0;

  const run = (action: DocAction) => {
    if (action === "title") requestAnimationFrame(() => titleRef.current?.focus());
    else if (action === "copy") onCopyToSession?.();
    else if (action === "history") onHistory?.();
    else if (action === "export") onExport?.();
    else setWide((v) => !v);
  };

  return (
    <Box
      data-ui-draft-editor=""
      sx={{
        position: "relative",
        display: "flex",
        flexDirection: "column",
        height: "100%",
        minHeight: 0,
      }}
    >
      {/* View header: breadcrumb · mode · ⋯ — quiet, no bar chrome. */}
      <DraftHeader
        {...{ breadcrumb, title, source, setSource, wide, run, menuOpen, setMenuOpen }}
      />

      <Box sx={{ flex: 1, minHeight: 0, overflowY: "auto" }}>
        <Box
          sx={{
            maxWidth: wide ? uiSize(1040) : uiSize(700),
            mx: "auto",
            px: uiSize(40),
            pt: uiSize(20),
            pb: uiSize(96),
          }}
        >
          <InputBase
            inputRef={titleRef}
            value={title}
            onChange={(e) => onTitleChange(e.target.value)}
            placeholder="Untitled"
            fullWidth
            inputProps={{ "aria-label": "Draft title" }}
            sx={{
              fontSize: UI_TYPE.display,
              fontWeight: UI_WEIGHT.heading,
              letterSpacing: "-0.015em",
              lineHeight: 1.2,
              color: tokens.text.primary,
              "& input::placeholder": { color: tokens.text.muted, opacity: 1 },
            }}
          />

          <DraftProperties properties={properties} tokens={tokens} />

          <CodeMirror
            value={body}
            onChange={onBodyChange}
            extensions={extensions}
            basicSetup={{
              lineNumbers: false,
              foldGutter: false,
              highlightActiveLine: false,
              highlightActiveLineGutter: false,
            }}
            theme="none"
            aria-label="Draft body"
          />
        </Box>
      </Box>

      {/* Status (Obsidian status bar): faint text, bottom-right, no bar. */}
      <Text
        role="micro"
        tone="muted"
        sx={{
          position: "absolute",
          right: uiSize(14),
          bottom: uiSize(8),
          fontVariantNumeric: "tabular-nums",
          pointerEvents: "none",
        }}
      >
        {`${status} · ${String(words)} words · ${String(body.length)} chars`}
      </Text>
    </Box>
  );
}

function DraftProperties({
  properties,
  tokens,
}: {
  properties: readonly DraftProperty[];
  tokens: ReturnType<typeof useUiTokens>;
}) {
  return (
    <>
      {properties.length > 0 ? (
        // Properties (Obsidian): compact rows of icon · muted key · value.
        <Box
          role="table"
          aria-label="Properties"
          sx={{
            mt: uiSize(12),
            mb: uiSize(22),
            pb: uiSize(14),
            borderBottom: `1px solid ${tokens.border.subtle}`,
          }}
        >
          {properties.map((p) => (
            <Box
              key={p.key}
              role="row"
              sx={{
                display: "grid",
                gridTemplateColumns: `${uiSize(20)} ${uiSize(104)} 1fr`,
                alignItems: "center",
                minHeight: uiSize(26),
                color: tokens.text.muted,
                "& svg": { fontSize: uiSize(12.5) },
              }}
            >
              <Box sx={{ display: "inline-flex" }}>{p.icon}</Box>
              <Text role="micro" tone="muted">
                {p.key}
              </Text>
              <Text role="caption" tone="secondary" truncate>
                {p.value}
              </Text>
            </Box>
          ))}
        </Box>
      ) : (
        <Box sx={{ height: uiSize(18) }} />
      )}
    </>
  );
}

function DraftHeader({
  breadcrumb,
  title,
  source,
  setSource,
  wide,
  run,
  menuOpen,
  setMenuOpen,
}: {
  breadcrumb: readonly string[];
  title: string;
  source: boolean;
  setSource: React.Dispatch<React.SetStateAction<boolean>>;
  wide: boolean;
  run: (action: DocAction) => void;
  menuOpen: boolean;
  setMenuOpen: (open: boolean) => void;
}) {
  return (
    <Box
      sx={{
        display: "flex",
        alignItems: "center",
        gap: uiSize(6),
        height: uiSize(36),
        px: uiSize(12),
        flexShrink: 0,
      }}
    >
      <Box
        sx={{
          flex: 1,
          minWidth: 0,
          display: "flex",
          alignItems: "center",
          gap: uiSize(6),
          overflow: "hidden",
        }}
      >
        {[...breadcrumb, title || "Untitled"].map((part, i, all) => (
          <Fragment key={`${part}-${String(i)}`}>
            {i > 0 ? (
              <Text role="micro" tone="muted">
                ›
              </Text>
            ) : null}
            <Text
              role="micro"
              tone={i === all.length - 1 ? "secondary" : "muted"}
              weight={i === all.length - 1 ? UI_WEIGHT.strong : UI_WEIGHT.medium}
              truncate
            >
              {part}
            </Text>
          </Fragment>
        ))}
      </Box>
      <ChromeAction
        label={source ? "Source mode — switch to live preview" : "Live preview — switch to source"}
        icon={source ? <CodeRounded /> : <EditNoteOutlined />}
        shortcut="␣UE"
        active={source}
        onClick={() => setSource((v) => !v)}
      />
      <ChoiceMenu<DocAction>
        label="Document"
        chord="␣M"
        triggerIcon={<MoreHorizRounded sx={{ fontSize: uiSize(15) }} />}
        options={[
          {
            id: "title",
            title: "Edit title",
            key: "R",
            icon: <TitleOutlined sx={{ fontSize: uiSize(15) }} />,
          },
          {
            id: "copy",
            title: "Copy to a session's Drafts",
            key: "Y",
            detail: "Source kept",
            icon: <ContentCopyOutlined sx={{ fontSize: uiSize(15) }} />,
          },
          {
            id: "history",
            title: "Recovery history",
            key: "H",
            icon: <HistoryOutlined sx={{ fontSize: uiSize(15) }} />,
          },
          {
            id: "export",
            title: "Export Markdown",
            key: "E",
            icon: <FileDownloadOutlined sx={{ fontSize: uiSize(15) }} />,
          },
          {
            id: "width",
            title: wide ? "Readable width" : "Full width",
            key: "W",

            icon: <WidthWideOutlined sx={{ fontSize: uiSize(15) }} />,
          },
        ]}
        onChange={run}
        open={menuOpen}
        onOpenChange={setMenuOpen}
      />
    </Box>
  );
}
