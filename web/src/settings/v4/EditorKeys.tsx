import { heldReason } from "../../service/serviceFunctions";
import {
  BugReportOutlined,
  CodeOutlined,
  KeyboardOutlined,
  RateReviewOutlined,
  ReplyRounded,
  SwapHorizRounded,
  TranslateOutlined,
} from "@mui/icons-material";
import { Stack } from "@mui/material";
import { VIM_DEFAULT, useVimSetting, setVimSetting } from "../../vimSetting";
import { useComposerSourceMode, setComposerSourceMode } from "../../composerSourceMode";
import { useComposerDebugSetting, setComposerDebugSetting } from "../../composerDebugSetting";
import { reportComposerDebugModeChanged } from "../../composer/composerInputDebug";
import {
  ATTENTION_RETURN_OPTIONS,
  setAttentionReturn,
  useAttentionReturn,
} from "../../desktop/attention/attentionReturn";
import { ReviewSettingsContent } from "../../mobile/review/ReviewSettings";
import { DesktopSettingsRow, DesktopVimConfigRows } from "../DesktopSettingsPrimitives";
import { setDoubleShiftSetting, useDoubleShiftSetting } from "../../desktop/commands/doubleShift";
import { SettingsCard, SettingsGroup } from "./SettingsCard";
import { Choices } from "./Appearance";
import { DocTranslationSettingsContent } from "./DocTranslationSettings";

function Toggle({ value, change }: { value: boolean; change: (value: boolean) => void }) {
  return (
    <Choices
      values={["off", "on"] as const}
      value={value ? "on" : "off"}
      change={(next) => change(next === "on")}
      label={(next) => (next === "on" ? "On" : "Off")}
    />
  );
}

export function EditorKeys() {
  const vim = useVimSetting();
  const source = useComposerSourceMode();
  const debug = useComposerDebugSetting();
  const attention = useAttentionReturn();
  const doubleShift = useDoubleShiftSetting();
  const changeDebug = (next: boolean): void => {
    setComposerDebugSetting(next);
    reportComposerDebugModeChanged(next);
  };
  return (
    <Stack spacing={0}>
      <SettingsGroup title="Editing" shortcuts="mived">
        <DesktopSettingsRow
          shortcut="M"
          label="Vim"
          description="Modal editing in the composer"
          icon={<KeyboardOutlined />}
          onReset={() => setVimSetting(VIM_DEFAULT)}
          modified={vim !== VIM_DEFAULT}
        >
          <Toggle value={vim} change={setVimSetting} />
        </DesktopSettingsRow>
        <DesktopVimConfigRows shortcutsAvailable />
        <DesktopSettingsRow
          shortcut="E"
          label="Source mode"
          description="Edit literal Markdown instead of the live preview"
          icon={<CodeOutlined />}
          onReset={() => setComposerSourceMode(false)}
          modified={source}
        >
          <Toggle value={source} change={setComposerSourceMode} />
        </DesktopSettingsRow>
        <DesktopSettingsRow
          shortcut="D"
          label="Debug mode"
          description="Verbose composer input logs"
          icon={<BugReportOutlined />}
          onReset={() => changeDebug(false)}
          modified={debug}
        >
          <Toggle value={debug} change={changeDebug} />
        </DesktopSettingsRow>
      </SettingsGroup>
      <SettingsGroup title="Keyboard & review" shortcuts="srbt">
        <DesktopSettingsRow
          shortcut="S"
          label="Shift Shift"
          description="Tap Shift twice to switch sessions, also while typing"
          icon={<SwapHorizRounded />}
          onReset={() => setDoubleShiftSetting(true)}
          modified={!doubleShift}
        >
          <Toggle value={doubleShift} change={setDoubleShiftSetting} />
        </DesktopSettingsRow>
        <DesktopSettingsRow
          shortcut="R"
          label="After answering elsewhere"
          description="Return to the previous session or stay"
          icon={<ReplyRounded />}
          onReset={() => setAttentionReturn("return")}
          modified={attention !== "return"}
        >
          <Choices
            values={ATTENTION_RETURN_OPTIONS.map((o) => o.id)}
            value={attention}
            change={setAttentionReturn}
            label={(id) => ATTENTION_RETURN_OPTIONS.find((o) => o.id === id)!.label}
          />
        </DesktopSettingsRow>
        <SettingsCard
          title="Review settings"
          shortcut="B"
          description="Code, diff, project directory and language intelligence"
          icon={<RateReviewOutlined />}
          initiallyOpen
        >
          <ReviewSettingsContent />
        </SettingsCard>
        <SettingsCard
          title="Document translation"
          shortcut="T"
          description="Optional bilingual spec reading, provider model and cache"
          icon={<TranslateOutlined />}
          held={heldReason("settings.translation")}
        >
          <DocTranslationSettingsContent />
        </SettingsCard>
      </SettingsGroup>
    </Stack>
  );
}
