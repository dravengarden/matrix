import React from "react";
import { Box, Paper, Stack, Typography } from "@mui/material";
import preview from "../../../.construct/preview";
import {
  ProviderMark,
  ProviderMarkStack,
  ProviderQuotaStatusRow,
  ProviderSurface,
  ProviderThoughtSteps,
} from "@cowboy/web/components";
import {
  ALL_PROVIDER_MANIFESTS,
  DEFAULT_HOST_CONTEXT,
  PROVIDER_MANIFESTS,
} from "../../fixtures/providers";

function ProviderArchitectureShowcase() {
  return (
    <Box
      sx={{
        p: { xs: 1.5, md: 3 },
        pt: "calc(var(--apple-safe-area-top, 0px) + 14px)",
        pb: "calc(var(--apple-safe-area-bottom, 0px) + 28px)",
        maxWidth: 1080,
        mx: "auto",
        display: "grid",
        gap: 2.5,
      }}
    >
      <Box>
        <Typography variant="h6" fontWeight={700}>
          Provider-Level UI Contracts (Pure Data IR Rendered by Matrix)
        </Typography>
        <Typography variant="body2" color="text.secondary">
          Loaded directly from real first-party `plugins/*/provider.json` manifests. Providers ship
          zero browser JS — Matrix owns layout, theme contrast, reduced-motion, and accessibility.
        </Typography>
      </Box>

      {/* Marks & Stack */}
      <Paper variant="outlined" sx={{ p: 2, borderRadius: 2 }}>
        <Typography variant="overline" color="text.secondary">
          ProviderMark &amp; ProviderMarkStack (Real Vector Assets + Gradients)
        </Typography>
        <Stack direction="row" spacing={2.5} alignItems="center" flexWrap="wrap" useFlexGap sx={{ mt: 1.25 }}>
          {ALL_PROVIDER_MANIFESTS.map((manifest) => (
            <Stack key={manifest.id} direction="row" alignItems="center" spacing={1}>
              <ProviderMark manifest={manifest} size={24} appearance="accentBadge" />
              <Box>
                <Typography variant="caption" fontWeight={700} display="block">
                  {manifest.display.name}
                </Typography>
                <Typography variant="caption" color="text.secondary">
                  {manifest.display.vendor}
                </Typography>
              </Box>
            </Stack>
          ))}
        </Stack>
        <Box sx={{ mt: 2 }}>
          <ProviderMarkStack manifests={ALL_PROVIDER_MANIFESTS} size={22} labeled />
        </Box>
      </Paper>

      {/* Live Activity Indicators across Providers */}
      <Paper variant="outlined" sx={{ p: 2, borderRadius: 2 }}>
        <Typography variant="overline" color="text.secondary">
          ProviderSurface · `loading` Slot (Closed Activity Indicator Strategies)
        </Typography>
        <Box
          sx={{
            mt: 1.25,
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(220px, 1fr))",
            gap: 1.5,
          }}
        >
          {ALL_PROVIDER_MANIFESTS.map((manifest) => (
            <Paper key={manifest.id} variant="outlined" sx={{ p: 1.5, borderRadius: 1.5 }}>
              <Typography variant="caption" color="text.secondary" display="block" sx={{ mb: 0.75 }}>
                {manifest.display.name}
              </Typography>
              <ProviderSurface
                manifest={manifest}
                slot="loading"
                host={DEFAULT_HOST_CONTEXT}
              />
            </Paper>
          ))}
        </Box>
      </Paper>

      {/* Provider Cards (`card` slot) */}
      <Paper variant="outlined" sx={{ p: 2, borderRadius: 2 }}>
        <Typography variant="overline" color="text.secondary">
          ProviderSurface · `card` Slot
        </Typography>
        <Box
          sx={{
            mt: 1.25,
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(260px, 1fr))",
            gap: 1.5,
          }}
        >
          {[
            PROVIDER_MANIFESTS.claudeCode,
            PROVIDER_MANIFESTS.codex,
            PROVIDER_MANIFESTS.antigravity,
          ].map((manifest) => (
            <Paper key={manifest.id} variant="outlined" sx={{ p: 1.75, borderRadius: 1.5 }}>
              <ProviderSurface
                manifest={manifest}
                slot="card"
                host={{ ...DEFAULT_HOST_CONTEXT, provider_version: manifest.version }}
              />
            </Paper>
          ))}
        </Box>
      </Paper>

      {/* All 4 Transcript Thought Variants */}
      <Paper variant="outlined" sx={{ p: 2, borderRadius: 2 }}>
        <Typography variant="overline" color="text.secondary">
          ProviderThoughtSteps · All 4 Closed Thought Variants (`timeline`, `terminal`, `signal`, `workcell`)
        </Typography>
        <Box
          sx={{
            mt: 1.25,
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(240px, 1fr))",
            gap: 1.5,
          }}
        >
          {[
            { label: "Claude Code · timeline", manifest: PROVIDER_MANIFESTS.claudeCode },
            { label: "Codex · terminal", manifest: PROVIDER_MANIFESTS.codex },
            { label: "Antigravity · signal (levitate)", manifest: PROVIDER_MANIFESTS.antigravity },
            { label: "Grok Build · workcell", manifest: PROVIDER_MANIFESTS.grok },
          ].map(({ label, manifest }) => (
            <Paper key={manifest.id} variant="outlined" sx={{ p: 1.5, borderRadius: 1.5 }}>
              <Typography variant="caption" fontWeight={700} color="text.secondary" display="block" sx={{ mb: 1 }}>
                {label}
              </Typography>
              <ProviderThoughtSteps
                provider={manifest.id}
                manifest={manifest}
                streaming
                sections={[
                  "Validated provider manifest schema v2.",
                  "Checking active workspace diffs and running tests…",
                ]}
              />
            </Paper>
          ))}
        </Box>
      </Paper>

      {/* Quota Status Row */}
      <Paper variant="outlined" sx={{ p: 2, borderRadius: 2 }}>
        <Typography variant="overline" color="text.secondary">
          ProviderQuotaStatusRow (Paint-Only Capacity Banner)
        </Typography>
        <Stack spacing={1} sx={{ mt: 1 }}>
          <ProviderQuotaStatusRow
            displayName="Claude Code"
            details="5h window 100% used · resets in 42m"
            activeTurn
            desktop
            refresh={async () => undefined}
          />
          <ProviderQuotaStatusRow
            displayName="Codex"
            details="Weekly quota nearing limit · 94% used"
            activeTurn={false}
            desktop={false}
            refresh={async () => undefined}
          />
        </Stack>
      </Paper>
    </Box>
  );
}

const meta = preview.meta({
  title: "Provider/Pure-Data Provider Surfaces",
  component: ProviderArchitectureShowcase,
  tags: ["autodocs"],
});

export default meta;

export const AllProviders = meta.story({
  name: "All Providers",
});
