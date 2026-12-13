import {
  GridViewOutlined,
  LockOutlined,
  ArrowForward,
  ViewAgendaOutlined,
  ViewColumnOutlined,
  ViewQuiltOutlined,
  ViewStreamOutlined,
  WindowOutlined,
} from "@mui/icons-material";
import { HintTooltip } from "../../HintTooltip";
import { ProviderIcon } from "../../ProviderIcon";
import { Box } from "@mui/material";
import { ChoiceMenu, type ChoiceMenuOption, StatusDot, Text, uiSize } from "../../ui";
import type { SessionMeta } from "../../protocol";
import { type UiTone } from "../../ui/tokens/designTokens";
import type { TilingPreset } from "../stage/tilingStore";
import { useDesktopStage } from "./stageContext";

const LAYOUTS: readonly ChoiceMenuOption<TilingPreset>[] = [
  { id: "1", title: "Single pane", short: "1", icon: <WindowOutlined /> },
  { id: "1x2", title: "Split left / right", short: "1×2", icon: <ViewColumnOutlined /> },
  { id: "2x1", title: "Split top / bottom", short: "2×1", icon: <ViewStreamOutlined /> },
  { id: "1+2", title: "Master + two stack", short: "1+2", icon: <ViewQuiltOutlined /> },
  { id: "2x2", title: "Quad grid", short: "2×2", icon: <GridViewOutlined /> },
];

export function DesktopLayoutMenu() {
  const stage = useDesktopStage();
  return (
    <ChoiceMenu
      label="Layout"
      chord="␣WL"
      options={LAYOUTS}
      value={stage.state.preset}
      open={stage.menu === "layout"}
      onOpenChange={(open) => stage.setMenu(open ? "layout" : null)}
      onChange={stage.setLayout}
      actions={[
        {
          id: "zen",
          title: "Stage Zen",
          key: "Z",
          chord: "␣UZ",
          icon: <ViewAgendaOutlined />,
          active: stage.state.zenRestore !== null,
        },
      ]}
      onAction={() => {
        stage.setMenu(null);
        stage.toggleZen();
      }}
    />
  );
}

function targetTone(session: SessionMeta | undefined, pinned: boolean): UiTone {
  if (!session) return "neutral";
  if (pinned || session.status === "interrupted") return "warning";
  if (session.status === "crashed") return "error";
  if (session.status === "busy" || session.status === "starting") return "accent";
  return session.status === "running" ? "success" : "neutral";
}

export function DesktopPromptTargetMenu() {
  const stage = useDesktopStage();
  const { prompt } = stage;
  const { pinned, target } = prompt.state;
  const nonMain = !!target && target.sessionId !== stage.root?.id;
  const showPane = prompt.targets.some((item) => item.paneId !== prompt.targets[0]?.paneId);
  const options: ChoiceMenuOption<string>[] = prompt.targets.map((candidate) => {
    const session = stage.sessions.get(candidate.sessionId);
    const main = candidate.sessionId === stage.root?.id;
    const title = main ? "Main" : (session?.title ?? candidate.sessionId);
    const providerIcon =
      session && !main ? (
        <ProviderIcon
          provider={session.provider}
          providerVersion={session.provider_version}
          providerDigest={session.provider_generation_digest}
          fontSize="inherit"
        />
      ) : null;
    return {
      id: candidate.sessionId,
      title,
      short: main ? `[${candidate.paneId}] → ${title}` : title,
      icon: providerIcon ?? (
        <StatusDot
          size={6}
          tone={targetTone(session, pinned && candidate.sessionId === target?.sessionId)}
        />
      ),
      triggerIcon: providerIcon ? (
        <Box component="span" sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(3) }}>
          <ArrowForward />
          {providerIcon}
        </Box>
      ) : undefined,
      detail: (
        <>
          {/* Keep the full spoken destination even when every target shares a pane. */}
          <Box
            component="span"
            sx={showPane ? undefined : { position: "absolute", clipPath: "inset(50%)" }}
          >
            {`Pane ${candidate.paneId} · `}
          </Box>
          {session?.provider}
        </>
      ),
    };
  });
  if (target && !options.some((candidate) => candidate.id === target.sessionId))
    options.push({
      id: target.sessionId,
      title: stage.sessions.get(target.sessionId)?.title ?? "Unavailable target",
      short: `[${target.paneId}] → Unavailable`,
      icon: <StatusDot size={6} tone="warning" />,
      detail: "Not writable",
    });
  return (
    <HintTooltip
      title={
        nonMain
          ? `Prompt targets ${stage.sessions.get(target.sessionId)?.title ?? target.sessionId}, not Main (${stage.root?.title ?? "unavailable"})`
          : ""
      }
      tooltipGroup="toolbar"
    >
      <Box sx={{ minWidth: 0, display: "flex", flexShrink: 1 }}>
        <ChoiceMenu
          label="Prompt target"
          rowLayout="summary"
          chord="␣WT"
          options={options}
          value={target?.sessionId}
          triggerIcon={
            !target ? (
              <Box sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(5) }}>
                <StatusDot size={6} />
                <Text role="caption" truncate>
                  Unavailable
                </Text>
              </Box>
            ) : undefined
          }
          tone={pinned || nonMain ? "warning" : "accent"}
          align="start"
          status={
            nonMain ? (
              <>
                <Text role="micro" tone="muted" sx={{ whiteSpace: "nowrap" }}>
                  not Main
                </Text>
                {pinned && <LockOutlined sx={{ fontSize: uiSize(13) }} />}
              </>
            ) : pinned ? (
              <LockOutlined sx={{ fontSize: uiSize(13) }} />
            ) : undefined
          }
          open={stage.menu === "target"}
          onOpenChange={(open) => stage.setMenu(open ? "target" : null)}
          onChange={(id) => {
            const next = prompt.targets.find((candidate) => candidate.sessionId === id);
            if (next) prompt.select(next);
            stage.setMenu(null);
          }}
          actions={[
            {
              id: "pin",
              title: pinned ? "Unlock target" : "Pin target",
              key: "P",
              icon: <LockOutlined />,
              active: pinned,
            },
          ]}
          onAction={() => {
            prompt.togglePin();
            stage.setMenu(null);
          }}
        />
      </Box>
    </HintTooltip>
  );
}
