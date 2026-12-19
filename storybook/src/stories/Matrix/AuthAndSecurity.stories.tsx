import React, { useState } from "react";
import {
  alpha,
  Box,
  Button,
  Chip,
  Paper,
  Stack,
  Typography,
} from "@mui/material";
import { LockOutlined, LogoutRounded, VerifiedUserRounded } from "@mui/icons-material";
import preview from "../../../.storybook/preview";
import {
  DesktopStatusLineView,
  DesktopTabStripView,
  MessageBubble,
  PasskeyReauthLock,
  ProductLoginPage,
  ProviderMark,
  StatusDot,
  ToolCard,
  type DesktopTabItemView,
  type RenderItem,
} from "@cowboy/web/components";
import type { ProductMe, ProductOidcProvider } from "@cowboy/web/auth/authApi";
import { PROVIDER_MANIFESTS } from "../../fixtures/providers";

const DEMO_PROVIDERS: ProductOidcProvider[] = [
  {
    id: "cardea",
    display_name: "Cardea",
    button_label: "Continue with Cardea",
    start_url: "/api/auth/oidc/start",
    provider_logout_supported: true,
  },
  {
    id: "better-auth",
    display_name: "Better Auth",
    button_label: "Continue with Better Auth",
    start_url: "/api/auth/providers/better-auth/start",
    provider_logout_supported: true,
  },
];

const DEMO_LOCKED_ME: ProductMe = {
  user_id: "usr-draven",
  account: "draven",
  role: "owner",
  auth_enabled: true,
  primary_auth_method: "cardea",
  passkey_count: 2,
  passkey_reauth_enabled: true,
  passkey_reauth_required: true,
  passkey_reauth_due_at_ms: Date.now() - 60_000,
};

const WORKSPACE_TABS: DesktopTabItemView[] = [
  {
    key: "s-storybook",
    kind: "session",
    title: "Matrix UI Refactor & Storybook 11",
    leading: (
      <Stack direction="row" spacing={0.5} alignItems="center">
        <StatusDot status="busy" />
        <ProviderMark manifest={PROVIDER_MANIFESTS.codex} size={14} />
      </Stack>
    ),
    pinned: true,
    preview: false,
  },
  {
    key: "s-cardea",
    kind: "session",
    title: "Cardea WebAuthn Passkey Prewarm",
    leading: (
      <Stack direction="row" spacing={0.5} alignItems="center">
        <StatusDot status="running" />
        <ProviderMark manifest={PROVIDER_MANIFESTS.claudeCode} size={14} />
      </Stack>
    ),
    pinned: false,
    preview: false,
  },
];

const DEMO_TOOL: Extract<RenderItem, { kind: "tool" }> = {
  key: "tool-verify-1",
  kind: "tool",
  id: "tool-verify-1",
  toolName: "run_command",
  title: "Verify Matrix web & server gate",
  toolKind: "execute",
  status: "completed",
  rawInput: { command: "nix develop -c just check-compact" },
  content: [{ type: "content", content: { type: "text", text: "structure ok · 3,243 web tests passed · 0 warnings" } }],
};

function ProductLoginDemo() {
  const [signedIn, setSignedIn] = useState<{ me: ProductMe; via: string } | null>(null);

  // Intercept same-origin OIDC redirect links (`/api/auth/oidc/start`,
  // `/api/auth/providers/.../start`) so clicking "Continue with Cardea" or
  // "Continue with Better Auth" stays inside Storybook instead of navigating
  // the iframe to a 404 on the static server.
  const handleOidcLinkCapture = (event: React.MouseEvent<HTMLDivElement>) => {
    const target = event.target as HTMLElement | null;
    const anchor = target?.closest("a[href]") as HTMLAnchorElement | null;
    if (!anchor) return;
    const href = anchor.getAttribute("href") ?? "";
    if (!href.startsWith("/api/auth/")) return;
    event.preventDefault();
    const via = href.includes("better-auth") ? "Better Auth" : "Cardea";
    window.setTimeout(() => {
      setSignedIn({
        via,
        me: {
          user_id: "usr-draven",
          account: "draven",
          role: "owner",
          auth_enabled: true,
          primary_auth_method: via === "Cardea" ? "cardea" : "better-auth",
          passkey_count: 2,
          passkey_reauth_enabled: true,
          passkey_reauth_required: false,
        },
      });
    }, 320);
  };

  if (signedIn) {
    return (
      <Box
        sx={{
          height: "100dvh",
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          bgcolor: "background.default",
          p: 3,
        }}
      >
        <Paper
          variant="outlined"
          sx={{
            width: "100%",
            maxWidth: 420,
            p: { xs: 3, sm: 4 },
            borderRadius: "20px",
            borderColor: (theme) => alpha(theme.palette.text.primary, 0.08),
          }}
        >
          <Stack spacing={2.5}>
            <Stack direction="row" spacing={1.25} alignItems="center">
              <Box
                component="img"
                src="/cowboy-app-icon-192-v10.png"
                alt=""
                width={36}
                height={36}
                sx={{ width: 36, height: 36, borderRadius: "10px", display: "block" }}
              />
              <Typography sx={{ fontSize: "max(1.125rem, 18px)", fontWeight: 650 }}>
                Matrix
              </Typography>
            </Stack>
            <Stack direction="row" spacing={1} alignItems="center">
              <VerifiedUserRounded color="success" fontSize="small" />
              <Typography variant="h6" fontWeight={650}>
                Signed in as {signedIn.me.account}
              </Typography>
            </Stack>
            <Stack direction="row" spacing={1} flexWrap="wrap" useFlexGap>
              <Chip size="small" label={`Method: ${signedIn.via}`} color="primary" variant="outlined" />
              <Chip size="small" label={`Role: ${signedIn.me.role ?? "owner"}`} variant="outlined" />
              <Chip size="small" label="Passkey protected" color="success" variant="outlined" />
            </Stack>
            <Button
              variant="outlined"
              startIcon={<LogoutRounded />}
              onClick={() => setSignedIn(null)}
              sx={{ textTransform: "none", fontWeight: 600, borderRadius: "12px", minHeight: 44 }}
            >
              Sign out & return to Login
            </Button>
          </Stack>
        </Paper>
      </Box>
    );
  }

  return (
    <Box
      onClickCapture={handleOidcLinkCapture}
      sx={{ height: "100dvh", width: "100%", bgcolor: "background.default" }}
    >
      <ProductLoginPage
        setupRequired={false}
        setupPending={false}
        providers={DEMO_PROVIDERS}
        passwordEnabled
        loginMethodOrder={["cardea", "better-auth", "password"]}
        onAuthed={(me) =>
          setSignedIn({
            me,
            via: me.primary_auth_method === "password" ? "Password" : "Cardea Passkey",
          })
        }
      />
    </Box>
  );
}

function PasskeyLockDemo() {
  const [locked, setLocked] = useState(true);
  const [signedOut, setSignedOut] = useState(false);
  const [activeTab, setActiveTab] = useState("s-storybook");

  if (signedOut) {
    return (
      <Box
        onClickCapture={(event) => {
          const anchor = (event.target as HTMLElement | null)?.closest("a[href]") as HTMLAnchorElement | null;
          if (!anchor || !(anchor.getAttribute("href") ?? "").startsWith("/api/auth/")) return;
          event.preventDefault();
          window.setTimeout(() => { setSignedOut(false); setLocked(true); }, 320);
        }}
        sx={{ height: "100dvh", width: "100%", position: "relative", bgcolor: "background.default" }}
      >
        <ProductLoginPage
          setupRequired={false}
          setupPending={false}
          providers={DEMO_PROVIDERS}
          passwordEnabled
          loginMethodOrder={["cardea", "better-auth", "password"]}
          onAuthed={() => {
            setSignedOut(false);
            setLocked(true);
          }}
        />
        <Button
          size="small"
          variant="outlined"
          onClick={() => {
            setSignedOut(false);
            setLocked(true);
          }}
          sx={{
            position: "fixed",
            bottom: 16,
            right: 16,
            textTransform: "none",
            borderRadius: "999px",
          }}
        >
          Back to Passkey Lock
        </Button>
      </Box>
    );
  }

  return (
    <Box
      sx={{
        height: "100dvh",
        width: "100%",
        display: "flex",
        flexDirection: "column",
        bgcolor: "background.default",
        overflow: "hidden",
      }}
    >
      <Stack
        direction="row"
        alignItems="center"
        justifyContent="space-between"
        sx={{
          px: 1.5,
          py: 0.75,
          borderBottom: 1,
          borderColor: "divider",
          bgcolor: "background.paper",
          gap: 1,
        }}
      >
        <Stack direction="row" spacing={1} alignItems="center" sx={{ minWidth: 0, flex: 1 }}>
          <Box
            component="img"
            src="/cowboy-app-icon-192-v10.png"
            alt=""
            width={22}
            height={22}
            sx={{ width: 22, height: 22, borderRadius: "6px", flexShrink: 0 }}
          />
          <Box sx={{ minWidth: 0, flex: 1 }}>
            <DesktopTabStripView
              items={WORKSPACE_TABS}
              currentKey={activeTab}
              leaderDigitsVisible={false}
              onOpen={setActiveTab}
              onTogglePin={() => {}}
              onClose={() => {}}
            />
          </Box>
        </Stack>
        <Button
          size="small"
          variant="outlined"
          startIcon={<LockOutlined fontSize="small" />}
          onClick={() => setLocked(true)}
          sx={{ textTransform: "none", flexShrink: 0 }}
        >
          Lock Workspace
        </Button>
      </Stack>

      <Box sx={{ flex: 1, overflowY: "auto", p: 3, maxWidth: 860, width: "100%", mx: "auto" }}>
        <Stack spacing={2}>
          <MessageBubble
            role="user"
            chunks={[{ type: "text", text: "Keep Storybook aligned with real Matrix production views, static icons, and Passkey unlock flows." }]}
            provider="codex"
            desktop
          />
          <MessageBubble
            role="assistant"
            chunks={[{ type: "text", text: "Workspace unlocked via Passkey. Running agents on `hawk` stayed active in the background while viewing lock was engaged." }]}
            provider="codex"
            desktop
          />
          <ToolCard item={DEMO_TOOL} desktop selected={false} onOpen={() => {}} />
        </Stack>
      </Box>

      <DesktopStatusLineView
        modeLabel="NORMAL"
        modeColor="primary.main"
        modeTooltip="Workspace mode: NORMAL"
        paneLabel="CONVERSATION"
        regionSegment="TRANSCRIPT"
        regionTooltip="Focused region"
        hints={[
          { keys: "Space Space", label: "Switch" },
          { keys: "Space L", label: "Lock", priority: "high" },
        ]}
        allHighPriority={false}
        status="busy"
        syncLabel="LIVE"
        syncColor="success.main"
        syncTooltip="Connected to Matrix controller"
        syncLive
        onRetrySync={() => {}}
        onOpenCommands={() => {}}
        onOpenShortcuts={() => {}}
      />

      {locked && (
        <PasskeyReauthLock
          me={DEMO_LOCKED_ME}
          onUnlocked={() => setLocked(false)}
          onSignOut={async () => {
            setLocked(false);
            setSignedOut(true);
          }}
        />
      )}
    </Box>
  );
}

const meta = preview.meta({
  title: "Matrix/Auth/Login & Passkey Lock",
  parameters: { layout: "fullscreen" },
});

export const ProductLogin = meta.story({
  name: "Product Login",
  parameters: {
    appleDevice: { defaults: { device: "desktop", chrome: false, theme: "dark" } },
  },
  render: () => <ProductLoginDemo />,
});

export const PasskeyLock = meta.story({
  name: "Passkey Viewing Lock",
  parameters: {
    appleDevice: { defaults: { device: "desktop", chrome: false, theme: "dark" } },
  },
  render: () => <PasskeyLockDemo />,
});
