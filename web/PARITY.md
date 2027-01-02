# Web migration exceptions

Compared with main at 444e09200a. Paths are relative to web/src.

| File | Why it differs |
| --- | --- |
| `Markdown.tsx` | Keep the last readable conversation while Markdown loads. |
| `auth/ExternalSignInButton.tsx` | Wait for the worker and show a failed Cardea handoff. |
| `auth/ProductAuthGate.tsx` | Retry status probes after reconnect and reject stale authorization. |
| `auth/ProductSessionCapacityPanel.tsx` | Show signed-in browsers and lead to Cardea for verification. |
| `auth/ProductRecentAuthSheet.tsx` | Use the issuer for renewed sign-in. |
| `auth/authTypes.ts` | Accept the service sign-in route and avoid inventing account metadata. |
| `auth/nativeOidcFlow.ts` | Keep the service sign-in in its current browser. |
| `auth/probeLater.ts` | Resume delayed authentication probes and consume sign-in errors once. |
| `auth/sessionProtection.ts` | Only show confirmed sign-in deadlines for Cardea. |
| `desktop/attention/attentionRequests.ts` | Draw the name of a Machine on an approval or question, not its ID, and list the extension requests of agents. |
| `Composer.tsx` | Show and answer the extension requests of agents beside approvals. |
| `InstallRequestOverlay.tsx` | Show and answer the extension requests of agents beside approvals. |
| `composer/ComposerWorkspaceStack.tsx` | Show and answer the extension requests of agents beside approvals. |
| `composer/useComposerStoreSlices.ts` | Show and answer the extension requests of agents beside approvals. |
| `desktop/DesktopApprovalDockView.tsx` | Show and answer the extension requests of agents beside approvals. |
| `desktop/DesktopComposer.tsx` | Show and answer the extension requests of agents beside approvals. |
| `desktop/attention/DesktopAttentionRequestCard.tsx` | Show and answer the extension requests of agents beside approvals. |
| `desktop/attention/RequestKindGlyph.tsx` | Show and answer the extension requests of agents beside approvals. |
| `desktop/attention/attentionQueue.ts` | Show and answer the extension requests of agents beside approvals. |
| `desktop/attention/useAttentionAnswers.ts` | Show and answer the extension requests of agents beside approvals. |
| `desktop/attention/useAttentionSources.ts` | Show and answer the extension requests of agents beside approvals. |
| `desktop/prompt/useDesktopPromptController.ts` | Show and answer the extension requests of agents beside approvals. |
| `installRequest.ts` | Show and answer the extension requests of agents beside approvals. |
| `desktop/tiling/useCockpitCommands.ts` | Use the review switcher fallback to prevent Alt+K F crashes in Plan and Artifacts. |
| `sessionExecution.ts` | Draw the name of a Machine beside its unchanged ID. |
| `storeTimeline.ts` | Preserve raw sequence positions to deduplicate overlapping replies on reconnect. |
| `authNavigation.ts` | Coordinate sign-in navigation with the controlling worker. |
| `backgroundWorkModel.ts` | Tell the name of a Machine in the hint of a call, not its ID. |
| `bootSnapshot.ts` | Preserve readable content during the first load. |
| `bundleRecovery.ts` | Recover a failed application bundle. |
| `clientUpdateLifecycle.test.ts` | Check delayed startup and the worker update listener. |
| `crashRecovery.ts` | Recover the last usable shell on a failed load. |
| `localStorageInventory.txt` | Register the startup and crash recovery messages, the way back from a fresh sign-in and the tab restored by the adapter. |
| `main.tsx` | Register the worker after a deferred start and detect stalled surface imports. |
| `moduleRecovery.test.ts` | Check shell recovery after stalled and deferred imports. |
| `readingParts.ts` | Load the Markdown renderer separately from the first screen. |
| `serviceWorkerShell.test.ts` | Test worker cache and recovery messages. |
| `surfaceLoad.ts` | Detect a stalled application import after cached parts are available. |
| `protocol.ts` | Carry the optional plain-text reason for keeping a session in Trash, and the number of open extension requests. |
| `TrashItemDetails.tsx` | Show the same Machine name as the session list. Explain why automatic deletion is paused and retain the backup warning for legacy sessions. |

Outside web/src, `web/lazyParts.ts` wraps every `import()` at build time, so the
views that load later need no exception of their own.
