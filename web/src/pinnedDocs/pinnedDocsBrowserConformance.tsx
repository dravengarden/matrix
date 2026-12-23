import { Box } from "@mui/material";
import { useEffect, useRef, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { classifySurface } from "../surface/profile";
import { SurfaceScope } from "../surface/SurfaceProfile";
import { DesktopNavigator } from "../desktop/sidebar/DesktopNavigator";
import { DesktopStageContext, useDesktopStage } from "../desktop/tiling/stageContext";
import { useDesktopStageController } from "../desktop/tiling/useDesktopStageController";
import { DesktopCockpitCommands } from "../desktop/tiling/DesktopCockpitCommands";
import { DesktopTilingWorkStage } from "../desktop/tiling/DesktopTilingWorkStage";
import { AppCockpitMainPaneBody } from "../desktop/tiling/CockpitMainPane";
import { DesktopPinnedDocPill } from "../desktop/tiling/DesktopPinnedDocPill";
import { DesktopTabStrip } from "../desktop/DesktopTabStrip";
import { useAppDesktopTabsAndVisits } from "../app/useAppDesktopTabs";
import { isMac } from "../platform";
import {
  annotationKey,
  writeAnnotations,
  type ReadingMode,
} from "../desktop/docReview/annotations";
import { AgentsGroupContext } from "../desktop/tiling/agentsContext";
import { useAgentsGroupController } from "../desktop/tiling/useAgentsGroupController";
import type { Envelope, SessionMeta } from "../protocol";
import type {
  AdvertisedRecognizersResponse,
  PatchPinnedDoc,
  PinnedDocCard,
  SessionPinnedDoc,
} from "../api/pinnedDocsApi";
import { rt, setInteractiveState } from "../store/state";
import { pinnedDocId, pinnedDocKey } from "./model";
import { openStandalonePinnedDoc, openMobileDoc } from "./navigation";
import { MobilePinnedDocSheetHost } from "./MobilePinnedDocSheetHost";
import { MobileDocRefHost } from "./MobileDocRefHost";
import { NoticeRow } from "../NoticeRow";
import {
  PIN_ID,
  PIN_SESSION,
  PIN_FOLDER,
  PIN_TEXT,
  pinnedDoc,
  pinnedDetail,
} from "./pinnedDocs.fixture";
import type { SpecFileSnapshot } from "../api/specReviewApi";
import type { TranslationBlock } from "../api/docTranslationApi";

const SESSION: SessionMeta = {
  id: PIN_SESSION,
  title: "Origin session",
  cwd: "/fixture",
  provider: "codex",
  status: "exited",
};
const CHILD: SessionMeta = {
  ...SESSION,
  id: "fixture-pin-child",
  title: "Folded review origin",
  sidebar_parent_id: PIN_SESSION,
};
const SESSIONS = [SESSION, CHILD];
const PARENTS = new Map([[CHILD.id, SESSION.id]]);
const CHILD_PIN = pinnedDoc({
  id: "doc-c1h2d345",
  session_id: CHILD.id,
  title: "Folded child's review",
  message_id: "child-message",
});
const CHILD_TIMELINE: Envelope[] = [
  {
    session_id: CHILD.id,
    seq: 1,
    kind: "update",
    update: {
      sessionUpdate: "agent_message_chunk",
      messageId: "child-message",
      content: {
        type: "text",
        text: "Review from the folded conversation. Review " + CHILD_PIN.id,
      },
    },
  },
];
const SPEC_ID = "doc-spec1234";
const PINNED_SPEC = pinnedDoc({
  id: SPEC_ID,
  source_kind: "vasco_spec",
  title: "Active Vasco spec",
  change_id: "chg-k9m2p4",
  message_id: null,
  workspace_path: "specs/changes/chg-k9m2p4-reader/spec.md",
  spec_digest: "sha256:" + "c".repeat(64),
  promoted_to_sidebar: false,
});
const CHIP_PIN = pinnedDoc({
  id: "doc-af3146n9",
  title: "Transcript review proposal",
  promoted_to_sidebar: false,
  sidebar_folder_id: "",
});
const QUOTED_DIGEST = "sha256:" + CHIP_PIN.snapshot_sha;
const RESOURCE_URI = "https://github.com/fixture/repo/pull/42";
const CHIP_SPEC_DIR = "specs/changes/chg-m4n5p6-chip";
const CHIP_SPEC_PIN = pinnedDoc({
  id: "doc-chspec12",
  source_kind: "vasco_spec",
  title: "Chip Vasco spec",
  change_id: "chg-m4n5p6",
  message_id: null,
  workspace_path: `${CHIP_SPEC_DIR}/spec.md`,
  spec_digest: "sha256:" + "d".repeat(64),
  promoted_to_sidebar: false,
  sidebar_folder_id: "",
});
const RESOURCE_PIN = pinnedDoc({
  id: "doc-a9b8c7d6",
  title: "Plugin resource review",
  source_kind: "plugin_resource",
  resource_uri: RESOURCE_URI,
  resource_plugin_id: "github",
  resource_kind: "pull_request",
  resource_key: "42",
  message_id: null,
  promoted_to_sidebar: false,
  sidebar_folder_id: "",
});
const RECOGNIZERS: AdvertisedRecognizersResponse = {
  recognizers: [
    {
      id: "github-pr",
      plugin_id: "github",
      label: "PR",
      kind: "uri",
      scheme: "https",
      segments: [
        ...["github.com", "fixture", "repo", "pull"].map((value) => ({
          type: "literal" as const,
          value,
        })),
        { type: "var", name: "id", class: "uint" },
      ],
      companion_token: "sha256_hex64",
    },
    {
      id: "vasco-change-dir",
      plugin_id: "vasco",
      label: "Vasco change spec",
      kind: "workspace_path",
      segments: [
        { type: "literal", value: "specs" },
        { type: "literal", value: "changes" },
        { type: "var", name: "change_dir", class: "slug", prefix: "chg-" },
      ],
      companion_token: "sha256_hex64",
    },
  ],
  scan_cap_bytes: 64 * 1024,
};
const CARD: PinnedDocCard = {
  kind: "_cowboy.doc_card",
  doc_id: PIN_ID,
  session_id: PIN_SESSION,
  source_kind: "session_message",
  title: "Agent proposal",
  title_source: "agent",
  summary: "Summary from the agent",
  revision_label: "Revision 1",
  spec_digest: null,
  spec_state: null,
  workspace_path: null,
  change_id: null,
  message_id: "message-one",
  request_feedback: true,
  presented_by: "agent",
};
const WIDGET = {
  sessionUpdate: "notice",
  title: "Worker references",
  _cowboy: {
    widget: {
      widgetId: "w-ref",
      handle: "ref",
      revision: 1,
      stateVersion: 1,
      closed: false,
      document: {
        schema: "cowboy.widget/1",
        title: "Workspace references",
        root: {
          type: "stack",
          children: [
            {
              type: "button",
              id: "open-file",
              label: "Open Markdown file",
              action: { kind: "open", to: { kind: "file", path: "README.md" } },
            },
            {
              type: "link",
              label: "Pinned spec link",
              to: { kind: "pinned_doc", doc_id: SPEC_ID },
            },
            { type: "file", path: "README.md", summary: "Documentation" },
            {
              type: "button",
              id: "open-doc",
              label: "Open pinned document",
              action: { kind: "open", to: { kind: "pinned_doc", doc_id: PIN_ID } },
            },
          ],
        },
      },
    },
  },
};
const TIMELINE: Envelope[] = [
  {
    session_id: PIN_SESSION,
    seq: 1,
    kind: "update",
    update: {
      sessionUpdate: "agent_message_chunk",
      messageId: "message-one",
      content: {
        type: "text",
        text:
          PIN_TEXT +
          "\n\nReview " +
          CHIP_PIN.id +
          " (digest " +
          QUOTED_DIGEST +
          ").\n\nResource: `" +
          RESOURCE_URI +
          "`.\n\nSpec dir: `" +
          CHIP_SPEC_DIR +
          "/`.",
      },
    },
  },
  {
    session_id: PIN_SESSION,
    seq: 2,
    kind: "update",
    update: { sessionUpdate: "notice", title: CARD.title, _cowboy: { doc_card: CARD } },
  },
  { session_id: PIN_SESSION, seq: 3, kind: "update", update: WIDGET },
] as Envelope[];
const folders = {
  folders: [{ id: PIN_FOLDER, name: "Review folder", parent: null, position: 0, project: null }],
  placement: {},
};
const NOOP = () => {};
const sleep = (ms = 25) => new Promise<void>((resolve) => setTimeout(resolve, ms));
function check(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}
async function until(condition: () => unknown, message: string) {
  const start = performance.now();
  while (!condition()) {
    if (performance.now() - start > 7000) throw new Error(message);
    await sleep();
  }
}
function clickText(label: string, root: ParentNode = document) {
  const control = [...root.querySelectorAll<HTMLElement>("button, [role='button']")].find(
    (element) =>
      element.textContent?.trim().startsWith(label) || element.getAttribute("aria-label") === label,
  );
  check(control, "Control missing: " + label);
  control.click();
}
function press(key: string, init: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", {
    key,
    code: key === " " ? "Space" : /^[a-z]$/i.test(key) ? "Key" + key.toUpperCase() : key,
    shiftKey: /^[A-Z]$/.test(key),
    bubbles: true,
    cancelable: true,
    ...init,
  });
  flushSync(() => (document.activeElement ?? document.body).dispatchEvent(event));
}
function focusReview() {
  const reader = document.querySelector<HTMLElement>("[data-ui-doc-review]");
  check(reader, "Review missing");
  reader.focus({ preventScroll: true });
  return reader;
}

function jump(direction: -1 | 1) {
  press(direction === 1 ? "_" : "-", {
    code: "Minus",
    altKey: !isMac,
    ctrlKey: isMac,
    shiftKey: direction === 1,
  });
}

const standaloneReview = (id: string) =>
  document.querySelector(
    `[data-cockpit-standalone] [data-pinned-review-id="${id}"] [data-ui-doc-review]`,
  );
// A review opened from its session: a tab of that session's own stage, never
// the standalone Doc workspace item.
const sessionReview = (id: string) => {
  const review = document.querySelector(
    `[data-desktop-stage-pane] [data-pinned-review-id="${id}"] [data-ui-doc-review]`,
  );
  return review && !review.closest("[data-cockpit-standalone]") ? review : null;
};
const transcript = () =>
  document.querySelector("[data-desktop-stage-pane='1'] [data-ui-conversation-reader]");
const chipRow = () => document.querySelector("[data-transcript-review-chips]");

async function backToTranscript() {
  focusReview();
  await sleep(50);
  jump(-1);
  await until(transcript, "Jump back did not restore the transcript");
}

function fixtureTransport(fallback: typeof fetch) {
  const docs = new Map<string, SessionPinnedDoc>([
    [PIN_ID, pinnedDoc()],
    [CHILD_PIN.id, CHILD_PIN],
    [CHIP_PIN.id, CHIP_PIN],
  ]);
  const patches: PatchPinnedDoc[] = [];
  const creates: Record<string, unknown>[] = [];
  let reloads = 0;
  const spec: SpecFileSnapshot = {
    path: PINNED_SPEC.workspace_path!,
    text: "# Active spec\n\nCanonical requirements.",
    digest: PINNED_SPEC.spec_digest,
    blob_oid: "d".repeat(40),
    truncated: false,
    spec_meta: {
      id: PINNED_SPEC.change_id!,
      title: "Active Vasco spec",
      kind: "feature",
      areas: [],
      targets: [],
    },
    derived_state: "Draft",
    approved_blob: null,
  };
  const detail = (doc: SessionPinnedDoc) =>
    pinnedDetail(doc, doc.source_kind === "vasco_spec" ? { spec, text: spec.text } : {});
  const transport: typeof fetch = async (input, init) => {
    const url = new URL(String(input), location.origin);
    const path = url.pathname;
    const method = init?.method ?? "GET";
    if (path === "/api/pinned-docs")
      return Response.json({ docs: [...docs.values()].filter((doc) => doc.promoted_to_sidebar) });
    if (path === "/api/review-recognizers") return Response.json(RECOGNIZERS);
    if (path === `/api/sessions/${CHILD.id}/pinned-docs`)
      return Response.json({ docs: [CHILD_PIN], active_spec_id: null });
    if (path === `/api/sessions/${PIN_SESSION}/pinned-docs`) {
      if (method === "POST") {
        const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
        creates.push(body);
        const resourceUri =
          (body.source as { kind?: string; uri?: string } | undefined)?.kind === "resource"
            ? (body.source as { uri?: string }).uri
            : undefined;
        const doc =
          resourceUri === CHIP_SPEC_DIR
            ? CHIP_SPEC_PIN
            : resourceUri
              ? RESOURCE_PIN
              : body.source_kind === "vasco_spec"
                ? PINNED_SPEC
                : pinnedDoc({
                    id: "doc-new12345",
                    title: "Manually pinned reply",
                    promoted_to_sidebar: false,
                    sidebar_folder_id: "",
                    message_id: body.message_id as string,
                  });
        docs.set(doc.id, doc);
        return Response.json(detail(doc), { status: 201 });
      }
      return Response.json({
        docs: [...docs.values()].filter(
          (doc) =>
            doc.session_id === PIN_SESSION && doc.status === "active" && doc.trashed_at_ms === null,
        ),
        active_spec_id: PINNED_SPEC.change_id,
      });
    }
    const pin = /^\/api\/pinned-docs\/([^/]+)(\/reload)?$/.exec(path);
    if (pin) {
      const doc = docs.get(pin[1]!);
      if (!doc) return Response.json({ error: "Missing pin" }, { status: 404 });
      if (method === "PATCH") {
        const patch = JSON.parse(String(init?.body)) as PatchPinnedDoc;
        patches.push(patch);
        const { trashed, ...fields } = patch;
        const next = {
          ...doc,
          ...fields,
          ...(trashed !== undefined ? { trashed_at_ms: trashed ? Date.now() : null } : {}),
        };
        docs.set(doc.id, next);
        return Response.json(next);
      }
      if (method === "DELETE") {
        docs.delete(doc.id);
        return new Response(null, { status: 204 });
      }
      if (method === "POST" && pin[2]) reloads++;
      return Response.json(detail(doc));
    }
    if (path.endsWith("/specs/file")) return Response.json(spec);
    if (path.endsWith("/specs"))
      return Response.json({
        available: true,
        vasco_version: "1",
        diagnostic: null,
        pinned_spec_id: null,
        active_spec_id: null,
        worktree_changes: [
          {
            id: PINNED_SPEC.change_id,
            title: PINNED_SPEC.title,
            kind: "feature",
            areas: [],
            targets: [],
            dir: "specs/changes/chg-k9m2p4-reader",
            path: PINNED_SPEC.workspace_path,
            state: "Draft",
            digest: PINNED_SPEC.spec_digest,
            touched: true,
          },
        ],
        active_changes: [],
        living_specs: [],
        closed_snapshot: null,
      });
    if (path.endsWith("/artifacts/file"))
      return Response.json({
        encoding: "utf8",
        path: "README.md",
        name: "README.md",
        text: "# Workspace Markdown\n\nOpen via widget.",
        size: 44,
        truncated: false,
        mtime_ms: 100,
      });
    if (path.endsWith("/doc-translation/cached"))
      return Response.json({ provider_model: "fixture/translation", results: [] });
    if (path.endsWith("/doc-translation/blocks")) {
      const { blocks } = JSON.parse(String(init?.body)) as { blocks: TranslationBlock[] };
      return Response.json({
        provider_model: "fixture/translation",
        results: blocks.map((block) => ({
          id: block.id,
          block_hash: block.block_hash,
          status: "verified",
          translated_md: block.en_markdown,
        })),
      });
    }
    return fallback(input, init);
  };
  return {
    docs,
    patches,
    creates,
    get reloads() {
      return reloads;
    },
    transport,
  };
}

const picks: string[] = [];
function pick(key: string, mode?: ReadingMode) {
  picks.push(key);
  const id = pinnedDocId(key);
  if (id) openStandalonePinnedDoc(id, mode);
  else globalThis.location.hash = "";
}

function StageFixtureContent({ nav }: { nav: ReturnType<typeof useAppDesktopTabsAndVisits> }) {
  const stage = useDesktopStage();
  const agents = useAgentsGroupController(PIN_SESSION);
  const draftBeforeLeave = useRef(async () => {});
  return (
    <AgentsGroupContext.Provider value={agents}>
      <DesktopCockpitCommands onNewSession={NOOP} onOpenSettings={NOOP} recent={nav.desktopRecent}>
        <Box sx={{ display: "flex", flexDirection: "column", flex: 1, minWidth: 0, minHeight: 0 }}>
          <Box sx={{ display: "flex", height: 36 }}>
            <DesktopTabStrip
              unified
              items={nav.desktopTabItems}
              currentKey={nav.workspaceItemKey}
              visits={nav.desktopVisitKeys}
              exists={nav.workspaceItemExists}
              onOpen={stage.nav.pick}
              onRename={NOOP}
            />
            {stage.root && <DesktopPinnedDocPill />}
          </Box>
          <Box sx={{ display: "flex", flex: 1, minHeight: 0 }}>
            <Box
              data-desktop-pane="sessions"
              data-desktop-region="sessions.list"
              tabIndex={-1}
              sx={{ width: 270, display: "flex", flexDirection: "column", minHeight: 0 }}
            >
              <DesktopNavigator
                sessions={SESSIONS}
                drafts={[]}
                activeId={stage.rootKey}
                loaded
                desktop
                onPick={stage.nav.pick}
                onDraftAction={NOOP}
                onNew={NOOP}
                onRequestDelete={NOOP}
                onRequestInfo={NOOP}
                onRequestReload={NOOP}
                onRequestRename={NOOP}
              />
            </Box>
            {stage.root ? (
              <DesktopTilingWorkStage />
            ) : (
              <AppCockpitMainPaneBody
                sessionsLoaded
                draftRouteId={null}
                draftBeforeLeave={draftBeforeLeave}
                openNewSession={NOOP}
                openSettings={NOOP}
              />
            )}
          </Box>
        </Box>
      </DesktopCockpitCommands>
    </AgentsGroupContext.Provider>
  );
}

function StageFixture() {
  const nav = useAppDesktopTabsAndVisits({
    surface: "desktop",
    sessions: SESSIONS,
    trashedSessions: [],
    sessionsLoaded: true,
    activeId: SESSION.id,
    pendingCreatedSession: null,
    sessionsCollapsed: false,
    draftRoute: { active: false, id: null },
    draftLibrary: { entries: [], error: null, loaded: true },
  });
  const draftBeforeLeave = useRef(async () => {});
  const stage = useDesktopStageController({
    root: nav.active,
    rootKey: nav.workspaceItemKey,
    sessions: SESSIONS,
    parents: PARENTS,
    drafts: [],
    pick,
    selectWorkspaceItem: pick,
    draftBeforeLeave,
    onReload: NOOP,
  });
  useEffect(() => {
    document.title = stage.rootKey ?? "";
  }, [stage.rootKey]);
  return (
    <Box ref={stage.geometry.widthRef} sx={{ display: "flex", flex: 1, minHeight: 0, minWidth: 0 }}>
      <DesktopStageContext.Provider value={stage}>
        <StageFixtureContent nav={nav} />
      </DesktopStageContext.Provider>
    </Box>
  );
}

async function checkTranscriptReviewChip(capture?: () => Promise<void>) {
  await until(chipRow, "Transcript review chip missing");
  const label = "Review " + CHIP_PIN.id;
  check(chipRow()?.textContent?.includes(QUOTED_DIGEST.slice(0, 15)), "Quoted digest missing");
  check(document.querySelector("[data-cockpit-layout='1']"), "Initial layout is not single pane");
  clickText(label, chipRow()!);
  await until(
    () => document.querySelector(`[data-pinned-review-id="${CHIP_PIN.id}"] [data-ui-doc-review]`),
    "Transcript review did not open",
  );
  if (capture) {
    await sleep(150);
    await capture();
  }
  check(
    sessionReview(CHIP_PIN.id) &&
      !standaloneReview(CHIP_PIN.id) &&
      document.querySelector("[data-cockpit-layout='1']") &&
      !transcript(),
    "Transcript review chip did not open in the session's current view",
  );
  check(document.title === PIN_SESSION, "Transcript review left its session for a standalone view");
  check(
    !document.querySelector(`[data-desktop-item="${pinnedDocKey(CHIP_PIN.id)}"]`),
    "Opening a Review promoted it to the sidebar",
  );
  await backToTranscript();
  check(
    document.querySelector("[data-cockpit-layout='1']"),
    "Default review changed the saved session layout",
  );
  await sleep(50);
  jump(1);
  await until(() => sessionReview(CHIP_PIN.id), "Jump forward skipped the session review");

  // The explicit side-by-side action must reuse the same annotation identity.
  writeAnnotations(annotationKey(PIN_SESSION, "reply:message-one", CHIP_PIN.id), [
    {
      id: "chip-note",
      revision: CHIP_PIN.snapshot_sha,
      blockHash: "",
      occurrence: 0,
      section: "Canonical plan",
      quote: "Review this exact proposal.",
      readingMode: "en",
      comment: "Keep this note across views",
      resolved: false,
    },
  ]);
  await until(
    () => sessionReview(CHIP_PIN.id)?.textContent?.includes("Keep this note across views"),
    "Review note missing",
  );
  clickText("Open session beside", focusReview());
  await until(
    () =>
      document
        .querySelector(`[data-desktop-stage-pane='2'] [data-pinned-review-id="${CHIP_PIN.id}"]`)
        ?.textContent?.includes("Keep this note across views"),
    "Explicit split lost the review or its doc-keyed annotation",
  );
  check(transcript(), "Explicit split lost the originating transcript");
  const msg = chipRow()?.closest<HTMLElement>("[data-key][data-desktop-item]");
  check(msg, "Review chip's message row missing");
  msg.click();
  await until(
    () => msg.hasAttribute("data-reader-focused-message"),
    "Review chip message did not acquire the cursor",
  );
  await sleep(50);
  press("o");
  await until(
    () => sessionReview(CHIP_PIN.id) && transcript(),
    "Message-cursor o did not reuse the session's visible review",
  );
  await backToTranscript();
  check(
    document.querySelector("[data-cockpit-layout='1x2']"),
    "Opening from a split changed the saved layout",
  );
  return "Transcript chip click and cursor o open in the session's current view, quoted digest and doc-keyed annotations survive, jump history works; explicit split remains";
}

async function checkPluginResource(mock: ReturnType<typeof fixtureTransport>) {
  await until(
    () => chipRow()?.textContent?.includes("Review PR"),
    "Plugin resource Review chip missing",
  );
  clickText("Review PR", chipRow()!);
  await until(
    () => sessionReview(RESOURCE_PIN.id),
    "Plugin resource chip did not open in the session",
  );
  const created = () =>
    mock.creates.filter(
      (body) => (body.source as { uri?: string } | undefined)?.uri === RESOURCE_URI,
    ).length;
  check(created() === 1, "Plugin resource did not create its canonical pin");
  await backToTranscript();
  clickText("Review PR", chipRow()!);
  await until(
    () => sessionReview(RESOURCE_PIN.id),
    "Existing resource pin did not reopen in the session",
  );
  check(created() === 1, "Plugin resource opened a duplicate pin");
  await backToTranscript();
  check(
    chipRow()?.textContent?.includes("Review Vasco change spec"),
    "Workspace-path plugin Review chip missing",
  );
  clickText("Review Vasco change spec", chipRow()!);
  await until(
    () => sessionReview(CHIP_SPEC_PIN.id),
    "Workspace-path plugin chip did not open the Doc reader in the session",
  );
  const specCreated = () =>
    mock.creates.filter(
      (body) => (body.source as { uri?: string } | undefined)?.uri === CHIP_SPEC_DIR,
    ).length;
  check(specCreated() === 1, "Workspace-path plugin chip did not resolve its canonical pin");
  await backToTranscript();
  clickText("Review Vasco change spec", chipRow()!);
  await until(
    () => sessionReview(CHIP_SPEC_PIN.id),
    "Existing workspace-path spec pin did not reopen in the session",
  );
  check(specCreated() === 1, "Workspace-path plugin chip opened a duplicate pin");
  await backToTranscript();
  return "Plugin resource Review chips (URI and workspace-path directory) resolve or reuse a pin and open the Doc reader in the session";
}

async function checkDesktop(mock: ReturnType<typeof fixtureTransport>) {
  await until(
    () => document.querySelector(`[data-pinned-doc-card="${PIN_ID}"]`),
    "Controller doc card not rendered",
  );
  await until(
    () =>
      document.querySelector("[data-pinned-doc-pill] button[aria-label^='Open Active Vasco spec']"),
    "Passive active spec pill missing",
  );
  document.querySelector<HTMLButtonElement>("[data-pinned-doc-pill] button")!.click();
  await until(
    () =>
      mock.creates.some(
        (body) => body.source_kind === "vasco_spec" && body.change_id === PINNED_SPEC.change_id,
      ),
    "Passive spec pill did not pin the active change",
  );
  await until(
    () => document.querySelector(`[data-pinned-review-id="${SPEC_ID}"] [data-ui-doc-review]`),
    "Passive spec did not open",
  );
  check(sessionReview(SPEC_ID), "Top-bar review did not open in the session's view");
  await backToTranscript();
  const card = document.querySelector(`[data-pinned-doc-card="${PIN_ID}"]`)!;
  check(
    card.textContent?.includes("Agent summary") && card.textContent.includes("Controller:"),
    "Card attribution missing",
  );
  const layout = () =>
    document.querySelector("[data-cockpit-layout]")?.getAttribute("data-cockpit-layout");
  const before = layout();
  clickText("Bilingual", card);
  await until(
    () => sessionReview(PIN_ID)?.getAttribute("data-doc-reading-mode") === "bilingual",
    "Bilingual card did not open in the session in the requested reading mode",
  );
  check(layout() === before, "Bilingual card changed the session's layout");
  // The pane's Main tab returns to the conversation, and the review stays one
  // tab away with its reading request.
  document
    .querySelector<HTMLElement>("[data-desktop-stage-pane='1'] [aria-label^='Main conversation']")
    ?.click();
  await until(transcript, "Main tab did not return to the conversation");
  clickText("Bilingual", document.querySelector(`[data-pinned-doc-card="${PIN_ID}"]`)!);
  await until(
    () => sessionReview(PIN_ID)?.getAttribute("data-doc-reading-mode") === "bilingual",
    "Reopening lost the explicit Bilingual reading request",
  );
  const reloads = mock.reloads;
  clickText("Reload", focusReview());
  await until(() => mock.reloads > reloads, "Explicit reload did not use POST");
  await sleep(100);
  clickText("Open session beside", focusReview());
  await until(
    () =>
      document.querySelector(
        `[data-desktop-stage-pane='2'] [data-pinned-review-id="${PIN_ID}"] [data-doc-reading-mode="bilingual"]`,
      ),
    "Explicit Open session beside lost the originating session or reading mode",
  );
  focusReview();
  await sleep(50);
  press(" ");
  press("F");
  await until(
    () => document.querySelector("[data-desktop-palette] [data-palette-index='0']"),
    "␣F did not open the switcher",
  );
  const first = document.querySelector<HTMLElement>(
    "[data-desktop-palette] [data-palette-index='0']",
  );
  check(first && first.textContent?.includes(PINNED_SPEC.title), "Active spec did not rank first");
  first.click();
  await until(
    () => document.querySelector(`[data-pinned-review-id="${SPEC_ID}"]`),
    "Switcher did not open active spec",
  );
  // Widget renderer, not direct leaf components, must dispatch to the host.
  const widget = document.querySelector('[data-widget-row="ref"]');
  check(widget, "Widget row missing");
  const panes = () => document.querySelectorAll("[data-desktop-stage-pane]").length;
  const panesBefore = panes();
  clickText("Open Markdown file", widget);
  await until(
    () =>
      [...document.querySelectorAll("[data-desktop-stage-pane] [data-ui-doc-review]")].some(
        (reader) => reader.textContent?.includes("Workspace Markdown"),
      ),
    "Widget file did not open the Markdown reader",
  );
  check(panes() === panesBefore, "Widget file split the stage instead of opening in place");
  if (!document.querySelector('[data-widget-row="ref"]')) await backToTranscript();
  clickText("Pinned spec link", document.querySelector('[data-widget-row="ref"]')!);
  await until(
    () => sessionReview(SPEC_ID),
    "Widget LinkNode did not open pinned review in the session",
  );
  await backToTranscript();
  clickText("Open pinned document", document.querySelector('[data-widget-row="ref"]')!);
  await until(() => sessionReview(PIN_ID), "Widget pinned-doc button did not open in the session");
  check(
    sessionReview(PIN_ID)?.getAttribute("data-doc-reading-mode") === "en",
    "A fresh default activation inherited Bilingual mode",
  );
  await backToTranscript();
  const row = document.querySelector<HTMLElement>(`[data-desktop-item="${pinnedDocKey(PIN_ID)}"]`);
  check(row, "Promoted doc missing from sidebar");
  row.click();
  await until(
    () => document.querySelector("[data-cockpit-standalone] [data-ui-doc-review]"),
    "Sidebar did not open standalone review",
  );
  check(
    !document.querySelector("[data-cockpit-grid]") &&
      !document.querySelector("[data-ui-conversation-reader]"),
    "Standalone incorrectly opened a Session pane",
  );
  focusReview();
  await sleep(80);
  press(" ");
  press("S");
  press("M");
  await until(
    () => document.querySelector("[data-move-pick-strip]"),
    "␣SM did not arm existing Move pick for focused doc",
  );
  const banner = document.querySelector("[data-move-pick-strip]")!;
  check(
    banner.textContent?.includes(mock.docs.get(PIN_ID)!.title),
    "Move Pick subject was not the focused document",
  );
  const top = document.querySelector<HTMLElement>("[data-move-pick-root]");
  check(top, "Explicit Top level target missing");
  check(
    top.textContent?.includes("Top level") && top.querySelector("[data-move-pick-label]"),
    "Top level is not an enabled folder destination",
  );
  top.click();
  await until(
    () => mock.patches.some((patch) => patch.promoted_to_sidebar && patch.sidebar_folder_id === ""),
    "Move Pick did not patch explicit Top level",
  );
  await until(
    () => document.querySelector(`[data-desktop-item="${pinnedDocKey(PIN_ID)}"]`),
    "Refiling did not update the tree",
  );
  clickText("Unpin", focusReview());
  await until(
    () => mock.patches.some((patch) => patch.status === "unpinned"),
    "Unpin did not patch status",
  );
  await until(
    () =>
      document
        .querySelector(`[data-pinned-review-id="${PIN_ID}"]`)
        ?.textContent?.includes("Unpinned review"),
    "Unpin receipt not shown",
  );
  clickText("Pin", focusReview());
  await until(
    () => mock.patches.some((patch) => patch.status === "active"),
    "Re-pin did not reactivate",
  );
  clickText("Open session", focusReview());
  await until(
    () =>
      document.querySelector(`[data-desktop-stage-pane='2'] [data-pinned-review-id="${PIN_ID}"]`),
    "Open session did not restore origin beside review",
  );
  check(
    document.querySelector("[data-desktop-stage-pane='1'] [data-ui-conversation-reader]"),
    "Origin missing after open-with-session",
  );
  const msg = document.querySelector<HTMLElement>(
    "[data-desktop-stage-pane='1'] [data-message-copy-role='assistant']",
  );
  check(msg, "Assistant Markdown message missing");
  msg.click();
  await until(
    () => msg.closest("[data-reader-focused-message]"),
    "Assistant message did not acquire the reader cursor",
  );
  await sleep(50);
  // The actual row's keyboard verb must capture its durable message ID.
  press("P");
  await until(
    () =>
      mock.creates.some(
        (body) => body.source_kind === "session_message" && body.message_id === "message-one",
      ),
    "Message pin did not submit durable message ID",
  );
  await until(
    () => sessionReview("doc-new12345"),
    "Manually pinned message did not open in the session",
  );
  return [
    "passive active spec pill",
    "card Bilingual reading request and reload in the session review; explicit open-with-session",
    "␣F active spec ranking, widget LinkNode/pinned-doc session review and unchanged file routing",
    "standalone sidebar open and ␣SM explicit Top level, open-with-session",
    "assistant message pin by durable message_id",
  ];
}

async function checkFoldedOrigin() {
  const row = document.querySelector<HTMLElement>(
    `[data-desktop-item="${pinnedDocKey(CHILD_PIN.id)}"]`,
  );
  check(row, "Promoted child's document missing from sidebar");
  row.click();
  await until(
    () =>
      document.querySelector(`[data-cockpit-standalone] [data-pinned-review-id="${CHILD_PIN.id}"]`),
    "Promoted child doc did not open as a standalone document",
  );
  check(
    !document.querySelector("[data-cockpit-grid]"),
    "Standalone child doc opened a conversation",
  );
  clickText("Open session", focusReview());
  await until(
    () =>
      document.querySelector(
        `[data-desktop-stage-pane='2'] [data-pinned-review-id="${CHILD_PIN.id}"]`,
      ),
    "Open session did not place folded child's review inside its root layout",
  );
  check(picks.at(-1) === PIN_SESSION, "Open session attempted to open a child top tab");
  check(
    document
      .querySelector("[data-desktop-stage-pane='1'] [data-ui-conversation-reader]")
      ?.textContent?.includes("Review from the folded conversation."),
    "Review was paired with Main instead of the actual originating child",
  );
  await until(chipRow, "Folded child Review chip missing");
  clickText("Review " + CHILD_PIN.id, chipRow()!);
  await until(() => sessionReview(CHILD_PIN.id), "Folded child chip did not open in its root view");
  // The review is already visible beside the child: the chip reuses that
  // pane instead of replacing the conversation it was clicked in.
  check(
    document.querySelector(
      `[data-desktop-stage-pane='2'] [data-pinned-review-id="${CHILD_PIN.id}"]`,
    ) && transcript()?.textContent?.includes("Review from the folded conversation."),
    "Folded child chip replaced its conversation instead of reusing the visible review",
  );
  return "Folded child's sidebar row opens standalone and its chip opens in the root view; explicit split keeps the actual child reader in the root workspace";
}

function MobileFixture() {
  const mobile = classifySurface({
    finePointer: false,
    hover: false,
    tabletWidth: false,
    touchCapable: true,
    desktopHost: false,
  });
  return (
    <SurfaceScope profile={mobile}>
      <MobileDocRefHost sessionId={PIN_SESSION}>
        <NoticeRow
          item={{
            kind: "notice",
            key: "mobile-card",
            severity: "info",
            title: CARD.title,
            description: null,
            docCard: CARD,
          }}
          sessionId={PIN_SESSION}
        />
        <MobilePinnedDocSheetHost />
      </MobileDocRefHost>
    </SurfaceScope>
  );
}

export async function runPinnedDocsBrowserConformance(
  render: (child: ReactNode) => void,
  capture?: () => Promise<void>,
) {
  const priorFetch = globalThis.fetch;
  const priorHash = globalThis.location.hash;
  const mock = fixtureTransport(priorFetch);
  globalThis.fetch = mock.transport;
  globalThis.location.hash = "";
  flushSync(() =>
    setInteractiveState({
      ...rt.state,
      sessionsLoaded: true,
      sessions: SESSIONS,
      sessionsById: new Map(SESSIONS.map((session) => [session.id, session])),
      timelines: new Map([
        [PIN_SESSION, TIMELINE],
        [CHILD.id, CHILD_TIMELINE],
      ]),
      hydrated: new Set([PIN_SESSION, CHILD.id]),
      sessionFolders: folders,
      trashFolders: folders,
    }),
  );
  try {
    render(<StageFixture />);
    const results = [
      await checkTranscriptReviewChip(capture),
      await checkPluginResource(mock),
      ...(await checkDesktop(mock)),
    ];
    results.push(await checkFoldedOrigin());
    render(<MobileFixture />);
    await until(
      () => document.querySelector(`[data-pinned-doc-card="${PIN_ID}"]`),
      "Mobile doc card missing",
    );
    clickText("Open Review", document.querySelector(`[data-pinned-doc-card="${PIN_ID}"]`)!);
    await until(
      () =>
        document
          .querySelector(`[data-mobile-pinned-doc="${PIN_ID}"]`)
          ?.textContent?.includes("Canonical plan"),
      "Mobile snapshot sheet did not show Markdown",
    );
    check(
      !document.querySelector("[data-ui-doc-review]"),
      "Mobile sheet mounted Desktop approval controls",
    );
    openMobileDoc(null);
    results.push("mobile card read-only snapshot sheet");
    return results;
  } finally {
    render(null);
    openMobileDoc(null);
    globalThis.fetch = priorFetch;
    globalThis.location.hash = priorHash;
  }
}
