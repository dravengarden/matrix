import { test } from "bun:test";
import assert from "node:assert/strict";
import {
  createPinnedDoc,
  deletePinnedDoc,
  fetchPinnedDoc,
  fetchPinnedDocs,
  fetchSessionPinnedDocs,
  patchPinnedDoc,
  reloadPinnedDoc,
} from "../api/pinnedDocsApi";
import { derive } from "../derive";
import type { Envelope, SessionMeta } from "../protocol";
import { docCardOfNotice } from "./docCard";
import { pinnedDoc, pinnedDetail, PIN_FOLDER, PIN_ID, PIN_SESSION } from "./pinnedDocs.fixture";
import { scanTranscriptReviewReferences } from "../desktop/docReview/reviewRecognizers";
import { openResourcePinId } from "./useReviewRecognizers";
import { approvalRefreshMatches } from "./approval";
import {
  pinnedDocKey,
  preferredPin,
  reviewSnapshotOf,
  liveSidebarDocs,
  matchingResourcePin,
  workspacePinnedDocAvailable,
  type WorkspacePinnedDocs,
} from "./model";
import { openStageRef } from "../desktop/tiling/usePinnedStageRoutes";
import type { DesktopStageController } from "../desktop/tiling/useDesktopStageController";
import { buildSessionTree, desktopSessionParents, sessionTreeRowKey } from "../sessionTree";
import { buildTrashTree } from "../trashModel";
import { createTilingState, decodeTilingState, openPaneTab } from "../desktop/stage/tilingStore";
import {
  activeTab,
  agentTab,
  childKeyOf,
  initializeStage,
  locationAvailable,
  locationItem,
  openSessionReviewTab,
  pinnedReviewTab,
  restoreStageLocation,
  rootedStageLocation,
  showWorkTab,
  uniqueVisibleSurfaces,
  stageLocation,
  toggleAgentTabPin,
} from "../desktop/tiling/stageModel";
import { desktopRecentItems } from "../desktop/sessionVisits";
import { normalizeDesktopTabs } from "../desktop/workspaceTabs";
import {
  comparePalettePriority,
  desktopPaletteItems,
} from "../desktop/commands/desktopPaletteItems";
import { computeMoveTargets } from "../sessions/movePickTargets";

const origin: SessionMeta = {
  id: PIN_SESSION,
  provider: "codex",
  title: "Origin",
  cwd: "/fixture",
  status: "exited",
};
const folders = {
  folders: [{ id: PIN_FOLDER, name: "Review", parent: null, position: 0, project: null }],
  placement: {},
};

test("pinned document client uses the exact Controller routes, mutation payloads, and 204 DELETE", async () => {
  const original = globalThis.fetch;
  const calls: { url: string; method: string; body?: unknown }[] = [];
  const doc = pinnedDoc();
  globalThis.fetch = async (input, init) => {
    const method = init?.method ?? "GET";
    calls.push({
      url: String(input),
      method,
      ...(init?.body ? { body: JSON.parse(String(init.body)) } : {}),
    });
    if (method === "DELETE") return new Response(null, { status: 204 });
    if (method === "PATCH") return Response.json(doc);
    if (String(input).includes("?include_trashed")) return Response.json({ docs: [doc] });
    if (method === "GET" && String(input).endsWith("/pinned-docs"))
      return Response.json({ docs: [doc], active_spec_id: null });
    return Response.json(pinnedDetail(doc), {
      status: method === "POST" && String(input).endsWith("/pinned-docs") ? 201 : 200,
    });
  };
  try {
    await fetchSessionPinnedDocs("session/encoded");
    await createPinnedDoc(PIN_SESSION, {
      source_kind: "session_message",
      message_id: "durable-message",
    });
    await fetchPinnedDocs(true);
    await fetchPinnedDoc(PIN_ID);
    await reloadPinnedDoc(PIN_ID);
    await patchPinnedDoc(PIN_ID, {
      status: "unpinned",
      promoted_to_sidebar: true,
      sidebar_folder_id: "",
      trashed: false,
    });
    await deletePinnedDoc(PIN_ID);
    assert.deepEqual(calls, [
      { url: "/api/sessions/session%2Fencoded/pinned-docs", method: "GET" },
      {
        url: `/api/sessions/${PIN_SESSION}/pinned-docs`,
        method: "POST",
        body: { source_kind: "session_message", message_id: "durable-message" },
      },
      { url: "/api/pinned-docs?include_trashed=true", method: "GET" },
      { url: `/api/pinned-docs/${PIN_ID}`, method: "GET" },
      { url: `/api/pinned-docs/${PIN_ID}/reload`, method: "POST" },
      {
        url: `/api/pinned-docs/${PIN_ID}`,
        method: "PATCH",
        body: {
          status: "unpinned",
          promoted_to_sidebar: true,
          sidebar_folder_id: "",
          trashed: false,
        },
      },
      { url: `/api/pinned-docs/${PIN_ID}`, method: "DELETE" },
    ]);
  } finally {
    globalThis.fetch = original;
  }
});

test("Controller doc card is a notice, not a widget-authored status, and identity survives projection", () => {
  const card = {
    kind: "_cowboy.doc_card",
    doc_id: PIN_ID,
    session_id: PIN_SESSION,
    source_kind: "vasco_spec",
    title: "Agent title",
    title_source: "agent",
    summary: "Agent summary",
    revision_label: "r1",
    spec_state: "Draft",
    spec_digest: "sha256:" + "e".repeat(64),
    workspace_path: "specs/changes/chg-k9m2p4-reader/spec.md",
    change_id: "chg-k9m2p4",
    message_id: null,
    request_feedback: true,
    presented_by: "agent",
  };
  const update = {
    sessionUpdate: "notice",
    title: "Presented document",
    _cowboy: { doc_card: card },
  };
  assert.deepEqual(docCardOfNotice(update), card);
  const result = derive([{ session_id: PIN_SESSION, seq: 1, kind: "update", update } as Envelope]);
  assert.equal(result[0]?.kind, "notice");
  assert.deepEqual(result[0]?.kind === "notice" ? result[0].docCard : undefined, card);
  assert.equal(
    docCardOfNotice({ sessionUpdate: "agent_message_chunk", _cowboy: { doc_card: card } }),
    undefined,
  );
  assert.equal(
    docCardOfNotice({ sessionUpdate: "notice", _cowboy: { widget: { document: card } } }),
    undefined,
  );
  assert.equal(
    docCardOfNotice({ ...update, _cowboy: { doc_card: { ...card, spec_digest: "from agent" } } })
      ?.spec_digest,
    null,
  );
});

test("an in-session review opens as a tab of the focused pane without splitting the view", () => {
  const doc = pinnedReviewTab(PIN_ID, PIN_SESSION);
  const initial = initializeStage(createTilingState(), PIN_SESSION);
  const opened = uniqueVisibleSurfaces(showWorkTab(initial, initial.focusedPaneId, doc));
  assert.equal(opened.preset, initial.preset);
  assert.equal(opened.focusedPaneId, initial.focusedPaneId);
  assert.deepEqual(activeTab(opened, initial.focusedPaneId), doc);
  // The session's own tab is kept, so the conversation is one tab away.
  assert.ok(opened.slots[0]?.tabs.some((tab) => tab.surface.kind === "session"));
  const again = uniqueVisibleSurfaces(showWorkTab(opened, opened.focusedPaneId, doc));
  assert.equal(again.slots[0]?.tabs.length, opened.slots[0]?.tabs.length);
});

test("persistent right-side pin preserves session and other tabs, decodes, and reopens by doc identity", () => {
  const doc = pinnedReviewTab(PIN_ID, PIN_SESSION, "bilingual");
  const initial = openPaneTab(initializeStage(createTilingState(), PIN_SESSION), 2, {
    id: "other",
    surface: { kind: "doc", itemId: "README.md", sessionId: PIN_SESSION },
  });
  const split = openSessionReviewTab(initial, PIN_SESSION, origin, doc);
  assert.equal(split.preset, "1x2");
  assert.equal(activeTab(split, 1)?.surface.kind, "session");
  assert.deepEqual(activeTab(split, 2), doc);
  assert.equal(split.slots[1]?.tabs.length, 2);
  assert.deepEqual(decodeTilingState(JSON.parse(JSON.stringify(split))), split);
  const opened = openSessionReviewTab(
    split,
    PIN_SESSION,
    origin,
    pinnedReviewTab(PIN_ID, PIN_SESSION),
  );
  assert.equal(opened.slots[1]?.tabs.length, 2);
  const jump = stageLocation(PIN_SESSION, split)!;
  assert.deepEqual(locationItem(jump)?.tab, doc);
  const standalone = stageLocation(pinnedDocKey(PIN_ID), createTilingState())!;
  assert.equal(standalone.sessionId, null);
  assert.equal(
    locationAvailable(
      standalone,
      new Map(),
      [],
      new Map([[PIN_ID, pinnedDoc({ session_id: null })]]),
    ),
    true,
  );
});

test("transcript pinned and file refs open in their session's current view without splitting", () => {
  const calls: unknown[][] = [];
  let fleet = new Map([[origin.id, origin]]);
  const stage = {
    root: origin,
    fleet: { get: () => fleet },
    nav: {
      openPinnedDocHere: (...args: unknown[]) => calls.push(["workspace", ...args]),
      openReviewHere: (...args: unknown[]) => calls.push(["review", ...args]),
      openReviewInSession: (...args: unknown[]) => {
        calls.push(["in-place", ...args]);
        return Promise.resolve(true);
      },
    },
  } as unknown as DesktopStageController;
  openStageRef(stage, origin.id, { kind: "pinned_doc", doc_id: PIN_ID }, "bilingual");
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0]?.slice(0, 2), ["in-place", origin.id]);
  const review = calls[0]?.[2] as ReturnType<typeof pinnedReviewTab>;
  assert.equal(review.id, pinnedReviewTab(PIN_ID, origin.id).id);
  assert.equal(review.surface.kind === "pinned_doc" && review.surface.readingMode, "bilingual");
  assert.equal(review.surface.kind === "pinned_doc" && typeof review.surface.readingRequest, "number");
  calls.length = 0;
  // An unavailable owner keeps the standalone reader as the fallback.
  fleet = new Map();
  openStageRef(stage, origin.id, { kind: "pinned_doc", doc_id: PIN_ID }, "bilingual");
  assert.deepEqual(calls, [["workspace", origin.id, origin.id, PIN_ID, "bilingual"]]);
  fleet = new Map([[origin.id, origin]]);
  calls.length = 0;
  openStageRef(stage, origin.id, { kind: "file", path: "README.md" });
  assert.deepEqual(calls, [
    [
      "in-place",
      origin.id,
      {
        id: `doc:${origin.id}:README.md`,
        surface: { kind: "doc", sessionId: origin.id, itemId: "README.md" },
      },
    ],
  ]);
  calls.length = 0;
  openStageRef(stage, origin.id, { kind: "file", path: "src/main.rs", line: 42 });
  assert.equal(calls.length, 1);
  assert.equal(calls[0]?.[0], "in-place");
  const tab = calls[0]?.[2] as ReturnType<typeof pinnedReviewTab>;
  assert.equal(tab.surface.kind, "review");
  assert.equal(tab.surface.itemId, "file:src/main.rs");
  assert.equal(tab.surface.kind === "review" && tab.surface.line, 42);
});

test("unfiled pins remain workspace and jumplist destinations without sidebar promotion", () => {
  const doc = pinnedDoc({ promoted_to_sidebar: false, sidebar_folder_id: "" });
  const key = pinnedDocKey(doc.id);
  const location = stageLocation(key, createTilingState())!;
  const pins: WorkspacePinnedDocs = new Map([[doc.id, doc]]);
  assert.deepEqual(liveSidebarDocs([doc], folders), []);
  assert.equal(workspacePinnedDocAvailable(pins, doc.id, folders), true);
  assert.equal(locationAvailable(location, new Map(), [], pins), true);
  assert.deepEqual(
    desktopRecentItems([{ key, at: 1 }], origin.id, [origin], [], undefined, new Map(), [doc]).map(
      (item) => item.key,
    ),
    [key],
  );
  // A sidebar-only inventory cannot prove an unfiled pin missing, including
  // a saved tab after reload. A direct 404/delete and Trash are decisive.
  assert.equal(locationAvailable(location, new Map(), [], new Map()), true);
  assert.equal(locationAvailable(location, new Map(), [], new Map([[doc.id, null]])), false);
  assert.equal(
    locationAvailable(location, new Map(), [], new Map([[doc.id, { ...doc, trashed_at_ms: 1 }]])),
    false,
  );
  const trashedFolder = { ...folders, folders: [{ ...folders.folders[0]!, trashed_at_ms: 1 }] };
  assert.equal(
    workspacePinnedDocAvailable(new Map([[doc.id, pinnedDoc()]]), doc.id, trashedFolder),
    false,
  );
});

test("a folded child's review lives in its root layout without changing origin or losing its Agents pin", () => {
  const child = { ...origin, id: "child", sidebar_parent_id: origin.id };
  const parents = desktopSessionParents([origin, child], folders);
  const doc = pinnedReviewTab(PIN_ID, child.id);
  const initial = initializeStage(createTilingState(), origin.id);
  const split = openSessionReviewTab(initial, origin.id, child, doc, parents);
  assert.equal(childKeyOf(activeTab(split, 1)), "session:child");
  assert.deepEqual(activeTab(split, 2), doc);
  assert.equal(locationItem(stageLocation(origin.id, split)!)?.rootKey, origin.id);
  assert.equal(split.slots[0]?.tabs[0]?.id, "main");
  const pinned = toggleAgentTabPin(
    openPaneTab(initial, 3, agentTab(initial, "session:child", { kind: "session", sessionId: child.id })),
    "session:child",
  );
  const moved = openSessionReviewTab(pinned, origin.id, child, doc, parents);
  assert.equal(activeTab(moved, 1)?.id, "agent-pin:session:child");
  assert.equal(moved.slots[2]?.tabs.length, 0);
  assert.deepEqual(activeTab(moved, 2), doc);
  const previous = {
    ...stageLocation(child.id, openSessionReviewTab(initializeStage(createTilingState(), child.id), child.id, child, doc))!,
    scrollTop: 123,
  };
  const rooted = rootedStageLocation(previous, parents);
  assert.equal(rooted.scrollTop, 123);
  assert.deepEqual(locationItem(rooted), { rootKey: origin.id, tab: doc });
  assert.deepEqual(activeTab(restoreStageLocation(initial, rooted, origin.id), 2), doc);
});

test("child roots and standalone promoted docs coexist in tabs, Recent, palette and folder totals", () => {
  const child = { ...origin, id: "child", sidebar_parent_id: origin.id };
  const doc = pinnedDoc({ session_id: child.id });
  const key = pinnedDocKey(doc.id);
  const filed = { ...folders, placement: { [origin.id]: PIN_FOLDER } };
  const sessions = [origin, child];
  const parents = desktopSessionParents(sessions, filed);
  assert.equal(parents.get(child.id), origin.id);
  const tree = buildSessionTree(sessions, filed, new Set(), [], [key, `session:${origin.id}`], {}, [doc]);
  assert.deepEqual(tree.rows.map(sessionTreeRowKey), [`folder:${PIN_FOLDER}`, key, origin.id]);
  assert.equal(tree.rows[0]?.kind === "folder" && tree.rows[0].sessionCount, 2);
  const tab = (key: string) => ({ key, preview: false, pinned: false });
  const tabs = normalizeDesktopTabs({ tabs: [tab(child.id), tab(key), tab(origin.id)], closed: [] }, parents);
  assert.deepEqual(new Set(tabs.tabs.map((entry) => entry.key)), new Set([origin.id, key]));
  assert.equal(tabs.tabs.length, 2);
  const visits = [{ key: child.id, at: 3 }, { key, at: 2 }, { key: origin.id, at: 1 }];
  assert.deepEqual(desktopRecentItems(visits, origin.id, sessions, [], undefined, parents, [doc]).map((item) => item.key), [key]);
  const palette = desktopPaletteItems({ commands: [], sessions, drafts: [], visits, parents, activeDocs: [doc], sidebarDocs: [doc] });
  assert.deepEqual(palette.map((item) => item.id), [`review:${doc.id}`, key, `session:${origin.id}`]);
  assert.deepEqual(palette[0]?.kind === "review" && palette[0].pick, { sessionId: child.id, docId: doc.id });
});

test("promoted documents share sidebar folder positions, explicit root, ordering and Trash", () => {
  const doc = pinnedDoc();
  const rootDoc = pinnedDoc({ id: "doc-root1234", sidebar_folder_id: "" });
  const hidden = pinnedDoc({ id: "doc-hidden12", promoted_to_sidebar: false });
  const trashed = pinnedDoc({ id: "doc-trash123", trashed_at_ms: 500 });
  const list = [doc, rootDoc, hidden, trashed];
  const tree = buildSessionTree(
    [origin],
    folders,
    new Set(),
    [],
    [`session:${origin.id}`, pinnedDocKey(rootDoc.id)],
    undefined,
    list,
  );
  assert.deepEqual(tree.rows.map(sessionTreeRowKey), [
    `folder:${PIN_FOLDER}`,
    pinnedDocKey(doc.id),
    origin.id,
    pinnedDocKey(rootDoc.id),
  ]);
  assert.equal(tree.folderOf.get(pinnedDocKey(rootDoc.id)), null);
  assert.equal(tree.rows[0]?.kind === "folder" && tree.rows[0].sessionCount, 1);
  assert.deepEqual(
    liveSidebarDocs(list, folders).map((entry) => entry.id),
    [doc.id, rootDoc.id],
  );
  const deletedFolders = {
    ...folders,
    folders: folders.folders.map((folder) => ({ ...folder, trashed_at_ms: 300 })),
  };
  const trash = buildTrashTree(
    [],
    deletedFolders,
    [],
    new Set([`trash:folder:${PIN_FOLDER}`]),
    30,
    undefined,
    list,
  );
  assert.deepEqual(
    trash.rows.map((row) => row.kind),
    ["trash-folder", "trash-pinned-doc", "trash-pinned-doc"],
  );
  assert.equal(trash.rows[0]?.kind === "trash-folder" && trash.rows[0].itemCount, 2);
  assert.equal(trash.pinnedDocs?.length, 2);
  const targets = computeMoveTargets({
    movePicking: true,
    movePick: { kind: "pinned_doc", id: doc.id, key: pinnedDocKey(doc.id), title: doc.title },
    sessionFolders: folders,
    drafts: [],
    tree,
    listRows: tree.rows,
  });
  assert.deepEqual(
    targets.map((target) => target.folder),
    [null, PIN_FOLDER],
  );
  const move = {
    movePicking: true,
    sessionFolders: folders,
    drafts: [],
    tree,
    listRows: tree.rows,
  };
  // The current promoted folder is disabled; Top level remains a target
  // for first-time promotion, not just a move of an existing sidebar row.
  assert.deepEqual(computeMoveTargets({
    ...move,
    movePick: { kind: "pinned_doc", id: doc.id, key: pinnedDocKey(doc.id), title: doc.title, currentFolder: PIN_FOLDER },
  }).map((target) => target.folder), [null]);
  assert.deepEqual(computeMoveTargets({
    ...move,
    movePick: { kind: "pinned_doc", id: rootDoc.id, key: pinnedDocKey(rootDoc.id), title: rootDoc.title, currentFolder: null },
  }).map((target) => target.folder), [PIN_FOLDER]);
});

test("active spec precedence and palette ranking lead recent sessions and standalone promoted docs", () => {
  const pin = pinnedDoc();
  const spec = pinnedDoc({
    id: "doc-spec1234",
    source_kind: "vasco_spec",
    change_id: "chg-k9m2p4",
  });
  assert.equal(preferredPin({ docs: [pin, spec], active_spec_id: spec.change_id })?.id, spec.id);
  assert.equal(preferredPin({ docs: [pin], active_spec_id: "chg-other1" }), undefined);
  const items = desktopPaletteItems({
    commands: [],
    sessions: [origin],
    drafts: [],
    visits: [{ key: origin.id, at: Date.now() }],
    activeDocs: [pin, spec],
    preferredDocId: spec.id,
    sidebarDocs: [pin],
  }).sort(comparePalettePriority);
  assert.deepEqual(
    items.slice(0, 2).map((item) => item.id),
    [`review:${spec.id}`, `review:${pin.id}`],
  );
});

test("approval revalidation rejects changed bytes, changed origin, Trash and every non-live state", () => {
  const before = pinnedDetail();
  assert.equal(approvalRefreshMatches(before, pinnedDetail()), true);
  for (const state of [
    "unavailable",
    "removed",
    "closed_in_git",
    "deleted_draft",
    "detached",
  ] as const)
    assert.equal(approvalRefreshMatches(before, pinnedDetail(before.doc, { state })), false);
  assert.equal(
    approvalRefreshMatches(before, pinnedDetail(before.doc, { text: "Changed" })),
    false,
  );
  assert.equal(
    approvalRefreshMatches(before, pinnedDetail(before.doc, { disk_changed: true })),
    false,
  );
  assert.equal(
    approvalRefreshMatches(before, pinnedDetail(pinnedDoc({ session_id: "other" }))),
    false,
  );
  assert.equal(
    approvalRefreshMatches(before, pinnedDetail(pinnedDoc({ trashed_at_ms: 1 }))),
    false,
  );
  assert.equal(reviewSnapshotOf(before).docId, before.doc.id);
  assert.equal(
    reviewSnapshotOf(pinnedDetail(pinnedDoc({ session_id: null }), { state: "detached" })).status,
    "detached",
  );
});

test("invalid or mismatched detail cannot become a review snapshot and unknown states degrade read-only", async () => {
  const original = globalThis.fetch;
  try {
    globalThis.fetch = async () => Response.json({ ...pinnedDetail(), state: "future_state" });
    const degraded = await fetchPinnedDoc(PIN_ID);
    assert.equal(degraded.state, "unavailable");
    globalThis.fetch = async () => Response.json({ ...pinnedDetail(), state: "" });
    await assert.rejects(fetchPinnedDoc(PIN_ID), /invalid pinned document snapshot/);
    globalThis.fetch = async () => Response.json(pinnedDetail(pinnedDoc({ id: "doc-other123" })));
    await assert.rejects(fetchPinnedDoc(PIN_ID), /different pinned document/);
  } finally {
    globalThis.fetch = original;
  }
});

test("delegated reviews project into palette Delegated group and transcript scanner recognizes advertised patterns", () => {
  const childDoc = pinnedDoc({
    id: "doc-ch9d1234",
    session_id: "sess-child",
    title: "Construct rename spec",
    request_feedback: true,
  });
  const items = desktopPaletteItems({
    commands: [],
    sessions: [origin],
    drafts: [],
    visits: [],
    delegatedChildren: [
      {
        session_id: "sess-child",
        title: "Construct executor",
        workspace_name: "storybook-canvas",
        delegation_task_id: "t-rename",
        status: "running",
        approval_target_session_id: origin.id,
        approval_target_reason: null,
        pending_feedback_count: 1,
        docs: [childDoc],
      },
    ],
  });
  const delegatedItem = items.find((item) => item.id === `delegated-review:sess-child:${childDoc.id}`);
  assert.ok(delegatedItem);
  assert.equal(delegatedItem.category, "Delegated");
  assert.match(delegatedItem.subtitle ?? "", /storybook-canvas/);
  assert.match(delegatedItem.subtitle ?? "", /Needs review/);

  const digest = "sha256:" + "c".repeat(64);
  const refs = scanTranscriptReviewReferences(
    `Drafted specs/changes/chg-zft5nw-rename-to-construct/spec.md (${childDoc.id}) digest ${digest}`,
    [
      {
        id: "vasco.change_spec",
        plugin_id: "vasco",
        label: "Vasco change spec",
        kind: "workspace_path",
        segments: [
          { type: "literal", value: "specs" },
          { type: "literal", value: "changes" },
          { type: "var", name: "change_dir", class: "slug", prefix: "chg-" },
          { type: "literal", value: "spec.md" },
        ],
        companion_token: "sha256_hex64",
      },
    ],
  );
  assert.equal(refs.length, 2);
  assert.equal(refs[0]?.kind, "pinned_doc");
  assert.equal(refs[0]?.value, childDoc.id);
  assert.equal(refs[1]?.kind, "plugin_resource");
  assert.equal(refs[1]?.quotedDigest, digest);
});

test("external URL recognizers enforce bounded ASCII segment classes", () => {
  const recognizers = [{
    id: "github-pr", plugin_id: "github", label: "PR", kind: "uri", scheme: "https",
    segments: [
      { type: "var", name: "host", class: "host_label" },
      { type: "var", name: "owner", class: "repo_segment" },
      { type: "var", name: "repo", class: "repo_segment" },
      { type: "literal", value: "pull" },
      { type: "var", name: "id", class: "uint" },
    ],
  }] as const;
  const scan = (text: string) => scanTranscriptReviewReferences(text, [{ ...recognizers[0], segments: [...recognizers[0].segments] }]);
  const url = "https://github.com/Owner/repo.name/pull/42";
  assert.equal(scan(`See (${url}).`)[0]?.value, url);
  for (const bad of ["https://GitHub.com/o/r/pull/42", "https://a..b/o/r/pull/42", "https://github.com/../r/pull/42", `https://github.com/o/${"a".repeat(101)}/pull/42`]) {
    assert.equal(scan(bad).length, 0, bad);
  }
  assert.equal(scan("é".repeat(32768) + url).length, 0);
});

test("resource pins match either canonical URI or legacy workspace path and project provenance", () => {
  const uri = "https://github.com/owner/repo/issues/42";
  const doc = pinnedDoc({ source_kind: "plugin_resource", resource_uri: uri, resource_plugin_id: "github" });
  assert.equal(matchingResourcePin({ docs: [doc], active_spec_id: null }, uri), doc);
  const legacy = pinnedDoc({ workspace_path: uri });
  assert.equal(matchingResourcePin({ docs: [legacy], active_spec_id: null }, uri), legacy);
  const specDoc = pinnedDoc({
    id: "doc-specdir1",
    source_kind: "vasco_spec",
    workspace_path: "specs/changes/chg-a1b2c3-shell/spec.md",
    change_id: "chg-a1b2c3",
  });
  const siblingSpecDoc = pinnedDoc({
    id: "doc-specdir2",
    source_kind: "vasco_spec",
    workspace_path: "specs/changes/chg-a1b2c3-shell-v2/spec.md",
    change_id: "chg-a1b2c3",
  });
  const nestedOtherDoc = pinnedDoc({
    id: "doc-specdir3",
    source_kind: "workspace_file",
    workspace_path: "specs/changes/chg-a1b2c3-shell/notes.md",
  });
  // Directory recognizer path matches the unique nested canonical doc without prefix collision.
  assert.equal(
    matchingResourcePin({ docs: [specDoc, siblingSpecDoc], active_spec_id: null }, "specs/changes/chg-a1b2c3-shell"),
    specDoc,
  );
  assert.equal(
    matchingResourcePin({ docs: [specDoc, siblingSpecDoc], active_spec_id: null }, "specs/changes/chg-a1b2c3-shell/"),
    specDoc,
  );
  assert.equal(
    matchingResourcePin({ docs: [siblingSpecDoc], active_spec_id: null }, "specs/changes/chg-a1b2c3-shell"),
    undefined,
  );
  // Ambiguous nested pins fail closed so the Controller resolves authoritatively.
  assert.equal(
    matchingResourcePin({ docs: [specDoc, nestedOtherDoc], active_spec_id: null }, "specs/changes/chg-a1b2c3-shell"),
    undefined,
  );
  const snapshot = reviewSnapshotOf(pinnedDetail(doc));
  assert.equal(snapshot.externalUrl, uri);
  assert.equal(snapshot.resourceLabel, "github");
  assert.equal(snapshot.unknownSourceKind, undefined);
});

test("opening a workspace-path resource pin resolves directories, reuses pins, and falls back to delegated children on 404", async () => {
  const dirUri = "specs/changes/chg-pwa2sh-unified-shell";
  const specDoc = pinnedDoc({
    id: "doc-vasco123",
    source_kind: "vasco_spec",
    workspace_path: `${dirUri}/spec.md`,
    change_id: "chg-pwa2sh",
  });
  const childDoc = pinnedDoc({
    id: "doc-child456",
    session_id: "sess-child-cardea",
    source_kind: "vasco_spec",
    workspace_path: "specs/changes/chg-del999-cardea/spec.md",
    change_id: "chg-del999",
  });
  const original = globalThis.fetch;
  let stored: ReturnType<typeof pinnedDoc>[] = [];
  let posts = 0;
  try {
    globalThis.fetch = async (url, init) => {
      const target = String(url);
      if (target === `/api/sessions/${PIN_SESSION}/pinned-docs`) {
        if (init?.method === "POST") {
          posts++;
          const body = JSON.parse(String(init.body)) as { source?: { kind?: string; uri?: string } };
          assert.equal(body.source?.kind, "resource");
          if (body.source?.uri === dirUri) {
            stored = [specDoc];
            return Response.json(pinnedDetail(specDoc), { status: 201 });
          }
          return Response.json({ error: "Pinned doc, Session or source not found" }, { status: 404 });
        }
        return Response.json({ docs: stored, active_spec_id: null });
      }
      if (target === `/api/sessions/${PIN_SESSION}/delegated-reviews`) {
        return Response.json({
          planner_session_id: PIN_SESSION,
          children: [
            {
              session_id: childDoc.session_id,
              title: "Cardea executor",
              workspace_name: "cardea",
              delegation_task_id: "t-cardea",
              status: "running",
              approval_target_session_id: PIN_SESSION,
              approval_target_reason: null,
              pending_feedback_count: 1,
              docs: [childDoc],
            },
          ],
        });
      }
      throw new Error(`Unexpected fetch: ${target}`);
    };
    assert.equal(await openResourcePinId(PIN_SESSION, dirUri), specDoc.id);
    assert.equal(posts, 1);
    // Second click reuses the canonical spec.md pin via directory prefix without reposting.
    assert.equal(await openResourcePinId(PIN_SESSION, dirUri), specDoc.id);
    assert.equal(posts, 1);
    // Missing locally -> falls back to the unique delegated child pin.
    assert.equal(await openResourcePinId(PIN_SESSION, "specs/changes/chg-del999-cardea"), childDoc.id);
    // Missing locally and in delegated children -> clear worktree notice error.
    await assert.rejects(
      openResourcePinId(PIN_SESSION, "specs/changes/chg-missing-spec"),
      /specs\/changes\/chg-missing-spec was not found in this session's worktree/,
    );
  } finally {
    globalThis.fetch = original;
  }
});

test("opening an external review reuses an existing pin or presents it once", async () => {
  const uri = "https://github.com/owner/repo/pull/42";
  const doc = pinnedDoc({ source_kind: "plugin_resource", resource_uri: uri });
  const original = globalThis.fetch;
  let existing = true;
  let posts = 0;
  try {
    globalThis.fetch = async (url, init) => {
      assert.equal(String(url), `/api/sessions/${PIN_SESSION}/pinned-docs`);
      if (init?.method === "POST") {
        posts++;
        assert.deepEqual(JSON.parse(String(init.body)), { source: { kind: "resource", uri } });
        return Response.json(pinnedDetail(doc));
      }
      return Response.json({ docs: existing ? [doc] : [], active_spec_id: null });
    };
    assert.equal(await openResourcePinId(PIN_SESSION, uri), doc.id);
    assert.equal(posts, 0);
    existing = false;
    assert.deepEqual(await Promise.all([openResourcePinId(PIN_SESSION, uri), openResourcePinId(PIN_SESSION, uri)]), [doc.id, doc.id]);
    assert.equal(posts, 1);
  } finally {
    globalThis.fetch = original;
  }
});
