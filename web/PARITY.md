# Web migration exceptions

Compare all of `web/src` with the fetched `origin/main`. Each path below
is relative to that directory. Remove its line when the bytes match again.
All TSX files count as views, including test components. The ceiling is
162 views and each shorter inventory lowers it. The reasons cover source
differences only. They do not authorize visual changes.

Run `just parity-sources` from the repository root. Before releasing a
combined page run the release gate described in [the comparison guide](../tests/parity/README.md).

| File | Why it differs |
| --- | --- |
| `AgentToolsPanel.tsx` | Hold the tools section before mounting its inventory reader. |
| `App.tsx` | Drop obsolete focus recovery inputs now owned by session selection. |
| `AppErrorBoundary.tsx` | Make a failed chunk retry recoverable after automatic reloads run out. |
| `Composer.tsx` | Resolve side questions and offered commands for this session. |
| `ComposerEditor.tsx` | Apply held completion styling in the editor. |
| `ComposerSheet.tsx` | Mark unavailable session options through the common gate. |
| `ComposerTextarea.tsx` | Prevent selecting held suggestions from the phone keyboard. |
| `CreateVariantPicker.tsx` | Explain unavailable creation variants in the picker. |
| `DeliveryPicker.tsx` | Restrict delivery modes to the current service offers. |
| `ElicitationFields.tsx` | Keep sensitive answers out of persistent drafts. |
| `InlineHandoffStatusStrip.tsx` | Provide explicit retry when a handoff stalls. |
| `JoinedAccess.tsx` | Subscribe to service access changes. |
| `JoinedControls.tsx` | Surface pending delivery state and its receipt. |
| `JoinedDrafts.tsx` | Recover saved texts without resending them. |
| `JoinedQueue.tsx` | Display the authoritative queue separately from local drafts. |
| `JoinedQueueRow.tsx` | Bind row edits and moves to a specific queued prompt. |
| `Markdown.tsx` | Keep reading styles ready during lazy Markdown loading. |
| `MessageActions.tsx` | Keep pin actions visible with the service reason. |
| `MobileComposerAccessoryDock.tsx` | Retain held accessory actions and expose their explanation. |
| `MobileComposerFormatActions.tsx` | Propagate disabled reasons through formatting commands. |
| `MobileSessionsDock.tsx` | Use service availability for the agents entry. |
| `NewSessionActions.tsx` | Preserve the replacement session during creation. |
| `NotificationSettings.tsx` | Offer device notices only with service support. |
| `PendingPanel.tsx` | Choose service queue or draft actions by session. |
| `PermissionOverlay.tsx` | Bind answers and draft recovery to the permission request. |
| `PreparingConversation.tsx` | Expose explicit retry while waiting for a session. |
| `ProviderIcon.tsx` | Use bundled provider marks when discovery is unavailable. |
| `ReadOnlyAncestorItemView.tsx` | Resolve parent permissions against their originating session. |
| `RemoveFolder.tsx` | Confirm folder removal with the service retention rules. |
| `SegmentedTabs.tsx` | Keep held segments focusable for explanation. |
| `SessionAccountDetails.tsx` | Avoid requesting account details the service does not expose. |
| `SessionContextSettings.tsx` | Keep forks on the source placement and gate context links. |
| `SessionOverviewRows.tsx` | Show the reported account in the overview. |
| `SessionRowTitle.tsx` | Explain unavailable history in the row title. |
| `SessionStartSettings.tsx` | Present held start options with their reasons. |
| `SessionStatusBar.tsx` | Offer resume only for eligible sessions. |
| `SessionStatusBarView.tsx` | Provide an explicit resume action after a stop. |
| `SessionTrash.tsx` | Distinguish retained sessions from expiring trash. |
| `SessionTrashSheets.tsx` | Explain retention when confirming trash operations. |
| `SettingsShell.tsx` | Skip unsupported resource checks before opening settings. |
| `TaskRow.tsx` | Apply the stop offer to task actions. |
| `Transcript.tsx` | Show held session recovery in the conversation. |
| `TranscriptItems.tsx` | Supply session identity for permission outcomes. |
| `TrashItemDetails.tsx` | Display the retention policy in item details. |
| `TriggerSessions.tsx` | Mark automation actions through the common gate. |
| `agentCommands.ts` | Use the commands reported by this worker. |
| `agents/AccessField.tsx` | Select the offered access level at creation. |
| `agents/AgentPicker.tsx` | Keep unavailable creation options visible. |
| `agents/AgentsNavigation.tsx` | Prevent opening an unoffered agents page. |
| `api/agents.ts` | Carry the initial access selection to creation. |
| `api/messagePins.ts` | Check the pin offer and completed reply range. |
| `api/pinnedDocsApi.ts` | Route service message pins to the adapter. |
| `api/sessionTasks.ts` | Route live task reads and stops to the owning worker. |
| `api/workerActivity.ts` | Require a stop offer and the exact task identity. |
| `app/AppTopBar.tsx` | Show service access status in the existing bar. |
| `app/AppWorkspacePrimitives.tsx` | Avoid inventing a provider for unavailable history. |
| `app/useAppLayoutState.ts` | Resolve explicit session links before restoring focus. |
| `app/useAppWorkspaceState.ts` | Skip unoffered history pagination. |
| `askedSession.test.ts` | Test requested sessions across partial lists. |
| `askedSession.ts` | Distinguish pending inventory from missing sessions. |
| `askedSessionNotice.tsx` | Keep the requested conversation visible while resolving its ID. |
| `auth/ExternalSignInButton.tsx` | Respect the service worker during sign-in handoff. |
| `auth/ProductAccountMenu.tsx` | Report sign-out failures to the current person. |
| `auth/ProductAuthGate.tsx` | Handle service authentication separately from recent-auth challenges. |
| `auth/ProductLoginPage.tsx` | Explain the last sign-in refusal. |
| `auth/ProductRecentAuthSheet.tsx` | Avoid starting an unsupported reauthentication path. |
| `auth/authTypes.ts` | Resolve only the signed-in person's display name. |
| `auth/nativeOidcFlow.ts` | Skip native OIDC when the service owns sign-in. |
| `auth/probeLater.ts` | Retry a delayed sign-in probe when the connection returns. |
| `auth/sessionProtection.test.ts` | Test service identity handling in session protection. |
| `auth/sessionProtection.ts` | Use the service identity for protected sessions. |
| `authNavigation.test.ts` | Test navigation across service sign-in. |
| `authNavigation.ts` | Route service sign-in outside the legacy app shell. |
| `authoredSendGate.ts` | Coordinate authored sends with the pending decision. |
| `automations/AutomationDeepLinkDialog.tsx` | Block unoffered automation deep links. |
| `bootSnapshot.ts` | Exclude unstyled snapshots from restored reading state. |
| `btw/BtwContent.tsx` | Explain side-question availability in the empty state. |
| `btw/DesktopBtwPanel.tsx` | Gate the desktop side panel on the session offer. |
| `btw/MobileBtwSheet.tsx` | Gate the mobile side sheet on the session offer. |
| `btw/btw.test.ts` | Test side questions against presented session state. |
| `btw/btwActions.ts` | Read side-question capabilities from this session. |
| `btw/liveSide.ts` | Observe side answers without replaying a submission. |
| `btw/useBtwSession.ts` | Bind the panel to the live side operation. |
| `bundleRecovery.ts` | Bound waits for missing page assets. |
| `clientUpdateLifecycle.test.ts` | Test recovery signals after late updates. |
| `cmTheme.ts` | Style held CodeMirror suggestions consistently. |
| `composer/ComposerMobileActionRow.tsx` | Expose held clear, compact and attachment controls. |
| `composer/ComposerMobileCard.tsx` | Use current session offers in the phone card. |
| `composer/ComposerSessionControls.tsx` | Keep an unavailable model picker visible. |
| `composer/ComposerWorkspaceStack.tsx` | Mount pending service controls beside the mobile composer. |
| `composer/TextareaCompletionPopup.tsx` | Announce held completions to assistive technology. |
| `composer/fileSearch.test.ts` | Test service search without legacy requests. |
| `composer/fileSearch.ts` | Adapt file matches to offered workspace search. |
| `composer/sessionCommands.test.ts` | Test worker-specific command discovery. |
| `composer/textareaPickerHelpers.ts` | Carry a hold reason with each suggestion. |
| `composer/useComposerDraftController.ts` | Scope drafts to the session being edited. |
| `composer/useComposerSessionActions.ts` | Respect the worker's compact offer. |
| `composerCompletions.ts` | Prevent accepting held editor completions. |
| `composerSheet/ComposerSheetControls.tsx` | Guard queue pause through the central list. |
| `composerSheet/SessionBehaviorSections.tsx` | Apply session offers to fork settings. |
| `composerSheet/SessionInfoSection.tsx` | Pass session identity to information actions. |
| `composerSheet/SessionProviderSections.tsx` | Respect provider sign-in availability. |
| `controlPlane.test.ts` | Test missing workspace bindings for deleted sessions. |
| `controlPlane.ts` | Remember the selected session separately per tab. |
| `courseDraft.ts` | Key course corrections by session and request. |
| `crashRecovery.ts` | Recover a crashed view without losing session state. |
| `delegation/DelegatedQuestionSheet.tsx` | Bind delegated answers to the child request. |
| `derive.ts` | Keep assistant replies identifiable for message actions. |
| `deriveChunks.ts` | Distinguish unanswered requests after a turn ends. |
| `desktop/DesktopApp.tsx` | Carry service account information into the desktop shell. |
| `desktop/DesktopApprovalDockView.tsx` | Scope approval drafts to the active request. |
| `desktop/DesktopComposerToolbar.tsx` | Resolve desktop toolbar offers per session. |
| `desktop/DesktopEditorFormatRow.tsx` | Allow the common gate to wrap formatting controls. |
| `desktop/DesktopGlobalActions.tsx` | Hold unavailable global extensions in place. |
| `desktop/DesktopPromptCompanionRail.tsx` | Scope companion actions to the current session. |
| `desktop/DesktopPromptWorkbench.tsx` | Install service queue commands in the prompt workbench. |
| `desktop/DesktopStatusLine.tsx` | Read worker usage without extra provider requests. |
| `desktop/DesktopStatusLineView.tsx` | Avoid waiting on unavailable usage reports. |
| `desktop/DesktopTabStripMenus.tsx` | Hold rename actions in tab menus. |
| `desktop/JoinedQueueCommands.tsx` | Bind queue shortcuts to the service session. |
| `desktop/RunConfigurationDialog.tsx` | Apply the fork offer to run settings. |
| `desktop/RunConfigurationDialogView.tsx` | Explain unavailable configuration options. |
| `desktop/artifacts/useArtifactPaneController.ts` | Prevent unsupported file pinning in the artifact pane. |
| `desktop/attention/ApprovalCardParts.tsx` | Keep approval text under its request key. |
| `desktop/attention/DesktopAttentionRequestCard.tsx` | Disable submission while the answer is pending. |
| `desktop/attention/DesktopCallCleanup.tsx` | Apply service availability to call cleanup. |
| `desktop/attention/attentionAnswers.ts` | Route course corrections through the authored send path. |
| `desktop/attention/useApprovalRequestController.ts` | Validate request-specific elicitation before submission. |
| `desktop/attention/useAttentionAnswers.ts` | Submit attention replies through the prompt controller. |
| `desktop/commands/useDesktopCommandRegistry.ts` | Apply held actions to palette and keyboard dispatch. |
| `desktop/docReview/BilingualDocRows.tsx` | Pass source paths to document links. |
| `desktop/docReview/DesktopDocReview.tsx` | Resolve relative links against the reviewed document. |
| `desktop/prompt/PromptPendingList.tsx` | Present service drafts and queued messages distinctly. |
| `desktop/prompt/promptTyping.test.tsx` | Test prompt typing against presented session state. |
| `desktop/prompt/useDesktopPromptController.ts` | Use the active worker's prompt offers. |
| `desktop/prompt/usePromptSessionActions.ts` | Check compact support before dispatch. |
| `desktop/reader/DesktopConversationReader.tsx` | Associate reader actions with service functions. |
| `desktop/reader/useDesktopReaderController.ts` | Enforce held message actions for keyboard dispatch. |
| `desktop/review/DesktopReviewDocument.tsx` | Gate review controls for the agent session. |
| `desktop/review/DesktopReviewNavigator.tsx` | Resolve navigator availability for the chosen session. |
| `desktop/review/ReviewChangesList.tsx` | Account for omitted changes in the review count. |
| `desktop/runConfig/NewSessionFormFields.tsx` | Carry fork source identity through the creation form. |
| `desktop/runConfig/RunConfigCacheConfirm.tsx` | Remove the fork shortcut when the action is held. |
| `desktop/runConfig/RunConfigModal.tsx` | Scope cache and fork decisions to a session. |
| `desktop/shell/resilienceModel.ts` | Report service connectivity during reconnection. |
| `desktop/sidebar/DesktopNavigatorTitle.tsx` | Explain held navigator destinations. |
| `desktop/tiling/DesktopTilingWorkStage.tsx` | Handle missing provider identity on the work stage. |
| `desktop/tiling/DesktopWorkTabStrip.tsx` | Label the review surface separately from Code. |
| `desktop/tiling/StageArtifactPane.tsx` | Suppress unsupported file pins in staged artifacts. |
| `desktop/tiling/useCockpitCommands.ts` | Defer to the Artifacts file switcher on its shortcut. |
| `desktop/tiling/usePinnedStageRoutes.ts` | Open file references from pinned tabs. |
| `desktop/useDesktopSessionActions.tsx` | Check the worker offer before compacting from desktop. |
| `desktop/useDesktopStoreControllers.ts` | Include retained service drafts in desktop state. |
| `documents/DocumentNotifications.tsx` | Mark unavailable undo actions in notifications. |
| `documents/navigation.ts` | Guard document deep links by page availability. |
| `draftStore.test.ts` | Test draft survival across page versions. |
| `draftStore.ts` | Keep service drafts separate from legacy drafts. |
| `elicitation.ts` | Enforce the service answer length and persistence rules. |
| `elicitationBrowserConformance.tsx` | Exercise request-scoped forms in a browser. |
| `evals/EvalsLazy.tsx` | Skip unavailable evaluation discovery. |
| `evals/route.ts` | Guard evaluation hashes before routing. |
| `joinedAnswers.fixture.json` | Share recorded form inputs with the isolated Web tests. |
| `joinedAnswers.test.tsx` | Test pending answers and sensitive fields with recorded forms. |
| `joinedControls.test.ts` | Test independent upload and steering offers. |
| `joinedOffers.ts` | Read optional session capabilities without defaulting them on. |
| `joinedSession.test.tsx` | Test action menus for service sessions on both layouts. |
| `joinedSession.ts` | Identify service ownership even if the provider is unavailable. |
| `localStorageInventory.txt` | Document the tab choice and service draft storage keys. |
| `main.tsx` | Install service guards at page startup. |
| `mobile/appPagerMotion.test.ts` | Test agent-only paging for service sessions and drafts. |
| `mobile/review/DocumentLoadErrorView.tsx` | Explain access refusal when a document cannot load. |
| `mobile/review/ReviewBottomChrome.tsx` | Mark review actions using the current session. |
| `mobile/review/ReviewChanges.tsx` | Report hidden changes alongside visible files. |
| `mobile/review/ReviewContextButton.tsx` | Forward service availability to the context button. |
| `mobile/review/ReviewModeSwitcher.tsx` | Choose review modes using session capabilities. |
| `mobile/review/ReviewRepositoryControls.tsx` | Hold unsupported repository commands in place. |
| `mobile/review/ReviewSelectionBar.tsx` | Guard actions on selected changes. |
| `mobile/review/ReviewWorkspaceBody.tsx` | Describe the actual base of comparison. |
| `mobile/review/reviewContextLayout.test.ts` | Test the context button with availability marks. |
| `mobile/review/useReviewEditorState.ts` | Resolve editor state against current session identity. |
| `mobile/shell/MobileProductShell.tsx` | Read the active session when choosing mobile actions. |
| `moduleRecovery.test.ts` | Exercise recovery after a page module fails to load. |
| `outgoingDeliveryBrowserConformance.tsx` | Exercise delivery with the current session state. |
| `permissionRecord.test.tsx` | Test permission history with session-specific outcomes. |
| `permissionVerdict.test.ts` | Test closed requests with no answer. |
| `permissionVerdict.ts` | Distinguish unanswered service requests from explicit decisions. |
| `pinnedDocs/DocRefHost.tsx` | Publish stable routes for document links. |
| `pinnedDocs/MobileDocRefHost.tsx` | Open file references from mobile documents. |
| `pinnedDocs/hostContext.ts` | Define the host callback for opening a file link. |
| `pinnedDocs/navigation.ts` | Block unavailable pin deep links. |
| `pinnedDocs/usePinMessageAction.ts` | Use reply positions when pinning service messages. |
| `protocol.ts` | Carry per-session offers and queue outcomes in page state. |
| `questionDraft.ts` | Scope answer drafts by session and request. |
| `queueEdit.test.ts` | Test edits against service queue state. |
| `queueEdit.ts` | Bind waiting prompt edits to the original operation. |
| `queueMutationCommand.ts` | Preserve the reason a queued prompt was retained. |
| `queueWire.ts` | Decode wait reasons from service queue rows. |
| `readingParts.test.ts` | Test recovery of delayed reading assets. |
| `readingParts.ts` | Wait for complete reading assets before importing on WebKit. |
| `readingSettings.ts` | Handle a failed background reading preset load. |
| `rename/renameTargets.ts` | Guard rename targets before opening the editor. |
| `replica.ts` | Carry held prompt reasons in the local replica. |
| `review/codeApi.ts` | Carry omitted file counts from the Machine. |
| `review/gitReviewModel.ts` | Include changes outside the staged and unstaged sets. |
| `review/reviewCompareModel.ts` | Honor the supplied default comparison base. |
| `reviewDirectoryDefault.ts` | Avoid assuming a local directory for a remote session. |
| `service/HeldAccountPanels.tsx` | Show account holds without mounting unsupported actions. |
| `service/HeldSection.tsx` | Keep unavailable sections visible with their reason. |
| `service/OptionGate.tsx` | Map configuration options to the central action list. |
| `service/PiUsage.test.ts` | Test usage from reported provider data. |
| `service/PiUsage.tsx` | Display usage only when the worker supplies it. |
| `service/ReviewCalls.tsx` | Offer reviews using available reviewers. |
| `service/ServiceGate.tsx` | Mark held controls for accessible focus and explanation. |
| `service/ServiceHint.tsx` | Apply one disabled appearance and one reason tooltip. |
| `service/ServiceQuestion.tsx` | Bind service questions to their pending request. |
| `service/accountHold.ts` | Detect when only the account holder can proceed. |
| `service/fileLinks.test.ts` | Test file references without capturing normal URLs. |
| `service/fileLinks.ts` | Resolve answer links inside the selected workspace. |
| `service/heldCommand.ts` | Block held commands across keyboard and palette routes. |
| `service/manageSession.ts` | Bind session changes to the service operation. |
| `service/savedDrafts.ts` | Expose texts kept without sending them. |
| `service/serviceFunctions.test.ts` | Test the central availability rules. |
| `service/serviceFunctions.ts` | Decide all action holds from service and session offers. |
| `service/serviceGuard.ts` | Stop input on held actions and expose why. |
| `service/serviceNotices.ts` | Track device notice registration and availability. |
| `service/serviceProviderChoices.ts` | Use offered provider presets in new sessions. |
| `service/serviceProviderMarks.ts` | Read provider marks without legacy discovery. |
| `service/serviceRow.ts` | Project service session status for page consumers. |
| `service/sessionOffers.ts` | Subscribe to the current session's advertised actions. |
| `service/signInAnswer.test.ts` | Test sign-in refusal messages. |
| `service/signInAnswer.ts` | Translate sign-in failures into actionable feedback. |
| `service/startRetry.ts` | Require an explicit retry or resume after a failed start. |
| `service/useServiceSettings.ts` | Subscribe to service settings and reported worker usage. |
| `serviceWorkerShell.test.ts` | Test the offline shell and update recovery. |
| `sessionFocusLifecycle.ts` | Follow the resolved session when changing focus. |
| `sessionFolders.ts` | Support moving folder contents to the top level. |
| `sessionHibernate.test.ts` | Test hibernation availability with service session states. |
| `sessionHibernate.ts` | Check the session offer before allowing hibernation. |
| `sessionOverview.test.ts` | Test reported session location and availability. |
| `sessionOverview.ts` | Include the service's session location in the overview. |
| `sessionResume.test.tsx` | Test explicit resume controls. |
| `sessionSettingsOpen.ts` | Refuse unoffered fork settings before navigation. |
| `sessions/CreateSessionDialog.tsx` | Choose initial access when creating a session. |
| `sessions/DesktopSidebarFolderActions.tsx` | Gate folder commands in the desktop sidebar. |
| `sessions/DesktopSidebarRowChrome.tsx` | Scope fork and row actions to their session. |
| `sessions/SessionListFolderMenus.tsx` | Explain folder removal without implying trash recovery. |
| `sessions/SessionListMenus.tsx` | Attach central holds to the existing session menu. |
| `sessions/SessionListOverlays.tsx` | Open the service folder removal confirmation. |
| `sessions/SessionListRows.tsx` | Label unavailable history in the session list. |
| `sessions/createSessionSubmit.ts` | Submit the selected access mode with creation. |
| `sessions/sessionChildGroups.ts` | Avoid assuming legacy child groups for service sessions. |
| `sessions/useDeferredSidebarOrder.ts` | Retain unread state through deferred reordering. |
| `sessions/useSessionListCommands.ts` | Check held row actions before executing commands. |
| `sessions/useSessionListState.ts` | Compute menu state for the selected row. |
| `settings/DesktopSettingsPrimitives.tsx` | Apply service holds to desktop settings entries. |
| `settings/MobileSettingsRoutesView.tsx` | Avoid probing unavailable mobile destinations. |
| `settings/ResourceCards.tsx` | Skip the legacy resource inventory on this service. |
| `settings/ServiceAbout.tsx` | Show the page and service revisions. |
| `settings/ServiceAccounts.tsx` | Manage only the selected provider account. |
| `settings/ServiceCapacity.tsx` | Show capacity and occupying sessions. |
| `settings/SettingsMachinesPanel.tsx` | Reuse Machine headers with read-only service data. |
| `settings/WorkerUsage.tsx` | Show actual worker usage with its reading time. |
| `settings/v4/DesktopSettingsCenter.tsx` | Route service account settings before mounting legacy readers. |
| `settings/v4/EditorKeys.tsx` | Hold unavailable translation shortcuts. |
| `settings/v4/OperationalSections.tsx` | Choose reported worker usage for service settings. |
| `settings/v4/Section8Account.tsx` | Display only the current person's account label. |
| `settings/v4/SettingsCard.tsx` | Retain held settings cards with an explanation. |
| `settings/v4/SettingsCenterChrome.tsx` | Avoid competing tooltips for held sections. |
| `settings/v4/settingsSearch.ts` | Avoid unsupported subscription searches. |
| `settings/v4/useSettingsKeys.ts` | Keep held entries reachable by keyboard. |
| `standaloneBrowser/BrowserSection.tsx` | Leave the browser section visible when unavailable. |
| `standaloneBrowser/route.ts` | Block unsupported browser deep links. |
| `standaloneBrowser/store.ts` | Avoid browser state requests without an offer. |
| `store/inbound.ts` | Track complete and partial inventory separately. |
| `store/queueActions.ts` | Send only against a confirmed session list. |
| `store/queueCore.ts` | Protect committing prompt previews. |
| `store/queueDelivery.test.ts` | Test queue delivery across service recovery. |
| `store/queueParking.ts` | Keep the original failure reason when parking a prompt. |
| `store/queueRecovery.ts` | Restore retained prompts with their reason. |
| `store/replica.ts` | Preserve held prompts during replica updates. |
| `store/state.ts` | Start with pending service inventory. |
| `store/types.ts` | Represent inventory completeness and prompt outcomes. |
| `store/workspace.ts` | Publish Review readiness with session inventory. |
| `supervisor/SessionSupervisorSettings.tsx` | Avoid mounting an unsupported supervision reader. |
| `surfaceLoad.test.ts` | Test load recovery across delayed assets. |
| `surfaceLoad.ts` | Bound waits for unavailable page surfaces. |
| `syncStatus.ts` | Report sequential synchronization progress. |
| `tabChoice.test.ts` | Remember focus independently in each tab. |
| `tasks/TaskResultReader.tsx` | Guard stop actions from the result reader. |
| `tasks/TaskRoster.tsx` | Hold unsupported cleanup in the task roster. |
| `tasks/unifiedTasks.ts` | Refresh live worker tasks without duplicate legacy entries. |
| `tasks/useBoundStopConfirm.ts` | Check stop availability before confirmation. |
| `transcript/TranscriptBubbleViews.tsx` | Open linked workspace files through the document host. |
| `transcript/TranscriptRecoveryPrimitives.tsx` | Scope recovery controls to the affected session. |
| `transcript/TranscriptRecoveryViews.tsx` | Offer explicit recovery only when available. |
| `trashFeedback.ts` | Respect service-specific trash refusals. |
| `trashModel.test.ts` | Test retention without automatic expiration. |
| `trashModel.ts` | Keep retained sessions out of automatic deletion. |
| `turnRecovery.test.ts` | Test recovery after interrupted turns. |
| `ui/primitives/ContextDock.tsx` | Expose hold reasons on dock actions. |
| `ui/tooltip/LayerTTooltip.tsx` | Defer to the common tooltip for held controls. |
| `ui/tooltip/heldControl.ts` | Share hold state with nested tooltip providers. |
| `ui/workbench/CacheImpact.tsx` | Show why the fork alternative is unavailable. |
| `ui/workbench/ChoiceMenu.tsx` | Keep held choices visible with their reasons. |
| `ui/workbench/choiceMenuKeys.ts` | Prevent keyboard selection of held choices. |
| `useBackgroundTasks.ts` | Prefer offered worker activity to duplicate task sources. |
| `useCardAccess.ts` | Skip unavailable resource access checks. |
| `useCompactionContext.ts` | Use the reported context usage for compaction. |
| `workspaceBinding.ts` | Avoid binding a service session to a guessed workspace. |
