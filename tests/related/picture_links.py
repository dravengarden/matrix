"""Release 16 screen evidence. The parity fixture and visible controls define the scope.
Names below refer to *output frames*, which need not be scenario names.
"""

from collections import defaultdict
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[2]
SCREENS = frozenset((ROOT / "tests/next-release/pictures.txt").read_text().splitlines())
SHARED = {
    "theme": "ui/tokens/designTokens.ts ui/tokens/accentThemes.ts ui/tokens/index.ts theme.ts themeDefault.ts CowboyThemeProvider.tsx browserProductTheme.tsx ui/themes/variables.ts ui/themes/matrixTheme.ts ui/themes/runtime.ts ui/themes/muiPalette.ts ui/themes/resolve.ts",
    "fonts": "fonts.ts",
    "shared layout": "App.tsx app/AppMainPaneBody.tsx",
    "base components": "ui/primitives/Action.tsx ui/primitives/Field.tsx ui/primitives/Row.tsx ui/primitives/layout.tsx",
}


def shared_kind(path):
    for why, names in SHARED.items():
        if path in {"web/src/" + name for name in names.split()}:
            return why
    if path.startswith("web/") and path.endswith((".woff", ".woff2", ".ttf", ".otf")):
        return "fonts"
    return None


def page_input(path):
    return (
        path.startswith(("web/", "next/gui/", "next/install/"))
        and "/fixture/" not in path
        and "/__tests__/" not in path
        and not re.search(r"\.(test|spec|isolated)\.[jt]sx?$", path)
        and path.endswith(
            (
                ".ts",
                ".tsx",
                ".js",
                ".mjs",
                ".css",
                ".html",
                ".woff",
                ".woff2",
                ".ttf",
                ".otf",
                ".svg",
            )
        )
    )


def drawing(label):
    device, theme, frame = label.split("-", 2)
    phone = device == "phone"
    links = {}

    def draw(reason, modules, adapter=""):
        for file in modules.split():
            links["web/src/" + file] = reason
        for file in adapter.split():
            links["next/gui/" + file] = reason

    for kind, files in SHARED.items():
        draw(
            f"{theme} {kind} in both parity viewports (screens.mjs capture, document.fonts.ready)",
            files,
        )
    draw(
        device + " viewport shell",
        "mobile/shell/MobileProductShell.tsx"
        if phone
        else "desktop/tiling/DesktopCockpitShell.tsx",
    )
    settings = frame == "settings" or frame.startswith("settings-")
    sidebar = frame in ("sessions", "children", "session-menu")
    code = frame in ("file", "review")
    # The desktop list remains alongside the conversation. Phone has a drawer.
    if sidebar or (not phone and not settings):
        draw(
            "visible session rows, provider marks and row actions (screens.mjs complete)",
            "SessionList.tsx SessionRowTitle.tsx sessions/SessionListRows.tsx sessions/SessionListChrome.tsx sessions/SessionListBadges.tsx sessions/sessionListRowStyles.ts ui/primitives/hoverStyles.ts",
            "sessionList.ts",
        )
    if frame == "children":
        draw(
            "data-session-child-fold and data-session-child-row",
            "sessions/SessionListChildRows.tsx sessions/SessionChildGlyphs.tsx",
            "called.ts",
        )
        if not phone:
            draw("desktop child fold", "sessions/DesktopSessionChildFold.tsx")
    if frame == "session-menu":
        draw(
            "row actions n-markdown or desktop s opens menu",
            "sessions/SessionListMenus.tsx sessions/SessionListOverlays.tsx",
        )
    if frame == "create":
        draw(
            "Create or New session opens the Start sheet",
            "sessions/CreateSessionDialog.tsx NewSessionActions.tsx",
            "create.ts",
        )
        if not phone:
            draw("desktop Start form", "sessions/CreateSessionDesktopForm.tsx")
    if code:
        draw(
            "Worktree files or Git changes, README.md",
            "mobile/review/MobileReviewPage.tsx mobile/review/ReviewApp.tsx"
            if phone
            else "desktop/review/DesktopReviewView.tsx desktop/review/DesktopReviewNavigator.tsx",
        )
        if frame == "file":
            draw(
                "README.md opened at Read this",
                "mobile/review/ReviewFileTree.tsx mobile/review/DocumentView.tsx mobile/review/CodeViewer.tsx"
                if phone
                else "desktop/review/ReviewFilesList.tsx desktop/review/DesktopReviewDocument.tsx desktop/review/ReviewCodeEditor.tsx cmTheme.ts",
            )
        else:
            draw(
                "changed README.md in navigator",
                "mobile/review/ReviewChanges.tsx mobile/review/ReviewChangeRows.tsx"
                if phone
                else "desktop/review/ReviewChangesList.tsx desktop/review/ReviewChangesOverview.tsx",
            )
    if not settings and not code and not (phone and (sidebar or frame == "create")):
        draw(
            "session selected by ?session=n-… and visible transcript",
            "Transcript.tsx TranscriptItems.tsx SessionStatusBar.tsx SessionStatusBarView.tsx messageBubble.ts markdown/markdownStyles.ts",
        )
        draw(
            "visible editor in screens.mjs ready()",
            "Composer.tsx mobile/MobileComposer.tsx composer/ComposerMobileCard.tsx"
            if phone
            else "desktop/DesktopComposer.tsx ComposerEditor.tsx cmTheme.ts composerExtensions.ts mdlive/styles/inline-preview.css",
        )
        if frame not in (
            "approval",
            "question",
            "error",
            "notices",
            "long",
            "running",
            "queue-open",
            "queue-closed",
        ):
            draw(
                "recorded or markdown fixture with a table",
                "Markdown.tsx MarkdownImpl.tsx transcript/TranscriptMarkdown.tsx markdown/MarkdownBlocks.tsx markdown/MarkdownCodeBoundary.tsx markdown/prismTheme.ts",
            )
    if frame.startswith("composer-"):
        draw(
            "Check tests, typed draft and resized viewport",
            "composer/ComposerWorkspaceStack.tsx composer/useComposerDraftController.ts draftStore.ts",
        )
        links["web/composerDraft.ts"] = "composer draft at three capture points"
    if frame == "settings-machines":
        links["next/install/machines-navigation.ts"] = (
            "onMachinesEntry refreshes the Machines panel"
        )
        links["next/gui/occupancy.ts"] = "followMachines publishes the Machine rows"
    if frame in ("approval", "question"):
        draw(
            "Ask me and data-approval-target in command or single choice fixture",
            "PermissionOverlay.tsx ApprovalChoiceButtons.tsx approvalCardStyle.ts"
            if phone
            else "desktop/DesktopApprovalDock.tsx desktop/DesktopApprovalDockView.tsx desktop/attention/DesktopAttentionRequestCard.tsx desktop/attention/ApprovalCardParts.tsx desktop/attention/useApprovalRequestController.ts",
            "questions.ts toolCards.ts",
        )
        if frame == "question":
            draw("single choice SQLite option", "ElicitationFields.tsx")
    if frame in ("running", "queue-open", "queue-closed"):
        draw(
            "Running the checks and two queued messages in replay.mjs",
            "PendingPanel.tsx" if phone else "desktop/prompt/PromptPendingHeader.tsx",
            "queue.ts pageQueue.ts",
        )
        if not phone and frame == "running":
            draw(
                "Check the report after Queue click",
                "desktop/prompt/PromptPendingList.tsx",
            )
    if frame in ("error", "notices"):
        draw(
            "Build failed or Workspace changed notice",
            "NoticeRow.tsx ui/primitives/Notice.tsx",
        )
    if frame in ("offline", "slow", "update-arrival"):
        draw(
            "offline event, slow route or restoring client",
            "mobile/MobileConnectionBanner.tsx"
            if phone
            else "desktop/DesktopConnectionNotice.tsx desktop/ConnectionNoticeStrip.tsx",
        )
    if frame in ("update", "update-arrival"):
        draw(
            "previous shell and new service worker activation",
            "",
            "off-worker.js push-worker.js",
        )
    if settings:
        draw(
            "data-mobile-settings-route" if phone else "data-settings-section",
            "settings/MobileSettingsRoutesView.tsx MobileSettingsNavigation.tsx"
            if phone
            else "settings/v4/DesktopSettingsCenter.tsx settings/v4/SettingsCenterChrome.tsx settings/v4/SettingsCard.tsx desktop/controlCenterTabs.ts",
            "settings.ts",
        )
        section = frame.removeprefix("settings-")
        # The parity script uses the legacy label 'info' for desktop button
        # seven. controlCenterTabs.ts defines that position as Usage & Quotas.
        if not phone:
            section = {"settings": "appearance", "info": "usage"}.get(section, section)
        local = {
            "appearance": "" if phone else "settings/v4/Appearance.tsx",
            "editor": "mobile/review/ReviewSettings.tsx"
            if phone
            else "settings/v4/EditorKeys.tsx",
            "notifications": "NotificationSettings.tsx",
            "agent": "AgentToolsPanel.tsx"
            if phone
            else "AgentToolsPanel.tsx settings/v4/ReviewRoutingTable.tsx",
            "providers": "settings/SettingsMachinesPanel.tsx"
            if phone
            else "settings/v4/Section5ProvidersAccounts.tsx",
            "machines": "settings/SettingsMachinesPanel.tsx",
            "info": "InfoSheet.tsx",
            "observability": "observability/ObservabilityDashboard.tsx",
            "upgrades": "ClientUpdateSettings.tsx upgrades/UpgradesDashboard.tsx",
            "account": "auth/ProductAccountMenu.tsx auth/ProductAccountSecurity.tsx auth/ProductDevicesPanel.tsx auth/ProductSessionCapacityPanel.tsx"
            if phone
            else "settings/v4/Section8Account.tsx",
            "integration": "integration/CowboyIntegrationSettings.tsx",
            "usage": "settings/v4/UsageQuotasSection.tsx",
            "evals": "evals/EvalsLazy.tsx",
            "experiments": "ExperimentsPanel.tsx",
            "automations": "settings/ResourceCards.tsx",
            "reading": "settings/MobileSettingsRoutesView.tsx",
            "settings": "settings/MobileSettingsRoutesView.tsx",
        }
        draw(
            f"{device} settings route {section}, including component sx", local[section]
        )
        if section in (
            "usage",
            "notifications",
            "machines",
            "account",
            "agent",
            "upgrades",
            "observability",
            "integration",
        ) and (not phone or section == "usage"):
            draw(
                f"OperationalSections renders {section}",
                "settings/v4/OperationalSections.tsx",
            )
    return links


def reverse():
    result = defaultdict(dict)
    for label in sorted(SCREENS):
        for path, why in drawing(label).items():
            result[path][label] = why
    return dict(result)


MODULES = reverse()

# The frozen scenarios do not submit a new prompt, withdraw an offline one,
# restore a previous ledger or run an Inspector. "review" shows Git changes.
ABSENT = {
    "next/gui/selection.ts": "Inspector verdict, not the Git changes navigator",
    "web/ReviewModel.tsx": "no next_reviewer in the recorded session",
    "next/gui/approvalRecovery.ts": "no copied approval after ledger replacement",
    "next/gui/missingWorker.ts": "no held worker:missing:confirm issue in replay.mjs",
    "next/gui/paid.ts": "no paid return decision",
    "next/gui/recovery.ts": "no recovery decision",
    "web/RecoveryControls.tsx": "no recovery decision",
    "web/WaitingDecision.tsx": "no refused or unconfirmed send",
    "next/gui/waitingStore.ts": "no unconfirmed send",
    "web/promptRecovery.ts": "no refused draft or attachment recovery",
    "web/draftArrival.ts": "no restored attachments",
}


def select_frames(path, diff):
    if not page_input(path):
        return {}, None
    kind = shared_kind(path)
    if kind:
        return {}, f"{kind} requires a written --pictures-reason"
    selected = dict(MODULES.get(path, {}))
    if path == "web/vite.config.ts":
        # Only changed transforms naming a recorded view give visual evidence.
        for target in re.findall(
            r'^[+-].*?["\x27]((?:src/)?[\w/]+\.tsx?)["\x27]', diff, re.M
        ):
            for label in MODULES.get("web/" + target, {}):
                selected[label] = "Vite transform for " + target
    # Adapter paths can serve unrelated views. Match the changed operations,
    # not every consumer of the transport or entry point.
    if path in {
        "next/gui/" + p + ".ts"
        for p in ("install", "service", "link", "line", "occupancy", "dispatch")
    }:
        lines = "\n".join(
            line[1:]
            for line in diff.splitlines()
            if line.startswith(("+", "-")) and not line.startswith(("+++", "---"))
        )
        for pattern, frames, reason in [
            (
                r"listPage|#listing|listings|listProgress|T_Listing|list_version|session_list|followMachines|summary\.issue|summary\.queued",
                "sessions children session-menu",
                "session list and Machine names",
            ),
            (
                r"firstSession|active-session|#history\(|#messages\(|#grow\(|#recorded\(|#unseen\(|#seen\(|\.follow\(|/transcript/follow",
                "conversation long slow update update-arrival",
                "initial session, history or follow",
            ),
            (
                r"#queue\(|queue_only|\.queue\.prompts",
                "running queue-open queue-closed",
                "two waiting messages",
            ),
            (
                r"questionFields|waitingApproval|approval\.tool|\.tool_call",
                "approval question",
                "recorded request card",
            ),
            (
                r"navigator\.onLine|addEventListener\(.offline|connectionLost",
                "offline",
                "offline event",
            ),
        ]:
            if re.search(pattern, lines):
                for label in SCREENS:
                    if label.split("-", 2)[2] in frames.split():
                        selected[label] = reason + " in tests/parity/replay.mjs"
    if selected:
        return selected, None
    for token, reason in [
        (
            "silenceOnly",
            "the 150 ms slow fixture does not reach the 15 s silence limit",
        ),
        ("#opened.has(notice)", "no hidden-tab audio in the stills"),
        ("matrixOfflineStop", "offline frame has no unconfirmed send to withdraw"),
        ("async withdraw(", "offline frame has no unconfirmed send to withdraw"),
        ("review_model", "no review model supplied by the fixture"),
    ]:
        if token in diff:
            return {}, reason
    return {}, ABSENT.get(path, "unmapped page input")


def add_frames(plan, path, diff):
    frames, missing = select_frames(path, diff)
    explicit = {
        k
        for k in plan.links
        if k.startswith("picture:")
        and any(
            p.startswith("recorded ") and " " + path + ":" in p for p in plan.links[k]
        )
    }
    if explicit:
        return
    for label, reason in frames.items():
        plan.add("picture:" + label, "parity fixture: " + path + " → " + reason)
    if missing:
        plan.gap(path + " picture: " + missing, "screen mapping for " + path)
