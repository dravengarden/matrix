import React, { useMemo, useRef, useState } from "react";
import { Box, Paper, Stack } from "@mui/material";
import preview from "../../../.storybook/preview";
import {
  CallTargetCard,
  CopyBlock,
  DesktopPanel,
  LogDetail,
  ReviewPreferenceRows,
  SessionPolicySummary,
  ShortcutSection,
  ShortcutsFilterBar,
  ToolTranscriptContext,
  type ShortcutRow,
} from "@cowboy/web/components";
import type {
  ProductMe,
  ProductPasskeyServerPolicy,
  ProductSessionServerPolicy,
} from "@cowboy/web/auth/authApi";
import type {
  ReviewPreferences,
  TargetChoice,
  ToolOption,
  ToolPreset,
} from "@cowboy/web/agentTools";
import type { DiagnosticLogDetail } from "@cowboy/web/diagnosticLogs";
import type { RenderItem } from "@cowboy/web/derive";

const SAMPLE_ME = {
  authenticated: true,
  account: "draven",
  user: { id: "u-draven", username: "draven", display_name: "Draven", role: "owner" },
  session: {
    id: "sess-web-1",
    created_at_ms: Date.UTC(2026, 11, 1, 10, 0, 0),
    expires_at_ms: Date.UTC(2026, 11, 8, 10, 0, 0),
    reauth_required_at_ms: Date.UTC(2026, 11, 2, 10, 0, 0),
    recent_auth_at_ms: Date.UTC(2026, 11, 2, 0, 30, 0),
    passkey_verified: true,
    extended_until_ms: Date.UTC(2026, 11, 5, 10, 0, 0),
  },
  passkey_policy: {
    required_for_viewing: true,
    reauth_interval_ms: 86_400_000,
    configured: true,
  },
} as unknown as ProductMe;

const SAMPLE_PASSKEY_POLICY = {
  enabled: true,
  prompt_after_login: true,
  session_refresh_enabled: true,
} as unknown as ProductPasskeyServerPolicy;

const SAMPLE_SESSION_POLICY = {
  activity_sliding_enabled: true,
  idle_timeout_ms: 259_200_000,
  passkey_max_age_ms: 86_400_000,
  passkey_warning_ms: 3_600_000,
  recent_auth_window_ms: 900_000,
  session_max_age_ms: 604_800_000,
  primary_max_age_ms: 2_592_000_000,
  primary_warning_ms: 259_200_000,
} as unknown as ProductSessionServerPolicy;

const TOOL_PRESETS: ToolPreset[] = [
  { id: "sol-max", name: "Sol Max", detail: "gpt-5.4 · high effort", is_default: true, values: { model: "gpt-5.4", effort: "high" } },
  { id: "astra-max", name: "Astra Max", detail: "gpt-5.4-pro · xhigh effort", is_default: false, values: { model: "gpt-5.4-pro", effort: "xhigh" } },
];

const TOOL_OPTIONS: ToolOption[] = [
  {
    id: "effort",
    name: "Reasoning effort",
    choices: [
      { value: "medium", name: "Medium" },
      { value: "high", name: "High" },
      { value: "xhigh", name: "Extra high" },
    ],
  },
];

const SHORTCUT_ROWS: ShortcutRow[] = [
  { keys: ["Alt+K", "S"], title: "Toggle Sessions sidebar", description: "Fold into the 56px folder rail or restore full list" },
  { keys: ["Space", "Space"], title: "Quick switch session", description: "Fuzzy jump across active sessions and drafts" },
  { keys: ["Space", "R"], title: "Open Run Configuration", description: "Inspect and batch-edit model, effort, and approval mode" },
  { keys: ["Mod+/"], title: "Keyboard shortcuts guide", description: "Search every Desktop and Code Review chord" },
];

const SAMPLE_LOG_DETAIL = {
  id: "log-9182",
  kind: "managed_call",
  severity: "warning",
  state: "completed",
  summary: "Review call completed with 2 findings (routine tier)",
  created_at_ms: Date.UTC(2026, 11, 2, 0, 42, 0),
  sections: [
    {
      title: "Execution",
      fields: [
        { label: "Call ID", value: "call-84b7f09a23c1", copyable: true },
        { label: "Machine", value: "hawk · linux x86_64", copyable: false },
        { label: "Provider", value: "codex 0.2.53 · sol-max", copyable: false },
      ],
    },
  ],
  evidence: { verdict: "needs-attention", findings: 2, elapsed_ms: 48_210 },
} as unknown as DiagnosticLogDetail;

const TOOL_CONTEXT_ITEMS: RenderItem[] = [
  {
    key: "ctx-1",
    kind: "thought",
    sections: ["Checking structure ratchet baseline after extracting ToolTranscriptContext from ToolDetailsBrowser."],
  } as unknown as RenderItem,
];

function ToolsSecurityShortcutsDemo() {
  const [allowed, setAllowed] = useState(true);
  const [choice, setChoice] = useState<TargetChoice>({ preset: "sol-max" });
  const [reviewPrefs, setReviewPrefs] = useState<ReviewPreferences>({
    claude: ["high"],
    gpt: ["high"],
  });
  const [query, setQuery] = useState("");
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);

  const filteredShortcuts = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return SHORTCUT_ROWS;
    return SHORTCUT_ROWS.filter(
      (r) =>
        r.title.toLowerCase().includes(q) ||
        (r.description ?? "").toLowerCase().includes(q) ||
        r.keys.join(" ").toLowerCase().includes(q),
    );
  }, [query]);

  return (
    <Stack spacing={2.5} sx={{ p: 3, maxWidth: 980, mx: "auto" }}>
      <DesktopPanel
        label="Real SessionPolicySummary"
        description="Current browser session protection grid and Matrix Service security policy"
      >
        <Box sx={{ px: 1.5, pt: 1 }}>
          <SessionPolicySummary
            me={SAMPLE_ME}
            passkeys={SAMPLE_PASSKEY_POLICY}
            policy={SAMPLE_SESSION_POLICY}
          />
        </Box>
      </DesktopPanel>

      <Stack direction={{ xs: "column", md: "row" }} spacing={2}>
        <Box sx={{ flex: 1, minWidth: 0 }}>
          <DesktopPanel
            label="Real Agent Tools Primitives (CallTargetCard & ReviewPreferenceRows)"
            description="Interactive preset/custom model selector card and review delegation preferences"
          >
            <Stack spacing={1.5} sx={{ px: 1.5, pt: 1 }}>
              <ReviewPreferenceRows
                review={reviewPrefs}
                disabled={false}
                onChange={setReviewPrefs}
              />
              <CallTargetCard
                agent="codex"
                presets={TOOL_PRESETS}
                options={TOOL_OPTIONS}
                allowed={allowed}
                choice={choice}
                disabled={false}
                onAllowed={setAllowed}
                onChoice={setChoice}
              />
            </Stack>
          </DesktopPanel>
        </Box>

        <Box sx={{ flex: 1, minWidth: 0 }}>
          <DesktopPanel
            label="Real Desktop Shortcuts Catalog (ShortcutsFilterBar & ShortcutSection)"
            description="Instant-filtered keyboard shortcut guide with KeySequence keycaps"
          >
            <Stack spacing={1.25} sx={{ pb: 1 }}>
              <ShortcutsFilterBar inputRef={inputRef} query={query} onChange={setQuery} />
              <Box sx={{ px: 1.5 }}>
                <ShortcutSection title="Navigation & Commands" rows={filteredShortcuts} active />
              </Box>
            </Stack>
          </DesktopPanel>
        </Box>
      </Stack>

      <Stack direction={{ xs: "column", md: "row" }} spacing={2}>
        <Box sx={{ flex: 1, minWidth: 0 }}>
          <DesktopPanel
            label="Real Setup CopyBlock & ToolTranscriptContext"
            description="Secret-masked copyable enrollment command block and collapsible tool transcript context"
          >
            <Stack spacing={1.5} sx={{ px: 1.5, pt: 1 }}>
              <CopyBlock
                label="Enrollment command"
                value="matrix machine enroll --token cb_enroll_9f8e7d6c5b4a3210 --url https://matrix.stormbird.xyz"
                secret
                hint="Runs in this terminal. Keep it open to verify live registration."
              />
              <ToolTranscriptContext
                items={TOOL_CONTEXT_ITEMS}
                position="before"
                phase="settled"
                defaultOpen
              />
            </Stack>
          </DesktopPanel>
        </Box>

        <Box sx={{ flex: 1, minWidth: 0 }}>
          <DesktopPanel
            label="Real Diagnostic LogDetail"
            description="Compact scan-line metadata sections with one-click copy and collapsible structured evidence"
          >
            <Paper variant="outlined" sx={{ mx: 1.5, mt: 1, p: 1.5 }}>
              <LogDetail
                state={{ loading: false, value: SAMPLE_LOG_DETAIL }}
                copiedKey={copiedKey}
                onCopy={(key) => setCopiedKey(key)}
              />
            </Paper>
          </DesktopPanel>
        </Box>
      </Stack>
    </Stack>
  );
}

const meta = preview.meta({
  title: "Matrix/Workbench/Agent Tools, Security Policy & Shortcuts",
  component: ToolsSecurityShortcutsDemo,
  parameters: {
    layout: "fullscreen",
    appleDevice: {
      defaults: {
        device: "desktop",
      },
    },
  },
});

export const ToolsSecurityShortcuts = meta.story({});
