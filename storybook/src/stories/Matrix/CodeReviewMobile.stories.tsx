import React, { useState } from "react";
import { Box, Paper, Stack, Typography } from "@mui/material";
import preview from "../../../.storybook/preview";
import {
  ReviewComparisonButton,
  ReviewContextButton,
  ReviewFileSearchBar,
  ReviewModeSwitcher,
  ReviewTabStrip,
} from "@cowboy/web/components";
import type { ReviewMode } from "@cowboy/web/mobile/review/reviewMode";
import type { ReviewTab } from "@cowboy/web/mobile/review/reviewTabs";
import { reviewTabKey } from "@cowboy/web/mobile/review/reviewTabs";
import type { ReviewSearchMode } from "@cowboy/web/mobile/review/ReviewSearchResults";

const INITIAL_TABS: ReviewTab[] = [
  { kind: "diff", path: "web/src/desktop/RunConfigurationDialog.tsx", scope: "staged", pinned: true },
  { kind: "diff", path: "web/src/SessionDestinationTree.tsx", scope: "unstaged", pinned: false },
  { kind: "source", path: "docs/design-primitives.md", pinned: false },
];

function MobileCodeReviewDemo() {
  const [mode, setMode] = useState<ReviewMode>("git");
  const [tabs, setTabs] = useState<ReviewTab[]>(INITIAL_TABS);
  const [activeKey, setActiveKey] = useState<string>(reviewTabKey(INITIAL_TABS[0]!));
  const [query, setQuery] = useState("");
  const [searchMode, setSearchMode] = useState<ReviewSearchMode>("files");
  const [showDocs, setShowDocs] = useState(false);
  const [note, setNote] = useState("Mobile Code Review: Read Above, Operate Below (>=48x48px controls)");

  const activeTab = tabs.find((t) => reviewTabKey(t) === activeKey) ?? tabs[0];

  return (
    <Box
      sx={{
        height: "100%",
        minHeight: "100%",
        display: "flex",
        flexDirection: "column",
        bgcolor: "background.default",
      }}
    >
      {/* Passive reading area above */}
      <Box
        component="main"
        sx={{
          flex: 1,
          overflowY: "auto",
          pt: "calc(var(--apple-safe-area-top, 0px) + 12px)",
          px: 1.5,
          pb: 2,
          display: "flex",
          flexDirection: "column",
          gap: 1.25,
        }}
      >
        <Typography variant="caption" color="primary.main" fontWeight={600}>
          {note}
        </Typography>
        <Paper variant="outlined" sx={{ p: 1.5 }}>
          <Typography variant="subtitle2" fontWeight={700} noWrap>
            {activeTab?.path ?? "No open file"}
          </Typography>
          <Typography variant="caption" color="text.secondary" display="block" sx={{ mb: 1 }}>
            mode: {mode} · search: {searchMode} {query ? `("${query}")` : ""}
          </Typography>
          <Box
            component="pre"
            sx={{
              m: 0,
              p: 1,
              borderRadius: 1,
              bgcolor: "background.default",
              fontFamily: "monospace",
              fontSize: "0.75rem",
              whiteSpace: "pre-wrap",
            }}
          >
{`+ export function RunConfigurationDialogView({
+   open, onClose, options, draftOptions,
+   onEditConfig, onApply, onDiscard,
+ }: RunConfigurationDialogViewProps)`}
          </Box>
        </Paper>
      </Box>

      {/* Bottom Mobile Review Workbench (Matrix efficiency law: tabs + search + comparison + switcher at bottom) */}
      <Box
        component="footer"
        sx={{
          borderTop: 1,
          borderColor: "divider",
          bgcolor: "background.paper",
          px: 1,
          pt: 1,
          pb: "calc(var(--apple-safe-area-bottom, 0px) + var(--apple-keyboard-height, 0px) + 10px)",
          display: "flex",
          flexDirection: "column",
          gap: 1,
        }}
      >
        {/* Real ReviewTabStrip */}
        <ReviewTabStrip
          tabs={tabs}
          activeKey={activeKey}
          onActivate={(tab) => {
            setActiveKey(reviewTabKey(tab));
            setNote(`Switched tab to ${tab.path}`);
          }}
          onClose={(key) => {
            setTabs((prev) => prev.filter((t) => reviewTabKey(t) !== key));
            setNote(`Closed tab ${key}`);
          }}
          onCloseOthers={(key) => {
            setTabs((prev) => prev.filter((t) => t.pinned || reviewTabKey(t) === key));
            setNote("Closed other unpinned tabs");
          }}
          onCloseAll={() => {
            setTabs((prev) => prev.filter((t) => t.pinned));
            setNote("Closed all unpinned tabs");
          }}
          onTogglePin={(key) => {
            setTabs((prev) =>
              prev.map((t) => (reviewTabKey(t) === key ? { ...t, pinned: !t.pinned } : t)),
            );
          }}
        />

        {/* Real ReviewContextButton + ReviewComparisonButton + ReviewModeSwitcher (>=48x48 targets) */}
        <Stack direction="row" spacing={1} alignItems="center" justifyContent="space-between">
          <Box sx={{ flex: 1, minWidth: 0 }}>
            <ReviewContextButton
              label="Repository"
              title="cowboy"
              subtitle="hawk · feat/cowboy-ui-refactor-batch2"
              statusColor="success.main"
              branch="feat/cowboy-ui-refactor-batch2"
              changes={4}
              onOpen={() => setNote("Opened repository & worktree context picker")}
            />
          </Box>
          <ReviewComparisonButton
            label="Uncommitted · HEAD"
            disabled={false}
            onClick={() => setNote("Opened comparison ref picker")}
          />
          <ReviewModeSwitcher
            mode={mode}
            onChange={(next) => {
              setMode(next);
              setNote(`Switched Mobile Review mode to ${next}`);
            }}
          />
        </Stack>

        {/* Real bottom ReviewFileSearchBar */}
        <ReviewFileSearchBar
          query={query}
          mode={searchMode}
          searching={false}
          disabled={false}
          keyboardReserve="0px"
          showDocuments={showDocs}
          onQuery={setQuery}
          onKeyDown={() => {}}
          onMode={() => setSearchMode((m) => (m === "files" ? "text" : "files"))}
          onDocuments={() => setShowDocs((v) => !v)}
        />
      </Box>
    </Box>
  );
}

const meta = preview.meta({
  title: "Matrix/Review/Mobile Code Review",
  parameters: { layout: "fullscreen" },
});

export const Default = meta.story({
  name: "Default",
  parameters: {
    appleDevice: {
      defaults: {
        device: "iphone18Pro",
        orientation: "portrait",
        chrome: true,
        keyboard: false,
        theme: "dark",
      },
    },
  },
  render: () => <MobileCodeReviewDemo />,
});
