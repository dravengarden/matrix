import React, { useState } from "react";
import { Box } from "@mui/material";
import {
  AutoAwesomeOutlined,
  CheckOutlined,
  CodeOutlined,
  DescriptionOutlined,
  FolderOutlined,
  PlayArrowOutlined,
  SearchOutlined,
  StorageOutlined,
  TerminalOutlined,
  TuneOutlined,
} from "@mui/icons-material";
import preview from "../../../.construct/preview";
import {
  Action,
  AnnotationCard,
  ChromeBar,
  Collection,
  CommandMenu,
  Decision,
  Divider,
  Field,
  FocusFrame,
  FuzzyPicker,
  Keycap,
  LoadingMark,
  Notice,
  Overlay,
  PaneHeader,
  Progress,
  QuotaStrip,
  ReviewTray,
  Row,
  RunConfigStrip,
  Stack,
  StatusBadge,
  StatusDot,
  StatusSegment,
  Surface,
  TabStrip,
  Tag,
  Text,
  UI_RADIUS,
  useUiTokens,
  type FuzzyPickerItem,
  type QuotaAccountReading,
  type RunConfigSummaryItem,
} from "@cowboy/web/ui";

const DEMO_RUN_CONFIG: readonly RunConfigSummaryItem[] = [
  { id: "access", label: "Access", value: "Full access", tone: "warning" },
  { id: "model", label: "Model", value: "6.2 Sol" },
  { id: "effort", label: "Effort", value: "Max" },
  { id: "collab", label: "Mode", value: "Default" },
  { id: "fast", label: "Fast", value: "Fast off" },
  { id: "suggestions", label: "Suggestions", value: "Suggestions on" },
];

const DEMO_QUOTAS: readonly QuotaAccountReading[] = [
  {
    id: "husky",
    accountName: "Husky",
    groups: [
      { label: "Gemini", windows: [{ windowLabel: "5h", remaining: 74, resetIn: "53m" }, { windowLabel: "W", remaining: 23, resetIn: "5d3h" }] },
      { label: "Claude/GPT", windows: [{ windowLabel: "5h", remaining: 100 }, { windowLabel: "W", remaining: 100 }] },
    ],
  },
  { id: "lark", accountName: "Lark", summary: { windowLabel: "Weekly", remaining: 90, resetIn: "5d7h" } },
  { id: "pika", accountName: "Pika", summary: { windowLabel: "Weekly", remaining: 99, resetIn: "6d23h" } },
];

const DEMO_NOW = Date.UTC(2026, 11, 3, 7, 55, 0);

const DEMO_PICKER_ITEMS: readonly FuzzyPickerItem[] = [
  { id: "ws-main", scope: "sessions", category: "Sessions", title: "cowboy-ui-redesign", subtitle: "columbus · OVH → Hawk · Husky", lastUsedAt: DEMO_NOW - 60_000, running: true, badge: "2 side", badgeTone: "accent", previewBody: "Frameless Prompt + Plan/Queue/Draft + QuotaStrip." },
  { id: "plan", scope: "docs", category: "Docs", title: "spec.md · Draft v2", subtitle: "specs/changes/chg-a1b2c3-cockpit-v4", lastUsedAt: DEMO_NOW - 4 * 60_000, icon: <DescriptionOutlined sx={{ fontSize: "0.95rem" }} />, badge: "v2", badgeTone: "info", previewBody: "Unified Side Session model and L0-L2 primitive hierarchy." },
  { id: "db-prod", scope: "surfaces", category: "Surfaces", title: "D1 · prod (ARMED)", subtitle: "Cloudflare D1 · ovh-prod", lastUsedAt: DEMO_NOW - 9 * 60_000, icon: <StorageOutlined sx={{ fontSize: "0.95rem" }} />, statusTone: "error", badge: "ARMED", badgeTone: "error", previewBody: "SELECT id, provider, state FROM sessions LIMIT 4;" },
  { id: "ws-auth", scope: "sessions", category: "Sessions", title: "cowboy-better-auth", subtitle: "columbus · OVH → Hawk · Lark", lastUsedAt: DEMO_NOW - 28 * 60_000, statusTone: "success", badge: "Ready", badgeTone: "success", previewBody: "Passkey replay-fence verification passing." },
];

const DEMO_ROWS = [
  {
    id: "sess-main",
    title: "cowboy-ui-redesign",
    subtitle: "columbus · OVH → Hawk · Husky",
    tone: "accent" as const,
    running: true,
    badge: "2 side",
  },
  {
    id: "sess-review",
    title: "fix-auth-replay-fence",
    subtitle: "columbus/cowboy · OVH → Hawk · Lark",
    tone: "warning" as const,
    running: false,
    badge: "Approval",
  },
  {
    id: "doc-plan",
    title: "extensible-engine-spec.md",
    subtitle: "Lasso artifact · v2 · 3 comments",
    tone: "info" as const,
    running: false,
    badge: "Plan",
  },
  {
    id: "browser-husky",
    title: "OVH Browser · Husky",
    subtitle: "Remote Chromium · isolated profile",
    tone: "success" as const,
    running: false,
    badge: "Live",
  },
];

function PrimitivesSystemShowcase() {
  const tokens = useUiTokens();
  const [activeRow, setActiveRow] = useState("sess-main");
  const [focusedPane, setFocusedPane] = useState<"left" | "right">("left");
  const [search, setSearch] = useState("");
  const [selectedTags, setSelectedTags] = useState<string[]>(["sessions", "plan"]);
  const [approvalEpoch, setApprovalEpoch] = useState(1);
  const [approvalStatus, setApprovalStatus] = useState<string>("Awaiting decision");
  const [activeTab, setActiveTab] = useState("plan");
  const [overlayPreview, setOverlayPreview] = useState<
    "desktop-workspace" | "desktop-palette" | "mobile-confirm" | "mobile-sheet"
  >("desktop-workspace");

  const toggleTag = (id: string) =>
    setSelectedTags((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));

  return (
    <Box
      sx={{
        p: { xs: "16px", md: "28px" },
        maxWidth: "1180px",
        mx: "auto",
        display: "flex",
        flexDirection: "column",
        gap: "24px",
      }}
    >
      {/* Hero header */}
      <Stack gap="xs">
        <Stack direction="row" gap="sm" align="center" wrap>
          <StatusBadge label="web/src/ui · L0 → L2" tone="accent" mono />
          <StatusBadge label="24 Canonical Primitives" tone="neutral" />
          <StatusBadge label="0 store/api imports" tone="success" dot />
        </Stack>
        <Text role="title" sx={{ fontSize: "1.35rem" }}>
          Matrix Unified Design Primitives System
        </Text>
        <Text role="body" tone="secondary">
          One instrument-grade visual grammar shared across Matrix Core, bundled extensions, and
          Provider surfaces — replacing 8 legacy Row styles, 12+ Badges, 8 Cards, and 7 Overlay
          shells. Switch Light/Dark &amp; Curlseal colorways in the toolbar above.
        </Text>
      </Stack>

      {/* 1. Surface Tonal Ladder & Radius Roles */}
      <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", md: "1fr 1fr" }, gap: "16px" }}>
        <Surface variant="panel" padding="lg">
          <Stack gap="md">
            <Text role="overline" tone="muted">
              1 · Tonal Surface Ladder &amp; 1px Hairlines
            </Text>
            <Box sx={{ display: "grid", gridTemplateColumns: "repeat(4, minmax(0, 1fr))", gap: "8px" }}>
              {(
                [
                  ["canvas", "Canvas", tokens.surface.canvas],
                  ["subtle", "Subtle", tokens.surface.subtle],
                  ["panel", "Panel", tokens.surface.panel],
                  ["elevated", "Elevated", tokens.surface.elevated],
                ] as const
              ).map(([variant, label, hex]) => (
                <Surface key={variant} variant={variant} radius="control" padding="sm">
                  <Stack gap="xs">
                    <Box sx={{ height: "28px" }} />
                    <Text role="caption" weight={640}>{label}</Text>
                    <Text role="mono" tone="muted" sx={{ fontSize: "0.68rem" }}>{hex}</Text>
                  </Stack>
                </Surface>
              ))}
            </Box>
          </Stack>
        </Surface>

        <Surface variant="panel" padding="lg">
          <Stack gap="md">
            <Text role="overline" tone="muted">
              2 · Named Radius Roles (Zero Ad-hoc 12.5px / 20px Drift)
            </Text>
            <Stack direction="row" gap="sm" wrap>
              {(
                [
                  ["flush", UI_RADIUS.flush],
                  ["tail", UI_RADIUS.tail],
                  ["inset", UI_RADIUS.inset],
                  ["control", UI_RADIUS.control],
                  ["panel", UI_RADIUS.panel],
                  ["bubble", UI_RADIUS.bubble],
                  ["island", UI_RADIUS.island],
                  ["sheet", UI_RADIUS.sheet],
                ] as const
              ).map(([name, px]) => (
                <Box
                  key={name}
                  sx={{
                    px: "10px",
                    py: "7px",
                    borderRadius: `${String(px)}px`,
                    bgcolor: tokens.surface.subtle,
                    border: `1px solid ${tokens.border.strong}`,
                    display: "flex",
                    flexDirection: "column",
                    alignItems: "center",
                    gap: "2px",
                    minWidth: "68px",
                  }}
                >
                  <Text role="caption" weight={620}>{name}</Text>
                  <Text role="mono" tone="muted" sx={{ fontSize: "0.66rem" }}>{`${String(px)}px`}</Text>
                </Box>
              ))}
            </Stack>
          </Stack>
        </Surface>
      </Box>

      {/* 2. Row + Collection + Badges + Controls */}
      <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", md: "1.15fr 0.85fr" }, gap: "16px" }}>
        <Surface variant="panel" padding="lg">
          <Stack gap="md">
            <Stack direction="row" justify="space-between" align="center">
              <Text role="overline" tone="muted">
                3 · Canonical Row + Vim Collection (Click or Press j / k / gg / G)
              </Text>
              <Keycap keys="j / k" size="xs" />
            </Stack>
            <Field
              value={search}
              onChange={setSearch}
              placeholder="Filter items…"
              leading={<SearchOutlined sx={{ fontSize: "1rem" }} />}
              shortcut="/"
            />
            <Collection
              ariaLabel="Demo sessions and resources"
              items={DEMO_ROWS.filter((r) =>
                r.title.toLowerCase().includes(search.trim().toLowerCase()),
              )}
              activeId={activeRow}
              onActiveChange={setActiveRow}
              renderItem={(item, { active }) => (
                <Row
                  selected={active}
                  focused={active}
                  leading={
                    item.running ? (
                      <LoadingMark tone="accent" size={14} />
                    ) : (
                      <StatusDot tone={item.tone} size={7} />
                    )
                  }
                  title={item.title}
                  subtitle={item.subtitle}
                  trailing={<StatusBadge label={item.badge} tone={item.tone} size="xs" />}
                  onClick={() => setActiveRow(item.id)}
                />
              )}
            />
            <Divider />
            <Text role="overline" tone="muted">
              Passive Key-Value Rows (Same Grammar, No Fake Cursor)
            </Text>
            <Surface variant="subtle" radius="control">
              <Row kind="kv" divided title="Placement" trailing={<Text role="mono">OVH (Runtime) → Hawk (Exec)</Text>} />
              <Row kind="kv" divided title="Account" trailing={<StatusBadge label="Husky · Pro" tone="accent" size="xs" />} />
              <Row kind="kv" title="Context Window" trailing={<Progress variant="ring" value={42} showPercent />} />
            </Surface>
          </Stack>
        </Surface>

        <Surface variant="panel" padding="lg">
          <Stack gap="md">
            <Text role="overline" tone="muted">
              4 · StatusBadge (Inert) · Tag (Interactive) · Action · Keycap · Progress
            </Text>
            <Stack direction="row" gap="xs" wrap>
              <StatusBadge label="Running" tone="accent" loading />
              <StatusBadge label="Approved" tone="success" dot />
              <StatusBadge label="Needs you" tone="warning" dot />
              <StatusBadge label="Failed" tone="error" dot />
              <StatusBadge label="v2.1 · sha256" tone="info" mono />
              <StatusBadge label="Archived" tone="neutral" />
            </Stack>
            <Stack direction="row" gap="xs" wrap>
              {(["sessions", "plan", "code", "db", "browser"] as const).map((id) => (
                <Tag
                  key={id}
                  label={id}
                  selected={selectedTags.includes(id)}
                  onClick={() => toggleTag(id)}
                />
              ))}
            </Stack>
            <Divider />
            <Stack direction="row" gap="sm" wrap align="center">
              <Action variant="primary" shortcut="⌘↵" icon={<PlayArrowOutlined sx={{ fontSize: "1rem" }} />}>
                Send to Main
              </Action>
              <Action variant="secondary" shortcut="␣V" icon={<CodeOutlined sx={{ fontSize: "1rem" }} />}>
                Review
              </Action>
              <Action variant="subtle" shortcut="␣WZ">Zoom</Action>
              <Action variant="danger">Stop</Action>
              <Action variant="secondary" pending>Syncing</Action>
            </Stack>
            <Stack direction="row" gap="sm" align="center" wrap>
              <Keycap keys="␣P" state="available" />
              <Keycap keys="␣V" state="active" />
              <Keycap keys="⌘⇧P" state="available" />
              <Keycap keys="gt" state="available" />
              <Keycap keys="␣D" state="inactive" />
            </Stack>
            <Divider />
            <Stack gap="sm">
              <Progress label="Claude Opus · 5h window" value={24} showPercent tone="success" />
              <Progress label="Gemini 4 Neon · Weekly" value={76} showPercent />
              <Progress label="Context Window · Auto-compact @ 85%" value={88} showPercent />
            </Stack>
            <Notice tone="info" compact title="Non-shifting connection notice">
              Lives in pane header or floating pill — never pushes the composer down.
            </Notice>
          </Stack>
        </Surface>
      </Box>

      {/* 3. FocusFrame Covering Top Border + TabStrip + ChromeBar */}
      <Surface variant="panel" padding="lg">
        <Stack gap="md">
          <Stack direction="row" justify="space-between" align="center" wrap>
            <Text role="overline" tone="muted">
              5 · Zero-Shift FocusFrame (Encloses Header &amp; Top Border) + Heterogeneous T2 TabStrip
            </Text>
            <Stack direction="row" gap="xs">
              <Action variant={focusedPane === "left" ? "primary" : "secondary"} onClick={() => setFocusedPane("left")}>
                Focus Prompt
              </Action>
              <Action variant={focusedPane === "right" ? "primary" : "secondary"} onClick={() => setFocusedPane("right")}>
                Focus Work Pane
              </Action>
            </Stack>
          </Stack>

          <Surface variant="canvas" radius="control" sx={{ overflow: "hidden" }}>
            <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", md: "300px 1fr" }, minHeight: "170px" }}>
              <FocusFrame
                focused={focusedPane === "left"}
                tinted
                onClick={() => setFocusedPane("left")}
                sx={{ borderRight: `1px solid ${tokens.border.subtle}`, display: "flex", flexDirection: "column" }}
              >
                <PaneHeader
                  title="Prompt · Send to Fork #1"
                  focused={focusedPane === "left"}
                  actions={<Keycap keys="␣P" size="xs" state={focusedPane === "left" ? "active" : "available"} />}
                />
                <Box sx={{ p: "12px" }}>
                  <Text role="body" tone="secondary">
                    Notice the crisp 1px opaque perimeter border encloses the header and top seam
                    with zero layout jump.
                  </Text>
                </Box>
              </FocusFrame>

              <FocusFrame
                focused={focusedPane === "right"}
                onClick={() => setFocusedPane("right")}
                sx={{ display: "flex", flexDirection: "column" }}
              >
                <PaneHeader
                  focused={focusedPane === "right"}
                  title={
                    <TabStrip
                      level="t2"
                      activeId={activeTab}
                      onSelect={setActiveTab}
                      items={[
                        { id: "conv", label: "Conversation", icon: <AutoAwesomeOutlined sx={{ fontSize: "0.95rem" }} />, shortcut: "␣C" },
                        { id: "plan", label: "Plan · decision.md", icon: <DescriptionOutlined sx={{ fontSize: "0.95rem" }} />, badge: "3", badgeTone: "accent", closable: true },
                        { id: "review", label: "Review", icon: <CodeOutlined sx={{ fontSize: "0.95rem" }} />, shortcut: "␣V", badge: "4", badgeTone: "info" },
                        { id: "db", label: "D1 · prod", icon: <StorageOutlined sx={{ fontSize: "0.95rem" }} />, statusTone: "error", closable: true },
                      ]}
                      onAdd={() => setActiveTab("plan")}
                    />
                  }
                />
                <Box sx={{ p: "12px" }}>
                  <Text role="body" tone="secondary">
                    Active T2 surface: <strong>{activeTab}</strong> — click tabs or switch pane
                    focus to inspect the borderless single-seam highlight.
                  </Text>
                </Box>
              </FocusFrame>
            </Box>
            <ChromeBar
              edge="bottom"
              height={28}
              leading={
                <>
                  <StatusSegment label="NORMAL" tone="accent" solid />
                  <StatusSegment label={focusedPane === "left" ? "PROMPT" : "WORK"} />
                  <StatusSegment label="Target: Fork #1" tone="info" />
                </>
              }
              trailing={
                <>
                  <StatusSegment label="LIVE" tone="success" icon={<StatusDot tone="success" size={6} />} />
                  <Keycap keys="⌘⇧P" size="xs" />
                  <Keycap keys="⌘/" size="xs" />
                </>
              }
            />
          </Surface>
        </Stack>
      </Surface>

      {/* 4. Decision (400ms arming) + ReviewTray + AnnotationCard + CommandMenu + Overlay */}
      <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", md: "1fr 1fr" }, gap: "16px" }}>
        <Surface variant="panel" padding="lg">
          <Stack gap="md">
            <Stack direction="row" justify="space-between" align="center">
              <Text role="overline" tone="muted">
                6 · Shell Decision Bar (400ms Arming Guard) &amp; Review Annotations
              </Text>
              <Action
                variant="subtle"
                onClick={() => {
                  setApprovalEpoch((e) => e + 1);
                  setApprovalStatus("Re-arming (400ms)…");
                }}
              >
                Replay 400ms arm
              </Action>
            </Stack>
            <Decision
              requestId={`req-${String(approvalEpoch)}`}
              sourceLabel="Worker · Codex Astra · Hawk"
              summary="nix develop -c bun tools/check-ui-boundaries.ts"
              detail={`Status: ${approvalStatus}`}
              onDeny={() => setApprovalStatus("Denied (one-shot)")}
              onAllowOnce={() => setApprovalStatus("Allowed once (bound to request)")}
            />
            <AnnotationCard
              active
              annotation={{
                id: "c1",
                section: "§2.2 Side Sessions",
                quote: "BTW gets an ephemeral target only when the adapter negotiates isolation.",
                comment: "Default to scratch ephemeral fork today so users get the workflow immediately without waiting on upstream ACP.",
                status: "draft",
              }}
            />
            <Surface variant="canvas" radius="control" sx={{ overflow: "hidden" }}>
              <ReviewTray
                pendingCount={3}
                targetLabel="Main · cowboy-ui-redesign"
                revisionTag="v2 · a8f3c1"
                onSendComments={() => setApprovalStatus("Staged 3 comments to Main")}
                onApprove={() => setApprovalStatus("Approved v2 · a8f3c1")}
              />
            </Surface>
          </Stack>
        </Surface>

        <Surface variant="panel" padding="lg">
          <Stack gap="md">
            <Stack direction="row" justify="space-between" align="center" wrap>
              <Text role="overline" tone="muted">
                7 · CommandMenu &amp; Adaptive Overlay
              </Text>
              <Stack direction="row" gap="xs" wrap>
                {(["desktop-workspace", "desktop-palette", "mobile-confirm", "mobile-sheet"] as const).map((m) => (
                  <Tag key={m} label={m} selected={overlayPreview === m} onClick={() => setOverlayPreview(m)} />
                ))}
              </Stack>
            </Stack>

            {overlayPreview === "desktop-workspace" ? (
              <Overlay
                intent="inspector"
                size="wide"
                surface="desktop"
                title="Session Settings & Calls Inspector"
                subtitle="Desktop workspace modals maximize screen space and support full j/k, h/l, ⌘S, Esc control"
                onClose={() => setApprovalStatus("Dismissed modal via Esc")}
                shortcuts={[
                  { keys: "j/k", label: "Move" },
                  { keys: "h/l", label: "Switch pane" },
                  { keys: "⌘S", label: "Save" },
                  { keys: "Esc", label: "Close" },
                ]}
                footer={
                  <>
                    <Action variant="ghost" shortcut="Esc" onClick={() => setApprovalStatus("Cancelled")}>Cancel</Action>
                    <Action variant="primary" shortcut="⌘S" onClick={() => setApprovalStatus("Saved via ⌘S")}>Save changes</Action>
                  </>
                }
                sx={{ width: "100%", maxWidth: "100%", height: "280px" }}
              >
                <Box sx={{ display: "grid", gridTemplateColumns: "150px 1fr", gap: "10px", flex: 1 }}>
                  <Surface variant="subtle" radius="control" padding="xs">
                    <Row selected focused title="Appearance" trailing={<Keycap keys="1" size="xs" state="active" />} onClick={() => {}} />
                    <Row title="Shortcuts" trailing={<Keycap keys="2" size="xs" />} onClick={() => {}} />
                    <Row title="Active Calls" trailing={<Keycap keys="3" size="xs" />} onClick={() => {}} />
                  </Surface>
                  <Surface variant="subtle" radius="control" padding="sm">
                    <Row kind="kv" divided title="Accent Theme" trailing={<StatusBadge label="Lilac Flow (Default)" tone="accent" size="xs" />} />
                    <Row kind="kv" divided title="Radius Profile" trailing={<Text role="mono">Precision · 0–12px</Text>} />
                    <Row kind="kv" title="Vim Escape" trailing={<Keycap keys="jj" size="xs" />} />
                  </Surface>
                </Box>
              </Overlay>
            ) : overlayPreview === "desktop-palette" ? (
              <CommandMenu
                items={[
                  { id: "plan", group: "Surfaces", title: "Open Spec Review (Vasco change)", subtitle: "specs/changes/chg-a1b2c3-cockpit-v4/spec.md", icon: <DescriptionOutlined sx={{ fontSize: "1rem" }} />, shortcut: "␣WP" },
                  { id: "split", group: "Window", title: "Split Pane Side-by-Side", subtitle: "Open active or picked surface beside current pane", icon: <CodeOutlined sx={{ fontSize: "1rem" }} />, shortcut: "␣WV" },
                  { id: "zen", group: "Window", title: "Toggle Stage Zen Fullscreen", subtitle: "Hide Sidebar, T1 bar, and Status bar", icon: <TerminalOutlined sx={{ fontSize: "1rem" }} />, shortcut: "␣UZ" },
                  { id: "fork", group: "Side Sessions", title: "Open Fork #1 in T2 Tab", subtitle: "Independent draft · Follow writable target", icon: <FolderOutlined sx={{ fontSize: "1rem" }} />, shortcut: "␣WB" },
                ]}
                onRun={(item) => setApprovalStatus(`Executed command: ${item.title}`)}
              />
            ) : overlayPreview === "mobile-confirm" ? (
              <Box sx={{ maxWidth: "360px", mx: "auto", width: "100%" }}>
                <Overlay
                  intent="confirm"
                  surface="mobile"
                  title="Move session to Trash?"
                  subtitle="Retained 30 days with atomic recovery even if the provider plugin is uninstalled."
                  footer={
                    <>
                      <Action variant="secondary" density="touch" fullWidth>Cancel</Action>
                      <Action variant="danger" density="touch" fullWidth>Move to Trash</Action>
                    </>
                  }
                >
                  <Row
                    kind="kv"
                    title="Session"
                    trailing={<Text role="mono">cowboy-ui-redesign</Text>}
                  />
                </Overlay>
              </Box>
            ) : (
              <Box sx={{ maxWidth: "380px", mx: "auto", width: "100%" }}>
                <Overlay
                  intent="inspector"
                  surface="mobile"
                  title="Tab Deck · 3 Lanes"
                  subtitle="Pinned · Live Agent Cursor · Open (MRU 12)"
                  footer={
                    <>
                      <Action variant="ghost" density="touch">Clean up read</Action>
                      <Action variant="primary" density="touch" icon={<CheckOutlined sx={{ fontSize: "1rem" }} />}>
                        Done
                      </Action>
                    </>
                  }
                >
                  <Stack gap="xs">
                    <Row leading={<DescriptionOutlined sx={{ fontSize: "1rem" }} />} title="Plan · decision.md" subtitle="Pinned · 3 comments" trailing={<StatusBadge label="Pinned" tone="accent" size="xs" />} />
                    <Row leading={<CodeOutlined sx={{ fontSize: "1rem" }} />} title="Diff · DesktopWorkspace.tsx" subtitle="Live cursor · updates in place" trailing={<StatusBadge label="Live" tone="info" size="xs" />} />
                    <Row leading={<StorageOutlined sx={{ fontSize: "1rem" }} />} title="D1 · prod" subtitle="Open · read-only" trailing={<StatusBadge label="Open" tone="neutral" size="xs" />} />
                  </Stack>
                </Overlay>
              </Box>
            )}
          </Stack>
        </Surface>
      </Box>

      {/* 5. Always-Visible QuotaStrip (full / compact / pill) + Neovim Global FuzzyPicker */}
      <Surface variant="panel" padding="lg">
        <Stack gap="md">
          <Text role="overline" tone="muted">
            8 · Always-Visible Multi-Account QuotaStrip (TopBar Full · StatusLine Compact · Mobile Pill)
          </Text>
          <Stack direction="row" gap="md" align="center" wrap>
            <QuotaStrip accounts={DEMO_QUOTAS} density="full" shortcut="␣TU" onInspect={() => setApprovalStatus("Opened Usage & Quotas Inspector (␣TU)")} />
            <QuotaStrip accounts={DEMO_QUOTAS} density="compact" shortcut="␣TU" onInspect={() => setApprovalStatus("Opened Usage & Quotas from StatusLine")} />
            <QuotaStrip accounts={DEMO_QUOTAS} density="pill" onInspect={() => setApprovalStatus("Opened Mobile Quota Sheet")} />
          </Stack>
          <Divider />
          <Text role="overline" tone="muted">
            8b · Session RunConfigStrip (Prompt Bar · StatusLine Compact · Mobile Pill → Global Modal ␣TR)
          </Text>
          <Stack gap="sm">
            <RunConfigStrip
              items={DEMO_RUN_CONFIG}
              density="bar"
              icon={<TuneOutlined sx={{ fontSize: "0.95rem" }} />}
              shortcut="␣TR"
              onOpen={() => setApprovalStatus("Opened Global Run Configuration Modal (␣TR)")}
            />
            <Stack direction="row" gap="md" align="center" wrap>
              <RunConfigStrip
                items={DEMO_RUN_CONFIG}
                density="compact"
                icon={<TuneOutlined sx={{ fontSize: "0.85rem" }} />}
                shortcut="␣TR"
                onOpen={() => setApprovalStatus("Opened Run Configuration from StatusLine")}
              />
              <RunConfigStrip
                items={DEMO_RUN_CONFIG}
                density="pill"
                onOpen={() => setApprovalStatus("Opened Mobile Run Configuration Sheet")}
              />
            </Stack>
          </Stack>
        </Stack>
      </Surface>

      <Surface variant="panel" padding="lg">
        <Stack gap="md">
          <Text role="overline" tone="muted">
            9 · Neovim Telescope-Style Global FuzzyPicker (Empty = MRU Recent · Typing = Fuzzy Similarity + Preview)
          </Text>
          <FuzzyPicker
            items={DEMO_PICKER_ITEMS}
            now={DEMO_NOW}
            onSelect={(item) => setApprovalStatus(`FuzzyPicker opened: ${item.title}`)}
            onSelectSplit={(item) => setApprovalStatus(`FuzzyPicker split: ${item.title}`)}
            onInspectItem={(item) => setApprovalStatus(`FuzzyPicker settings: ${item.title}`)}
            onClose={() => setApprovalStatus("FuzzyPicker dismissed via Esc")}
            sx={{ width: "100%", height: "420px" }}
          />
        </Stack>
      </Surface>
    </Box>
  );
}

const meta = preview.meta({
  title: "Foundations/UI Primitives System",
  component: PrimitivesSystemShowcase,
});

export const Overview = meta.story({});
