// Public pure-component entrypoint (`cowboy-web/components`; see docs/design-primitives.md).
// Storybook 11 stories and composed prototypes import real Matrix-level and
// Provider-level views from here so accepted prototypes ship with zero drift.

// Foundations & Theme
export { CowboyThemeProvider, MatrixThemeProvider } from "../CowboyThemeProvider";
export type { CowboyThemeProviderProps, MatrixThemeProviderProps } from "../CowboyThemeProvider";

// Tier 0 — App Shell Primitives
export {
  BottomSheet,
  ConnectionBanner,
  DetentSheet,
  ScrollEdges,
  SettingsSheet,
} from "@cowboy/app-shell";

// Desktop Workbench, Modals, Shortcuts, Run Config & Usage
export {
  DesktopApprovalDockView,
  type DesktopApprovalDockChoice,
} from "../desktop/DesktopApprovalDockView";
export {
  DesktopLeaderMenuView,
  type DesktopLeaderMenuEntry,
  type DesktopLeaderMenuGroup,
} from "../desktop/commands/DesktopLeaderMenu";
export { DesktopModal, DesktopModalBody, DesktopModalFooter } from "../desktop/DesktopModal";
export { DesktopPanel } from "../desktop/DesktopPanel";
export {
  DesktopPromptBufferBar,
  type DesktopPromptBufferBarProps,
} from "../desktop/DesktopPromptBufferBar";
export { DesktopShortcutBar } from "../desktop/DesktopShortcutBar";
export type {
  DesktopShortcutGroup,
  DesktopShortcutSlot,
} from "../desktop/DesktopShortcutBar";
export {
  ConfigOptionControl,
  RecommendedPresetControls,
} from "../desktop/RunConfigControls";
export {
  RunConfigurationDialogView,
  type RunConfigurationDialogViewProps,
} from "../desktop/RunConfigurationDialogView";
export {
  UsageGroupedSegment,
  usageGroupRows,
  type UsageGroupCell,
  type UsageGroupRow,
} from "../desktop/UsageGroupedSegment";
export { ShortcutKeycap } from "../ShortcutKeycap";
export type {
  ShortcutKeycapAvailability,
  ShortcutKeycapVariant,
} from "../ShortcutKeycap";

// Mobile Workbench, Docks & Sheets
export {
  MobileComposerAccessoryButton,
  MobileComposerAccessoryDock,
  MobileComposerEditingBar,
  MobileComposerFixedActionSlot,
} from "../MobileComposerAccessoryDock";
export { MobileDecisionActions } from "../MobileDecisionActions";
export { MobileSessionsDock } from "../MobileSessionsDock";
export { SegmentedTabs, type SegmentedTabOption } from "../SegmentedTabs";
export { ConfirmSheet, Sheet } from "../Sheet";
export type { ConfirmSheetAction } from "../Sheet";

// Sessions & Metadata
export { SessionActionBadgeView } from "../SessionAttention";
export { SessionCacheSparkline } from "../SessionCacheSparkline";
export { SessionCallsBadgeView } from "../SessionCallsBadgeView";
export { SessionMachineBadge } from "../SessionMachineBadge";
export {
  SessionCacheGlyphView,
  SessionObligationBadgeView,
} from "../SessionOfflineBadgesView";
export { SessionRowTitleView } from "../SessionRowTitle";
export { StatusDot, statusColor, statusLabel } from "../SessionStatusDot";

// Transcript, Background Tasks & Approvals
export {
  ApprovalChoiceButtons,
  type ApprovalChoice,
} from "../ApprovalChoiceButtons";
export { BackgroundTasksBarView } from "../BackgroundTasksBar";
export { StatusChip } from "../StatusChip";
export { SubagentDetail, taskChipColor, taskToneColor } from "../SubagentCard";
export { PendingCallRow, TaskChip, taskTone } from "../TaskRow";
export { ThoughtCard } from "../ThoughtCard";
export { MessageBubble, ToolCard } from "../TranscriptItems";
export type { ContentChunk, RenderItem } from "../derive";

// Provider-Level Data-Driven Surfaces & Widgets
export { ProviderQuotaStatusRow } from "../ProviderQuotaStatusRow";
export {
  SessionSupervisorNoticeView,
  type SessionSupervisorNoticeViewProps,
} from "../supervisor/SessionSupervisorNoticeView";
export {
  SessionSupervisorToggleView,
  type SessionSupervisorToggleViewProps,
} from "../supervisor/SessionSupervisorToggleView";
export type {
  SupervisorDelegatedBlock,
  SupervisorNoticeData,
  SupervisorToggleState,
  SupervisorUsableAgent,
  SupervisorViewStatus,
} from "../supervisor/format";
export {
  ProviderMark,
  ProviderMarkStack,
  ProviderSurface,
} from "../ProviderSurface";
export { ProviderThoughtSteps } from "../ProviderTranscript";
export { WidgetCard } from "../widgets/WidgetView";
export type { WidgetCardProps } from "../widgets/WidgetView";

// Code Review — Desktop & Mobile Primitives
export { DesktopWorkViewTabs } from "../desktop/review/DesktopWorkViewTabs";
export { ReviewChangesList, entryKey } from "../desktop/review/ReviewChangesList";
export { ReviewChangesOverview } from "../desktop/review/ReviewChangesOverview";
export { ReviewFilesList } from "../desktop/review/ReviewFilesList";
export {
  ReviewInlineCommentBar,
  ReviewNotesTrayButton,
  type ReviewCommentTarget,
} from "../desktop/review/ReviewInlineCommentBar";
export { ReviewPathText } from "../desktop/review/ReviewPathText";
export { ReviewChangeControls } from "../mobile/review/ReviewChangeControls";
export { ReviewComparisonButton } from "../mobile/review/ReviewComparisonButton";
export { ReviewContextButton } from "../mobile/review/ReviewContextButton";
export { ReviewDocumentFooter } from "../mobile/review/ReviewDocumentFooter";
export { ReviewEmptyState, type EmptyReviewContext } from "../mobile/review/ReviewEmptyState";
export { ReviewFileSearchBar } from "../mobile/review/ReviewFileSearchBar";
export { ReviewModeSwitcher } from "../mobile/review/ReviewModeSwitcher";
export { ReviewTabStrip } from "../mobile/review/ReviewTabStrip";

// Delivery, Destination Tree & Machine Browser
export { DeliveryPicker, type DeliveryPickerProps } from "../DeliveryPicker";
export { QueuedAttachmentChips } from "../QueuedAttachmentChips";
export {
  SessionDestinationTree,
  type SessionDestinationTreeState,
} from "../SessionDestinationTree";
export {
  DesktopBrowserHeader,
  DesktopBrowserModal,
  type DesktopBrowserModalProps,
} from "../machineBrowser/DesktopBrowserModal";

// Plan Dock
export { PlanDock } from "../PlanDock";

// Auth & Security Surfaces
export { ExternalSignInButton } from "../auth/ExternalSignInButton";
export { PasskeyReauthLock } from "../auth/PasskeyReauthLock";
export { ProductLoginPage } from "../auth/ProductLoginPage";

// Provider Accounts & Release Updates
export {
  ProviderAccountIdentity,
  ProviderAccountStatus,
  providerAccountCardSx,
} from "../ProviderAccountIdentity";
export { ProviderAccountSwitch } from "../ProviderAccountSwitch";
export { ProviderUpdateCard } from "../ProviderUpdateCard";

// Shared Metadata & Detail Primitives
export { DetailRow, InfoRow } from "./InfoRow";

// Session Status & Trash Primitives
export {
  SessionStatusBarView,
  type SessionStatusBarViewProps,
} from "../SessionStatusBarView";
export { OutgoingDeliveryLineView } from "../transcript/OutgoingDeliveryLine";
export { outgoingWait } from "../outgoingDelivery";
export { TrashItemDetails } from "../TrashItemDetails";

// Managed Calls Primitives
export {
  CallBadge,
  CallOutcomeBadge,
  displayTitle,
  StateChip,
  VerdictChip,
  type CallBadgeTone,
} from "../managedCalls/CallBadges";
export {
  CallDetailView,
  CallExecutionMetadata,
  CallHeader,
  ResultSection,
} from "../managedCalls/CallDetailViews";
// Desktop Chrome Pure Views (Sessions Rail, Status Line, Tab Strip, Provider Usage)
export {
  DesktopCollapsedPaneRail,
  DesktopPaneCollapseButton,
  DesktopRailCount,
} from "../desktop/DesktopPaneCollapse";
export {
  DesktopProviderUsage,
  DesktopUsageExtras,
} from "../desktop/DesktopProviderUsage";
export {
  DESKTOP_SESSIONS_RAIL_WIDTH,
  DesktopSessionsRailView,
  type DesktopSessionsRailViewProps,
} from "../desktop/DesktopSessionsRail";
export {
  DesktopStatusLineView,
  StatusLineHints,
  StatusLineSegment,
  type DesktopStatusLineViewProps,
  type StatusLineHint,
} from "../desktop/DesktopStatusLineView";
export {
  DesktopTabStripView,
  TabStripActionsButton,
  type DesktopTabItemView,
} from "../desktop/DesktopTabStripMenus";

// Settings, Sessions Chrome & Pending Primitives
export {
  DesktopSettingsChoice,
  DesktopSettingsRow,
  DesktopSettingsSectionTabs,
  MachineNpmUpdateButton,
} from "../settings/DesktopSettingsPrimitives";
export {
  FolderActivityBadges,
  LoadingState,
  MovePickLabel,
} from "../sessions/SessionListBadges";
export { AttachmentPreviews } from "../pending/AttachmentPreviews";
export { ComposeBar, type ComposeBarProps } from "../pending/PendingComposeBar";

// Lineage Tree & Prompt Cache Pure Views
export {
  BranchListBody,
  BranchRow,
  EntryBadge,
  LineageNodeRail,
  type SwitcherEntry,
} from "../lineage/LineageTreeViews";
export {
  LiveCacheWindowBox,
  PromptCacheControls,
  PromptCacheEfficiency,
  PromptCacheHeader,
  RecentTurnsDisclosure,
} from "../cache/PromptCacheSections";

// Explore Page View Primitives
export {
  PageTurnFooter,
  type PageTurnFooterProps,
} from "../explore/ExplorePageTurnFooter";

// Security Policy, Agent Tools, Diagnostic Log, Setup & Shortcuts Primitives
export { SessionPolicySummary } from "../auth/SessionPolicySummary";
export {
  CallTargetCard,
  Heading as AgentToolsHeading,
  PresetChoice,
  ReviewPreferenceRows,
  Row as AgentToolsRow,
  SectionLabel as AgentToolsSectionLabel,
} from "../agentTools/AgentToolsPrimitives";
export { LogDetail } from "../usage/UsageLogDetail";
export {
  Choice as SetupChoice,
  CopyBlock,
  SetupReference,
} from "../setup/MachineSetupPrimitives";
export {
  KeySequence,
  ShortcutSection,
  ShortcutsFilterBar,
} from "../desktop/commands/ShortcutCatalogViews";
export type { ShortcutRow } from "../desktop/commands/shortcutCatalog";
export {
  ToolTranscriptContext,
  toolContextBlocks,
  toolIcon,
  type FollowingToolPhase,
  type ToolContextBlock,
} from "../tools/ToolTranscriptContext";

// Diagnostic Logs & Tool Inspection Pure Views
export {
  UsageLogsView,
  type DiagnosticLogDetailState,
  type UsageLogsViewProps,
} from "../usage/UsageLogsView";
export { ToolDetailsBrowser } from "../ToolDetailsBrowser";
export {
  ToolDetailsFormatBody,
  ToolDetailsHistoryRail,
} from "../tools/ToolDetailsPanels";

// Transcript Recovery, Empty States & Tail Indicators
export {
  ErrorDetails,
  PermissionCard,
  TurnFailureRecoveryView as TurnFailureRecovery,
  TurnFailureRecoveryView,
} from "../transcript/TranscriptRecoveryPrimitives";
export {
  ConversationEmptyView as ConversationEmptyState,
  ConversationEmptyView,
  ScrollbackLoadingSkeleton,
  TranscriptSkeleton,
  type ConversationEmptyContext,
  type ConversationEmptyKind,
} from "../transcript/TranscriptEmptyViews";
export {
  ThinkingIndicator,
  WaitingElapsedCaption,
} from "../transcript/TranscriptThinkingViews";

// Pending Queue, Drafts & Scheduling Pure Views
export {
  PendingPanelDialogs,
  PendingPanelHeader,
  type PendingPanelHeaderProps,
} from "../pending/PendingPanelHeader";
export {
  PendingRowReadView,
  type PendingRowSecondaryAction,
} from "../pending/PendingRowReadView";
export {
  PendingRowEditView,
  type PendingRowEditViewProps,
} from "../pending/PendingRowEditView";
export {
  OptimisticDraftRowView as OptimisticDraftRow,
  OptimisticDraftRowView,
} from "../pending/OptimisticDraftRowView";

// Provider Management Pure Views
export {
  ProviderRowCard,
  type ProviderManagementRowModel,
  type ProviderRowCardProps,
} from "../providerManagement/ProviderRowCard";
export {
  ProviderManagementCard,
  ProviderManagementIdentity,
  ProviderManagementLifecycleSurface,
} from "../providerManagement/ProviderManagementCards";
