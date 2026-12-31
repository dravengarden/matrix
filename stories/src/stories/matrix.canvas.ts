import { canvas, frame, section } from "@construct/core/canvas";
import { DesktopLiveWorkspace, DesktopPendingApproval, DesktopEmptyWorkspace, DesktopRecentPalette, MobileLiveWorkspace, MobileBrowserSessions, MobilePendingApproval, TabletLiveWorkspace } from "./App/MatrixLiveApp.stories.tsx";
import { CreateBrowser, MobileTile } from "./App/StandaloneBrowser.stories.tsx";
import { Overview } from "./Foundations/DesignTokens.stories.tsx";
import { Overview as LeaderSpotlightOverview } from "./Foundations/LeaderSpotlight.stories.tsx";
import { Overview as UiPrimitivesOverview } from "./Foundations/UiPrimitives.stories.tsx";
import { ProductLogin, PasskeyLock } from "./Matrix/AuthAndSecurity.stories.tsx";
import { Default } from "./Matrix/CodeReviewDesktop.stories.tsx";
import { Default as CodeReviewMobileDefault } from "./Matrix/CodeReviewMobile.stories.tsx";
import { Default as DeliveryTreeAndBrowserDefault } from "./Matrix/DeliveryTreeAndBrowser.stories.tsx";
import { DesktopChrome } from "./Matrix/DesktopChromePrimitives.stories.tsx";
import { Default as DesktopShortcutsAndModalDefault } from "./Matrix/DesktopShortcutsAndModal.stories.tsx";
import { DiagnosticLogs, ToolDetailsInspector } from "./Matrix/DiagnosticLogsAndTools.stories.tsx";
import { LineageCacheExplore } from "./Matrix/LineageCacheAndExplore.stories.tsx";
import { Default as MobileDockAndSheetDefault } from "./Matrix/MobileDockAndSheet.stories.tsx";
import { QueueRecovery } from "./Matrix/PendingQueueAndRecovery.stories.tsx";
import { TaskList, TasksLong, SessionsFromTop, FooterClose, Confirm, NameField, FolderPicker, NoFooter, LongWithAction, FillWithAction } from "./Matrix/PhoneSheets.stories.tsx";
import { Default as PlanAndWidgetsDefault } from "./Matrix/PlanAndWidgets.stories.tsx";
import { SinglePane, SplitPanes } from "./Matrix/PromptTarget.stories.tsx";
import { Default as ProviderAccountsAndUpdatesDefault } from "./Matrix/ProviderAccountsAndUpdates.stories.tsx";
import { ProviderManagementCards } from "./Matrix/ProviderManagementAndCatalog.stories.tsx";
import { PausedSchedule, NewScheduleWillNotRun, Withdrawn } from "./Matrix/ResetNotice.stories.tsx";
import { RunConfigurationWorkbench, UsageAndQuotas } from "./Matrix/RunConfigAndUsage.stories.tsx";
import { DesktopToggleStates, PhoneToggleStates, DesktopQuotaHoldNotices, PhoneQuotaHoldNotices } from "./Matrix/SessionSupervisor.stories.tsx";
import { Default as SessionsAndWorkbenchDefault } from "./Matrix/SessionsAndWorkbench.stories.tsx";
import { SettingsAndStatus } from "./Matrix/SettingsAndSessionStatus.stories.tsx";
import { Empty, Pending, Answer, LongAnswer, Failed, FollowUpFailed, KeyboardOpen, NotSupported, DesktopEmpty, DesktopPending, DesktopAnswer, DesktopFailed, DesktopNotSupported } from "./Matrix/SideQuestion.stories.tsx";
import { Default as TasksAndApprovalsDefault, WatchedExecutorsDesktop, WatchedExecutorsMobile } from "./Matrix/TasksAndApprovals.stories.tsx";
import { ToolsSecurityShortcuts } from "./Matrix/ToolsSecurityAndShortcuts.stories.tsx";
import { Default as TranscriptPrimitivesDefault, DesktopDensity } from "./Matrix/TranscriptPrimitives.stories.tsx";
import { EmptyAndLoadingStates, RecoveryAndPermissions, RefusedStartPhone, RefusedStartDesktop } from "./Matrix/TranscriptStatesAndRecovery.stories.tsx";
import { TimeSeriesWithBand, HourlySeries, SmallMultiplesShared, SmallMultiplesIndependent, HistogramAndEcdf, DrilldownPareto, Control, Sparklines } from "./Products/EvalsCharts.stories.tsx";
import { ScorecardDesktop, ScorecardOmitted, ScorecardMobile, ExplorerProportion, ExplorerQuantile, ExplorerSmallMultiples, DataHealth, LiveWorkspace } from "./Products/EvalsSections.stories.tsx";
import { ActiveCockpit, CodeReviewWorkbench, ApprovalsAndTasks, ControlCenterAndLogs, EmptyWorkspace } from "./Products/MatrixDesktopProduct.stories.tsx";
import { IPhoneActiveChat, IPhoneSessionsDrawer, IPhoneCodeReview, IPhoneExploreAndApprovals, IPhoneSettingsAndLogs, IPadWideWorkspace } from "./Products/MatrixMobileProduct.stories.tsx";
import { Request, NoPasskey, StaleRequest, SettingsList, CardeaReview } from "./Products/ProjectEnvironments.stories.tsx";
import { AllProviders } from "./Provider/ProviderSurfaces.stories.tsx";

export default canvas({
  title: "Matrix",
  sections: [
    section("App", [
      frame("Matrix Live App · Desktop · Live Interactive App", DesktopLiveWorkspace, { device: "desktop-1512" }),
      frame("Matrix Live App · Desktop · Live Approval & Review", DesktopPendingApproval, { device: "desktop-1512" }),
      frame("Matrix Live App · Desktop · Fresh Empty Workspace", DesktopEmptyWorkspace, { device: "desktop-1512" }),
      frame("Matrix Live App · Desktop · Command Palette (12 recents)", DesktopRecentPalette, { device: "desktop-1512" }),
      frame("Matrix Live App · iPhone · Live Interactive App", MobileLiveWorkspace, { device: "iphone18Pro" }),
      frame("Matrix Live App · iPhone · Open a standalone browser from Sessions", MobileBrowserSessions, { device: "iphone18Pro" }),
      frame("Matrix Live App · iPhone · Live Approval & Review", MobilePendingApproval, { device: "iphone18Pro" }),
      frame("Matrix Live App · iPad · Live Interactive App", TabletLiveWorkspace, { device: "ipadPro13", orientation: "landscape" }),
      frame("Standalone browser · Create Browser", CreateBrowser, { device: "desktop-1512" }),
      frame("Standalone browser · Mobile Tile", MobileTile, { device: "iphone18Pro" }),
    ]),
    section("Foundations", [
      frame("Design Tokens", Overview, { device: "desktop-1512" }),
      frame("Leader Spotlight", LeaderSpotlightOverview, { device: "desktop-1512" }),
      frame("UI Primitives System", UiPrimitivesOverview, { device: "desktop-1512" }),
    ]),
    section("Matrix", [
      frame("Login & Passkey Lock · Product Login", ProductLogin, { device: "desktop-1512" }),
      frame("Login & Passkey Lock · Passkey Viewing Lock", PasskeyLock, { device: "desktop-1512" }),
      frame("Desktop Code Review", Default, { device: "desktop-1512" }),
      frame("Mobile Code Review", CodeReviewMobileDefault, { device: "iphone18Pro" }),
      frame("Delivery & Machine Browser", DeliveryTreeAndBrowserDefault, { device: "desktop-1512" }),
      frame("Tab Strip, Status Line & Sessions Rail", DesktopChrome, { device: "desktop-1512" }),
      frame("Shortcuts & Modal", DesktopShortcutsAndModalDefault, { device: "desktop-1512" }),
      frame("Diagnostic Logs & Tool Details · Diagnostic Logs Viewer", DiagnosticLogs, { device: "desktop-1512" }),
      frame("Diagnostic Logs & Tool Details · Tool Details Inspector", ToolDetailsInspector, { device: "desktop-1512" }),
      frame("Lineage, Prompt Cache, Calls & Explore", LineageCacheExplore, { device: "desktop-1512" }),
      frame("Sessions Dock & Sheets", MobileDockAndSheetDefault, { device: "iphone18Pro" }),
      frame("Pending Queue & Recovery", QueueRecovery, { device: "desktop-1512" }),
      frame("Phone sheets · Task List", TaskList, { device: "iphone18Pro" }),
      frame("Phone sheets · Tasks Long", TasksLong, { device: "iphone18Pro" }),
      frame("Phone sheets · Sessions From Top", SessionsFromTop, { device: "iphone18Pro" }),
      frame("Phone sheets · Footer Close", FooterClose, { device: "iphone18Pro" }),
      frame("Phone sheets · Confirm", Confirm, { device: "iphone18Pro" }),
      frame("Phone sheets · Name Field", NameField, { device: "iphone18Pro" }),
      frame("Phone sheets · Folder Picker", FolderPicker, { device: "iphone18Pro" }),
      frame("Phone sheets · No Footer", NoFooter, { device: "iphone18Pro" }),
      frame("Phone sheets · Long With Action", LongWithAction, { device: "iphone18Pro" }),
      frame("Phone sheets · Fill With Action", FillWithAction, { device: "iphone18Pro" }),
      frame("Plan Dock & Widgets", PlanAndWidgetsDefault, { device: "desktop-1512" }),
      frame("Prompt Target · Prompt target", SinglePane, { device: "desktop-1512" }),
      frame("Prompt Target · Split Panes", SplitPanes, { device: "desktop-1512" }),
      frame("Accounts & Release Updates", ProviderAccountsAndUpdatesDefault, { device: "desktop-1512" }),
      frame("Provider Management & Catalog", ProviderManagementCards, { device: "desktop-1512" }),
      frame("Reset notice · Paused Schedule", PausedSchedule, { device: "desktop-1512" }),
      frame("Reset notice · New Schedule Will Not Run", NewScheduleWillNotRun, { device: "desktop-1512" }),
      frame("Reset notice · Withdrawn", Withdrawn, { device: "desktop-1512" }),
      frame("Run Configuration & Usage · Run Configuration Workbench", RunConfigurationWorkbench, { device: "desktop-1512" }),
      frame("Run Configuration & Usage · Usage & Quotas", UsageAndQuotas, { device: "desktop-1512" }),
      frame("SessionSupervisor · Desktop Toggle States", DesktopToggleStates, { device: "desktop-1512" }),
      frame("SessionSupervisor · Phone Toggle States", PhoneToggleStates, { device: "iphone18Pro" }),
      frame("SessionSupervisor · Desktop Quota Hold Notices", DesktopQuotaHoldNotices, { device: "desktop-1512" }),
      frame("SessionSupervisor · Phone Quota Hold Notices", PhoneQuotaHoldNotices, { device: "iphone18Pro" }),
      frame("Sessions, Buffers & Accessories", SessionsAndWorkbenchDefault, { device: "desktop-1512" }),
      frame("Settings, Status Banners & Shared Rows", SettingsAndStatus, { device: "desktop-1512" }),
      frame("Side question · Empty", Empty, { device: "iphone18Pro" }),
      frame("Side question · Pending", Pending, { device: "iphone18Pro" }),
      frame("Side question · Answer", Answer, { device: "iphone18Pro" }),
      frame("Side question · Long Answer", LongAnswer, { device: "iphone18Pro" }),
      frame("Side question · Failed", Failed, { device: "iphone18Pro" }),
      frame("Side question · Follow Up Failed", FollowUpFailed, { device: "iphone18Pro" }),
      frame("Side question · Keyboard Open", KeyboardOpen, { device: "iphone18Pro" }),
      frame("Side question · Not Supported", NotSupported, { device: "iphone18Pro" }),
      frame("Side question · Desktop Empty", DesktopEmpty, { device: "desktop-1512" }),
      frame("Side question · Desktop Pending", DesktopPending, { device: "desktop-1512" }),
      frame("Side question · Desktop Answer", DesktopAnswer, { device: "desktop-1512" }),
      frame("Side question · Desktop Failed", DesktopFailed, { device: "desktop-1512" }),
      frame("Side question · Desktop Not Supported", DesktopNotSupported, { device: "desktop-1512" }),
      frame("Background Tasks & Approvals · Default", TasksAndApprovalsDefault, { device: "desktop-1512" }),
      frame("Background Tasks & Approvals · Watched Executors Desktop", WatchedExecutorsDesktop, { device: "desktop-1512" }),
      frame("Background Tasks & Approvals · Watched Executors Mobile", WatchedExecutorsMobile, { device: "iphone18Pro" }),
      frame("Agent Tools, Security Policy & Shortcuts", ToolsSecurityShortcuts, { device: "desktop-1512" }),
      frame("Transcript primitives · Default", TranscriptPrimitivesDefault, { device: "desktop-1512" }),
      frame("Transcript primitives · Desktop Density", DesktopDensity, { device: "desktop-1512" }),
      frame("Empty States, Loading & Recovery · Empty States & Loading Skeletons", EmptyAndLoadingStates, { device: "desktop-1512" }),
      frame("Empty States, Loading & Recovery · Recovery, Crash Details & Permissions", RecoveryAndPermissions, { device: "desktop-1512" }),
      frame("Empty States, Loading & Recovery · Queued Message, Start Refused (Phone)", RefusedStartPhone, { device: "iphone18Pro" }),
      frame("Empty States, Loading & Recovery · Queued Message, Start Refused (Desktop)", RefusedStartDesktop, { device: "desktop-1512" }),
    ]),
    section("Products", [
      frame("Chart primitives · Time series · CI band, null CI, partial bucket", TimeSeriesWithBand, { device: "desktop-1512" }),
      frame("Chart primitives · Time series · hourly", HourlySeries, { device: "desktop-1512" }),
      frame("Chart primitives · Small multiples · shared y-scale", SmallMultiplesShared, { device: "desktop-1512" }),
      frame("Chart primitives · Small multiples · own y-scales", SmallMultiplesIndependent, { device: "desktop-1512" }),
      frame("Chart primitives · Histogram + ECDF (quantile metric)", HistogramAndEcdf, { device: "desktop-1512" }),
      frame("Chart primitives · Pareto · raw vs shrunk", DrilldownPareto, { device: "desktop-1512" }),
      frame("Chart primitives · Control chart (laney p)", Control, { device: "desktop-1512" }),
      frame("Chart primitives · Sparklines · gaps, partial, release ticks", Sparklines, { device: "desktop-1512" }),
      frame("Workspace sections · Scorecard · null CI and Δ unavailable", ScorecardDesktop, { device: "desktop-1512" }),
      frame("Workspace sections · Scorecard · omitted counts", ScorecardOmitted, { device: "desktop-1512" }),
      frame("Workspace sections · Scorecard · iPhone single column", ScorecardMobile, { device: "iphone18Pro" }),
      frame("Workspace sections · Metric explorer · proportion", ExplorerProportion, { device: "desktop-1512" }),
      frame("Workspace sections · Metric explorer · quantile with distribution", ExplorerQuantile, { device: "desktop-1512" }),
      frame("Workspace sections · Metric explorer · split by provider", ExplorerSmallMultiples, { device: "desktop-1512" }),
      frame("Workspace sections · Data health", DataHealth, { device: "desktop-1512" }),
      frame("Workspace sections · Live workspace · Scorecard row opens explorer", LiveWorkspace, { device: "desktop-1512" }),
      frame("Matrix Desktop · Active Multi-Agent Cockpit", ActiveCockpit, { device: "desktop-1512" }),
      frame("Matrix Desktop · Code Review Split Workbench", CodeReviewWorkbench, { device: "desktop-1512" }),
      frame("Matrix Desktop · Approvals, Plan & Background Tasks", ApprovalsAndTasks, { device: "desktop-1512" }),
      frame("Matrix Desktop · Control Center, Providers & Logs", ControlCenterAndLogs, { device: "desktop-1512" }),
      frame("Matrix Desktop · Empty First-Run Workspace", EmptyWorkspace, { device: "desktop-1512" }),
      frame("Matrix Mobile · iPhone · Active Chat & Composer", IPhoneActiveChat, { device: "iphone18Pro" }),
      frame("Matrix Mobile · iPhone · Sessions Drawer & Dock", IPhoneSessionsDrawer, { device: "iphone18Pro" }),
      frame("Matrix Mobile · iPhone · Bottom Code Review Workbench", IPhoneCodeReview, { device: "iphone18Pro" }),
      frame("Matrix Mobile · iPhone · Explore Page View & Approvals", IPhoneExploreAndApprovals, { device: "iphone18Pro" }),
      frame("Matrix Mobile · iPhone · Settings, Quotas & Logs", IPhoneSettingsAndLogs, { device: "iphone18Pro" }),
      frame("Matrix Mobile · iPad · Landscape Split Workspace", IPadWideWorkspace, { device: "ipadPro13", orientation: "landscape" }),
      frame("Project environments · Request", Request, { device: "desktop-1512" }),
      frame("Project environments · No Passkey", NoPasskey, { device: "desktop-1512" }),
      frame("Project environments · Stale Request", StaleRequest, { device: "desktop-1512" }),
      frame("Project environments · Settings List", SettingsList, { device: "desktop-1512" }),
      frame("Project environments · Cardea Review", CardeaReview, { device: "desktop-1512" }),
    ]),
    section("Provider", [
      frame("Pure-Data Provider Surfaces", AllProviders, { device: "desktop-1512" }),
    ]),
  ],
});
