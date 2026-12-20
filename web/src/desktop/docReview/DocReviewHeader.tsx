import { Box, Link, Stack } from "@mui/material";
import {
  CompareArrowsOutlined,
  DriveFileMoveOutlined,
  PushPin,
  PushPinOutlined,
  Refresh,
  VerticalSplitOutlined,
} from "@mui/icons-material";
import type { ReactNode } from "react";
import {
  Action,
  ChromeAction,
  ChromeGroup,
  Keycap,
  StatusBadge,
  Text,
  UI_RADIUS,
  useUiTokens,
  uiSize,
} from "../../ui";
import type { DocReviewProps } from "./DesktopDocReview";
import type { useDocReviewController } from "./useDocReviewController";

type Controller = ReturnType<typeof useDocReviewController>;

const READING_MODES = [
  { mode: "en", label: "EN", title: "English" },
  { mode: "bilingual", label: "Bilingual", title: "English and Chinese" },
  { mode: "zh", label: "ZH", title: "Chinese" },
] as const;

function ReadingModeSwitch({ reading }: { reading: Controller["reading"] }) {
  const tokens = useUiTokens();
  return (
    <Box
      role="group"
      aria-label="Reading language"
      title="Reading language · t next · T English / translated"
      sx={{
        display: "inline-flex",
        alignItems: "center",
        flexShrink: 0,
        height: uiSize(24),
        p: "1px",
        gap: "1px",
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.control}px`,
        bgcolor: tokens.surface.panel,
      }}
    >
      {READING_MODES.map(({ mode, label, title }) => (
        <Action
          key={mode}
          active={mode === reading.mode}
          variant="ghost"
          ariaLabel={title}
          onClick={() => reading.choose(mode)}
          sx={{
            height: "100%",
            minHeight: 0,
            px: uiSize(7),
            borderRadius: `${UI_RADIUS.inset}px`,
          }}
        >
          {label}
        </Action>
      ))}
      <Keycap keys="t" size="xs" sx={{ mx: uiSize(3) }} />
    </Box>
  );
}

/** One quiet line of facts. Separators belong to the line, so an absent fact
 * never leaves a dangling dot. */
function MetaLine({ facts }: { facts: readonly { key: string; text: string; title?: string }[] }) {
  return (
    <Text role="caption" as="div" tone="muted" truncate>
      {facts.map((fact, i) => (
        <span key={fact.key} title={fact.title}>
          {i > 0 && <span aria-hidden>{"  ·  "}</span>}
          {fact.text}
        </span>
      ))}
    </Text>
  );
}

function metaFacts(c: Controller, props: DocReviewProps) {
  const provenance =
    c.status === "live"
      ? c.stale
        ? c.reviewed.provenance
        : (props.provenance ?? c.reviewed.provenance)
      : undefined;
  const revision = c.reviewed.revisionLabel ?? c.reviewed.revision;
  const translated = c.reading.mode !== "en" && !c.translation.degradedReason;
  return [
    ...(props.contextLabel ? [{ key: "context", text: props.contextLabel }] : []),
    {
      key: "revision",
      text: revision.length > 24 ? `${revision.slice(0, 24)}…` : revision,
      title: c.reviewed.revision,
    },
    ...(props.originatingSessionStatus
      ? [{ key: "session", text: `Session ${props.originatingSessionStatus}` }]
      : []),
    ...(provenance
      ? [
          {
            key: "provenance",
            text: `${provenance.machine} · ${provenance.branch} @ ${provenance.sha.slice(0, 12)}`,
            title: `${provenance.machine} · ${provenance.branch} @ ${provenance.sha}`,
          },
        ]
      : []),
    ...(translated && c.translation.providerModel
      ? [
          {
            key: "translation",
            text: `${c.translation.providerModel} · ${
              c.translation.allVerified ? "All translations verified" : "Translation on demand"
            }`,
          },
        ]
      : []),
  ];
}

/** Text leaves before any key does when the pane narrows. */
const label = (text: string): ReactNode => <span data-doc-action-label>{text}</span>;

function DocActions({ c, props }: { c: Controller; props: DocReviewProps }) {
  return (
    <ChromeGroup label="Document actions">
      <ChromeAction
        icon={<CompareArrowsOutlined />}
        label="Toggle diff"
        text={label("Diff")}
        shortcut="D"
        active={c.diff}
        disabled={!c.canDiff}
        onClick={c.toggleDiff}
      />
      {c.status === "live" && !c.stale && c.canReload && (
        <ChromeAction
          icon={<Refresh />}
          label="Reload document"
          text={label("Reload")}
          shortcut="gR"
          onClick={c.reload}
        />
      )}
      {c.pin && c.status !== "removed" && (
        <ChromeAction
          icon={props.pinned ? <PushPin /> : <PushPinOutlined />}
          label={props.pinned ? "Unpin document" : "Pin document"}
          text={label(props.pinned ? "Unpin" : "Pin")}
          shortcut="p"
          onClick={c.pin}
        />
      )}
      {c.promote && (
        <ChromeAction
          icon={<DriveFileMoveOutlined />}
          label="Move document in the sidebar"
          text={label("Move")}
          shortcut="M"
          onClick={c.promote}
        />
      )}
      {c.openSession && (
        <ChromeAction
          icon={<VerticalSplitOutlined />}
          label="Open session beside"
          text={label("Open session beside")}
          shortcut="o"
          onClick={c.openSession}
        />
      )}
    </ChromeGroup>
  );
}

export function DocReviewHeader({ c, props }: { c: Controller; props: DocReviewProps }) {
  const tokens = useUiTokens();
  const state = c.reviewed.spec?.derived_state;
  return (
    <Box
      sx={{
        flexShrink: 0,
        containerType: "inline-size",
        borderBottom: `1px solid ${tokens.border.subtle}`,
      }}
    >
      <Stack
        direction="row"
        alignItems="center"
        flexWrap="wrap"
        sx={{
          columnGap: uiSize(10),
          rowGap: uiSize(6),
          px: uiSize(12),
          py: uiSize(7),
          "@container (max-width: 104rem)": { "& [data-doc-action-label]": { display: "none" } },
        }}
      >
        <Box
          title={`${props.docPath} · ${c.reviewed.revision}`}
          sx={{ flex: `1 1 ${uiSize(220)}`, minWidth: 0 }}
        >
          <Stack direction="row" alignItems="center" sx={{ gap: uiSize(6), minWidth: 0 }}>
            <Text role="section" as="div" truncate>
              {c.reviewed.title ?? props.docPath}
            </Text>
            {state && <StatusBadge label={state} size="xs" />}
            {c.reviewed.resourceLabel && (
              <StatusBadge label={c.reviewed.resourceLabel} size="xs" mono />
            )}
            {c.reviewed.externalUrl && (
              <Link
                href={c.reviewed.externalUrl}
                target="_blank"
                rel="noopener noreferrer"
                sx={{ fontSize: "inherit", flexShrink: 0 }}
              >
                <Text role="caption" tone="accent">
                  Open external resource ↗
                </Text>
              </Link>
            )}
          </Stack>
          <MetaLine facts={metaFacts(c, props)} />
        </Box>
        <ReadingModeSwitch reading={c.reading} />
        <DocActions c={c} props={props} />
      </Stack>
    </Box>
  );
}
