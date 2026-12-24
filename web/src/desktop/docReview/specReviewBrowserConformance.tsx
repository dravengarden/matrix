import { runPinnedDocsBrowserConformance } from "../../pinnedDocs/pinnedDocsBrowserConformance";
import { CssBaseline } from "@mui/material";
import type { ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { BrowserProductTheme } from "../../browserProductTheme";
import { SurfaceScope } from "../../surface/SurfaceProfile";
import { classifySurface } from "../../surface/profile";
import { DesktopWorkspaceProvider } from "../DesktopWorkspaceController";
import { DesktopCommandProvider } from "../commands/DesktopCommandProvider";
import { DesktopArtifactBrowser } from "../artifacts/DesktopArtifactBrowser";
import { createNoopServices, ServicesProvider } from "../../services";
import { getDraft } from "../../draftStore";
import type { SessionMeta } from "../../protocol";
import { rt, setInteractiveState } from "../../store/state";
import { DesktopDocReview } from "./DesktopDocReview";
import { runPinnedReviewBrowserConformance } from "./pinnedReviewBrowserConformance";
import { FileNode, LinkNode, WidgetOpenRefContext } from "../../widgets/WidgetInputs";
import { parseWidgetValue, type WorkspaceOpenRef } from "../../widgets/widgetDocument";
import WidgetView from "../../widgets/WidgetView";
import { annotationKey } from "./annotations";
import type { SpecFileSnapshot, SpecReviewIndex } from "../../api/specReviewApi";
import type { TranslationBlock } from "../../api/docTranslationApi";
import type { ArtifactTreeEntry } from "../../api/artifactBrowserApi";

const SESSION = "fixture-spec-review";
const DIR = "specs/changes/chg-k9m2p4-reader";
const PATH = DIR + "/spec.md";
const META = DIR + "/spec.ts";
const DIGEST = "sha256:" + "a".repeat(64);
const NEW_DIGEST = "sha256:" + "b".repeat(64);
const OID = "c".repeat(40);
/** The last block, below the first screen; the fixture has it cached. */
const CACHED = "The final English requirement.";
const TEXT = [
  "# Spec review",
  "",
  "The canonical EN passage MUST remain visible.",
  "",
  "## Implementation",
  "",
  "| Header | Count |",
  "| --- | --- |",
  "| First | 1 |",
  "",
  "```js",
  "const opaque = 1;",
  "```",
  "",
  "- Verified-by: `check:structure-check`",
  "",
  "Longer content. ".repeat(35),
  "",
  CACHED,
].join("\n");
const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

function check(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}
async function until(condition: () => boolean, message: string) {
  const start = performance.now();
  while (!condition()) {
    if (performance.now() - start > 6000) throw new Error(message);
    await sleep(25);
  }
}
function button(name: string): HTMLButtonElement {
  const result = [...document.querySelectorAll<HTMLButtonElement>("button")].find((el) =>
    el.textContent?.trim().startsWith(name),
  );
  check(result, `Missing button: ${name}`);
  return result;
}
function press(key: string, init: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", {
    key,
    code: /^[a-z]$/i.test(key)
      ? `Key${key.toUpperCase()}`
      : key === "["
        ? "BracketLeft"
        : key === "]"
          ? "BracketRight"
          : key === " "
            ? "Space"
            : key,
    shiftKey: /^[A-Z]$/.test(key),
    bubbles: true,
    cancelable: true,
    ...init,
  });
  flushSync(() => (document.activeElement ?? document.body).dispatchEvent(event));
  return event.defaultPrevented;
}
const entry = (path: string): ArtifactTreeEntry => ({
  path,
  name: path.split("/").at(-1)!,
  kind: "file",
  size: null,
  mtime_ms: null,
  mime_hint: null,
});
function fixtureTransport() {
  let digest = DIGEST;
  let text = TEXT;
  let pinned: string | null = "chg-k9m2p4";
  let amended = false;
  let closed = false;
  let blobReads = 0;
  const batches: TranslationBlock[][] = [];
  let failure = true;
  let unverified = true;
  let pending: (() => void) | undefined;
  let hold = false;
  function index(): SpecReviewIndex {
    const change = {
      id: "chg-k9m2p4",
      title: "Reader",
      kind: "feature",
      areas: ["ui"],
      targets: ["specs/ui/reader.md"],
      dir: DIR,
      path: PATH,
      state: amended ? ("Amended" as const) : ("Draft" as const),
      digest,
      touched: true,
    };
    return {
      available: true,
      vasco_version: "1",
      diagnostic: null,
      pinned_spec_id: pinned,
      active_spec_id: pinned ?? change.id,
      active_changes: closed ? [] : [change],
      worktree_changes: closed ? [] : [change],
      living_specs: [{ path: "specs/ui/reader.md", title: "Living reader", areas: ["ui"] }],
      closed_snapshot: closed
        ? { chg_id: change.id, commit_sha: OID, spec_md: text, spec_ts: "export default {}" }
        : null,
    };
  }
  const transport: typeof fetch = async (input, init) => {
    const url = new URL(String(input), location.origin);
    if (url.pathname.endsWith("/specs/pin")) {
      pinned = JSON.parse(String(init?.body)).active_spec_id;
      return Response.json({ active_spec_id: pinned, pinned_spec_id: pinned });
    }
    if (url.pathname.endsWith("/specs")) return Response.json(index());
    if (url.pathname.endsWith("/specs/file")) {
      const path = url.searchParams.get("path")!;
      const snapshot: SpecFileSnapshot = {
        path,
        text: path === META ? "export default { title: 'Reader' }" : text,
        digest,
        blob_oid: OID,
        truncated: false,
        spec_meta: {
          id: "chg-k9m2p4",
          title: "Reader",
          kind: "feature",
          areas: ["ui"],
          targets: ["specs/ui/reader.md"],
          refs: ["columbus:chg-123456"],
        },
        derived_state: amended ? "Amended" : "Draft",
        approved_blob: amended ? OID : null,
        approval_action: {
          kind: "prompt_directive",
          summary_label: "Approve chg-k9m2p4",
          directive: `Approved. Run: vasco spec approve chg-k9m2p4 --digest=${digest}`,
          zh_suffix: `Reviewed via verified Chinese machine translation of canonical EN digest ${digest}.`,
        },
      };
      return Response.json(snapshot);
    }
    if (url.pathname.includes("/specs/blob/")) {
      blobReads++;
      return Response.json({ text: "# Last approved", oid: OID, truncated: false });
    }
    if (url.pathname.endsWith("/artifacts/tree"))
      return Response.json({
        root: url.searchParams.get("root"),
        entries: closed ? [] : [entry(PATH), entry(META)],
        truncated: false,
        total_count: 2,
      });
    if (url.pathname.endsWith("/doc-translation/cached")) {
      const { blocks } = JSON.parse(String(init?.body)) as { blocks: TranslationBlock[] };
      return Response.json({
        provider_model: "fixture/translator",
        results: blocks
          .filter((block) => block.en_markdown === CACHED)
          .map(({ id, block_hash }) => ({
            id,
            block_hash,
            status: "verified",
            translated_md: "缓存译文",
          })),
      });
    }
    if (url.pathname.endsWith("/doc-translation/blocks")) {
      const { blocks } = JSON.parse(String(init?.body)) as { blocks: TranslationBlock[] };
      batches.push(blocks);
      if (hold) {
        await new Promise<void>((resolve) => {
          pending = resolve;
        });
        hold = false;
      } else await sleep(25);
      return Response.json({
        provider_model: "fixture/translator",
        results: blocks.map((block) => {
          const failed = failure && block.en_markdown.includes("canonical EN passage");
          if (failed) failure = false;
          const unver = unverified && block.en_markdown.includes("## Implementation");
          if (unver) unverified = false;
          return {
            id: block.id,
            block_hash: block.block_hash,
            status: failed ? "failed" : unver ? "unverified" : "verified",
            ...(failed
              ? {
                  unverified_reason: "the Machine did not answer in time",
                  failure_code: "upstream",
                }
              : {}),
            translated_md: failed
              ? undefined
              : "中文翻译 " +
                block.en_markdown +
                (block.en_markdown === "# Spec review" ? " 较长的中文内容".repeat(90) : ""),
          };
        }),
      });
    }
    return Response.json({ error: "Fixture route not available" }, { status: 404 });
  };
  return {
    transport,
    batches,
    blobReads: () => blobReads,
    pinned: () => pinned,
    hold: () => {
      hold = true;
    },
    waiting: () => pending !== undefined,
    release: () => {
      pending?.();
      pending = undefined;
    },
    amend: () => {
      amended = true;
      digest = NEW_DIGEST;
      text = TEXT.replace("remain visible", "remain clearly visible");
    },
    close: () => {
      closed = true;
    },
  };
}

function focusDoc() {
  const doc = document.querySelector<HTMLElement>("[data-ui-doc-review]");
  check(doc, "Doc reader missing");
  doc.focus({ preventScroll: true });
  return doc;
}
const mode = () =>
  document.querySelector("[data-ui-doc-review]")?.getAttribute("data-doc-reading-mode");
const row = (index: number) =>
  document.querySelector<HTMLElement>(`[data-doc-block-index="${index}"]`)!;
function firstVisible(scroller: HTMLElement) {
  const top = scroller.getBoundingClientRect().top;
  return [...scroller.querySelectorAll<HTMLElement>("[data-doc-block-index]")].find(
    (el) => el.getBoundingClientRect().bottom > top,
  );
}
const approve = () => button("Approve");

async function checkReader(transport: ReturnType<typeof fixtureTransport>, host: HTMLElement) {
  await until(() => Boolean(row(0) && row(4)), "Active spec did not open");
  focusDoc();
  await sleep(100);
  check(mode() === "en" && transport.batches.length === 0, "EN must not translate");
  check(
    document.querySelectorAll("[data-doc-block-kind=code]").length === 1,
    "Code must render once",
  );
  // A page of prose keeps a reading measure in a wide pane, headings outrank
  // body text, and a fence is one framed object without a reserved copy row.
  const size = (el: Element | null | undefined) => parseFloat(getComputedStyle(el!).fontSize);
  const paneWidth = focusDoc().getBoundingClientRect().width;
  check(
    paneWidth < 900 || row(1).getBoundingClientRect().width < paneWidth * 0.95,
    "Prose runs the full width of a wide pane",
  );
  await until(() => Boolean(row(0).querySelector("h1")), "Title did not render");
  check(
    size(row(0).querySelector("h1")) > size(row(2).querySelector("h2")) &&
      size(row(2).querySelector("h2")) > size(row(1)),
    "Headings do not outrank body text",
  );
  const fence = document.querySelector("[data-doc-block-kind=code] [data-code-lines]")!;
  check(
    parseFloat(getComputedStyle(fence).borderTopWidth) > 0 &&
      parseFloat(getComputedStyle(fence.querySelector("pre")!).paddingTop) < 24,
    "Code fence lost its frame or reserves an empty copy row",
  );
  check(press("]") && press("]"), "Heading sequence unhandled");
  check(row(2).dataset.docCurrent === "true", "]] did not move to the next heading");
  press("[");
  press("[");
  check(row(0).dataset.docCurrent === "true", "[[ did not move to the previous heading");
  check(!press("t", { isComposing: true }) && mode() === "en", "IME must retain t");

  transport.hold();
  press("t");
  await until(
    () => transport.waiting() && mode() === "bilingual",
    "Visible translation did not dispatch",
  );
  const scroller = document.querySelector<HTMLElement>(
    "[data-ui-doc-review] [data-cockpit-reader-scroll]",
  )!;
  await until(
    () => document.body.textContent?.includes("缓存译文") ?? false,
    "Cached text waited for the provider",
  );
  await until(
    () =>
      getComputedStyle(
        row(0).querySelector<HTMLElement>("[data-doc-pair]")!,
      ).gridTemplateColumns.split(" ").length === 2,
    "Wide comparison not paired",
  );
  // A pending above-viewport translation changes row height after scrolling.
  scroller.scrollTop = row(2).offsetTop - row(0).offsetTop;
  await sleep(100);
  const anchor = firstVisible(scroller);
  check(anchor, "No scroll anchor");
  const top = anchor.getBoundingClientRect().top;
  transport.release();
  await until(
    () => row(0).textContent?.includes("中文翻译") ?? false,
    "Translation did not hydrate",
  );
  await sleep(80);
  check(
    Math.abs(anchor.getBoundingClientRect().top - top) < 5,
    "Hydration moved the reading anchor",
  );
  check(
    transport.batches.flat().every((b) => !b.en_markdown.includes("const opaque")),
    "Opaque code was translated",
  );
  check(
    transport.batches.flat().every((b) => b.en_markdown !== CACHED),
    "Cached text was sent to the provider",
  );

  host.style.width = "680px";
  await until(
    () =>
      getComputedStyle(
        row(0).querySelector<HTMLElement>("[data-doc-pair]")!,
      ).gridTemplateColumns.split(" ").length === 1,
    "Narrow comparison not interleaved",
  );
  check(row(3).querySelectorAll("table").length === 1, "GFM table was detached");
  check(
    row(3).querySelectorAll("thead tr").length === 2,
    "Narrow table headers are not aligned/interleaved",
  );
  focusDoc();
  press("T");
  check(mode() === "en", "T did not restore English");
  press("T");
  check(mode() === "bilingual", "T lost preferred translated mode");
  press("t");
  check(mode() === "zh" && approve().disabled, "ZH with failed/pending blocks must not approve");
  press("g");
  press("g");
  press("j");
  await until(
    () =>
      row(1).textContent?.includes("Translation failed · the Machine did not answer in time") ??
      false,
    "A failed block does not name its reason",
  );
  const selection = document.getSelection()!;
  selection.selectAllChildren(row(1));
  const dispatched = transport.batches.length;
  press("R");
  await until(() => transport.batches.length > dispatched, "R did not retry the failed block");
  await sleep(400);
  check(
    row(1).textContent?.includes("Translation failed") && !selection.isCollapsed,
    "New text replaced a row under the selection",
  );
  selection.removeAllRanges();
  await until(
    () => !row(1).textContent?.includes("Translation failed"),
    "The retried block did not show after the selection was released",
  );
  press("j");
  await until(
    () => row(2).textContent?.includes("Unverified") ?? false,
    "Unverified status not shown",
  );
  const inspect = [...row(2).querySelectorAll<HTMLButtonElement>("button")].find(
    (el) => el.textContent?.trim() === "ZH",
  );
  check(inspect, "Unverified translation has no toggle");
  check(!row(2).textContent?.includes("中文翻译"), "Unverified text shows before its source");
  inspect.click();
  await until(
    () => row(2).textContent?.includes("中文翻译") ?? false,
    "Unverified translation cannot be inspected",
  );
  focusDoc();
  press("R");
  await until(() => !row(2).textContent?.includes("Unverified"), "Unverified retry failed");
  // Walk the full document to hydrate offscreen blocks and all table rows.
  for (let i = 0; i < 9; i++) {
    press("j");
    await sleep(90);
  }
  await until(() => !approve().disabled, "Verified ZH review did not enable approval");
  press("Enter", { ctrlKey: true, shiftKey: true });
  check(
    getDraft(SESSION).text.includes(`--digest=${DIGEST}`) &&
      getDraft(SESSION).text.includes("verified Chinese machine translation"),
    "Approval did not stage the pinned digest",
  );
  return [
    "EN zero calls and opaque source once",
    "wide/narrow synchronized rows and table",
    "scroll anchoring and viewport dispatch",
    "case-sensitive Vim, retry and verified ZH approval",
  ];
}

async function checkSnapshot(transport: ReturnType<typeof fixtureTransport>) {
  focusDoc();
  press("g");
  press("g");
  press("j");
  press("c");
  await until(() => Boolean(document.querySelector("textarea")), "Comment editor missing");
  const field = document.querySelector<HTMLTextAreaElement>("textarea")!;
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
  flushSync(() => {
    setter.call(field, "请澄清");
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
  button("Add").click();
  await until(
    () => Boolean(localStorage.getItem(annotationKey(SESSION, PATH))?.includes("请澄清")),
    "Note not persisted",
  );
  check(
    localStorage.getItem(annotationKey(SESSION, PATH))?.includes("canonical EN passage"),
    "Note lost canonical EN quote",
  );

  transport.amend();
  button("Refresh").click();
  await until(
    () => document.body.textContent?.includes("Spec changed on disk") ?? false,
    "Stale spec banner missing",
  );
  check(
    approve().disabled && row(1).textContent?.includes("remain visible"),
    "Poll replaced reviewed text or allowed stale approval",
  );
  focusDoc();
  press("D");
  await until(
    () =>
      transport.blobReads() > 0 && Boolean(document.body.textContent?.includes("Approved blob")),
    "D did not load approved blob",
  );
  focusDoc();
  press("g");
  press("R");
  await until(
    () => Boolean(row(1)?.textContent?.includes("clearly visible")),
    "Explicit reload did not replace reviewed snapshot",
  );
  check(document.body.textContent?.includes("请澄清"), "Note disappeared across revisions");

  focusDoc();
  press(" ");
  press("F");
  await until(
    () => document.activeElement?.closest('[aria-label="Artifact files"]') !== null,
    "Unified switcher did not focus files",
  );
  const option = [...document.querySelectorAll<HTMLElement>("[data-artifact-file-option]")].find(
    (el) => el.textContent?.includes("spec.ts"),
  );
  check(option, "Metadata entry missing");
  option.click();
  await until(
    () =>
      Boolean(
        document.body.textContent?.includes("Areas") &&
          document.body.textContent?.includes("Amended"),
      ),
    "Spec metadata card missing",
  );
  const preview = document.querySelector<HTMLElement>('[aria-label="Artifact preview"]')!;
  preview.focus();
  await until(
    () =>
      document.activeElement === preview &&
      preview.closest("[data-desktop-region]")?.getAttribute("data-desktop-focused") === "true",
    "Artifact preview did not receive keyboard focus",
  );
  // Let the normal focus/registry commit land before the next real key stroke.
  await sleep(50);
  check(press("r"), "Raw metadata shortcut was not owned by the preview");
  await until(
    () => document.body.textContent?.includes("export default") ?? false,
    "r did not toggle raw metadata",
  );
  button("Unpin spec").click();
  await until(() => transport.pinned() === null, "Unpin did not reach Controller");
  await until(
    () =>
      Boolean(
        [...document.querySelectorAll("button")].find((el) =>
          el.textContent?.trim().startsWith("Pin spec"),
        ),
      ),
    "Pin receipt not reflected in switcher",
  );
  button("Pin spec").click();
  await until(() => transport.pinned() === "chg-k9m2p4", "Pin did not reach Controller");
  transport.close();
  button("Refresh").click();
  await until(
    () => Boolean(document.body.textContent?.includes("Closed")),
    "Closed snapshot absent from index",
  );
  preview.focus();
  await sleep(50);
  press(" ");
  press("F");
  await until(
    () => document.activeElement?.closest('[aria-label="Artifact files"]') !== null,
    "Closed spec picker did not open",
  );
  const closed = [...document.querySelectorAll<HTMLElement>("[data-artifact-file-option]")].find(
    (el) => el.textContent?.includes("Closed"),
  );
  check(closed, "Closed spec entry unavailable");
  closed.click();
  await until(
    () => Boolean(document.body.textContent?.includes("Closed · Archived")),
    "Closed archived snapshot banner missing",
  );
  check(approve().disabled, "Closed snapshot must not approve");
  return [
    "persistent canonical annotations",
    "stale approval guard and approved-blob diff",
    "unified switcher, metadata, persisted pin and closed snapshot",
  ];
}

async function checkWidgetReaders(render: (child: ReactNode) => void) {
  const pinned: WorkspaceOpenRef = { kind: "pinned_doc", doc_id: "doc-k9m2p4vt" };
  const file: WorkspaceOpenRef = { kind: "file", path: "src/reader.ts", line: 17 };
  const parsed = parseWidgetValue({
    schema: "cowboy.widget/1",
    title: "Review refs",
    root: {
      type: "stack",
      children: [
        {
          type: "button",
          id: "doc",
          label: "Open pinned doc",
          action: { kind: "open", to: pinned },
        },
        {
          type: "button",
          id: "file",
          label: "Open workspace file",
          action: { kind: "open", to: file },
        },
      ],
    },
  });
  check(parsed.ok, "Reader-first widget did not parse");
  const opened: WorkspaceOpenRef[] = [];
  render(
    <WidgetOpenRefContext.Provider value={(ref) => opened.push(ref)}>
      <WidgetView document={parsed.document} />
      <LinkNode node={{ type: "link", label: "Pinned review link", to: pinned }} />
      <FileNode node={{ type: "file", path: file.path, line: file.line! }} />
    </WidgetOpenRefContext.Provider>,
  );
  await until(
    () => Boolean(document.querySelector('[data-widget-button="doc"]')),
    "Widget open controls missing",
  );
  for (const label of [
    "Open pinned doc",
    "Open workspace file",
    "Pinned review link",
    "src/reader.ts",
  ]) {
    const control = button(label);
    check(!control.disabled, label + " was inert with host opener");
    control.click();
  }
  check(
    JSON.stringify(opened) === JSON.stringify([pinned, file, pinned, file]),
    "Widget local refs did not reach reader callback intact",
  );
  return "Reader-first widget buttons and reference leaf components dispatch local file and pinned-doc refs";
}

/** The in-session review tab (a session's message reader, as the Stage
 * renders it) shows the degraded notice with the account named, and
 * keeps the canonical English readable. */
async function checkDegradedNotice(render: (child: ReactNode) => void) {
  const prior = globalThis.fetch;
  let dispatched = 0;
  globalThis.fetch = async (input, init) => {
    const url = new URL(String(input), location.origin);
    if (!url.pathname.endsWith("/doc-translation/blocks")) return prior(input, init);
    dispatched++;
    const { blocks } = JSON.parse(String(init?.body)) as { blocks: TranslationBlock[] };
    return Response.json({
      provider_model: "codex/gpt-6-luna:low",
      degraded_reason: "sign_in_required",
      degraded_message: "Codex account “OpenAI · Pika” must sign in again before it can translate",
      account_label: "OpenAI · Pika",
      results: blocks.map((block) => ({
        id: block.id,
        block_hash: block.block_hash,
        status: "failed",
        failure_code: "sign_in_required",
      })),
    });
  };
  try {
    const text = "# Session reply\n\nThe adapter MUST NOT write `auth.json`.";
    render(
      <DesktopDocReview
        kind="message_ref"
        docPath="reply:fixture-degraded"
        title="Session reply"
        revision="sha256:degraded"
        text={text}
        sessionId={SESSION}
        initialReadingMode="bilingual"
        focused
      />,
    );
    const notice = () =>
      document
        .querySelector("[data-ui-doc-review]")
        ?.textContent?.includes(
          "English only — Codex account “OpenAI · Pika” must sign in again before it can translate.",
        ) ?? false;
    await until(notice, "In-session review tab hides the degraded notice");
    check(dispatched > 0, "Degraded fixture never dispatched");
    check(
      document.querySelector("[data-ui-doc-review]")?.textContent?.includes("MUST NOT write") ??
        false,
      "Canonical English is not readable while degraded",
    );
    // Missing, this throws: the notice keeps an explicit retry.
    button("Retry translation");
    return "In-session review tab shows the degraded notice naming the account with an explicit retry";
  } finally {
    globalThis.fetch = prior;
  }
}

/** A connected translator streams into the reader through the same rows, and the
 * Controller's own route stays unused. */
async function checkStreamingTranslator(render: (child: ReactNode) => void) {
  const prior = globalThis.fetch;
  const text = "# Session reply\n\nThe first paragraph.\n\nThe second paragraph.";
  const unit = (index: number, kind: string, source: string) => {
    const from = text.indexOf(source);
    return { index, kind, from, to: from + source.length, linePrefix: "", key: source };
  };
  const units = [
    unit(0, "heading", "Session reply"),
    unit(1, "prose", "The first paragraph."),
    unit(2, "prose", "The second paragraph."),
  ];
  let stream: ReadableStreamDefaultController<Uint8Array> | undefined;
  let blockRoute = 0;
  let left = 0;
  globalThis.fetch = async (input, init) => {
    const { pathname } = new URL(String(input), location.origin);
    if (/\/doc-translation\/(blocks|cached)$/.test(pathname)) blockRoute++;
    if (pathname.endsWith("/doc-translation/translator"))
      return Response.json({ plugin: { id: "torres", version: "1.0.0" }, connected: true });
    if (!pathname.includes("/doc-translation/documents")) return prior(input, init);
    if (pathname.endsWith("/documents"))
      return Response.json({ id: "fixture", units, states: [], degraded: null });
    if (init?.method === "DELETE") left++;
    if (!pathname.endsWith("/events")) return new Response(null, { status: 204 });
    return new Response(new ReadableStream<Uint8Array>({ start: (own) => void (stream = own) }), {
      headers: { "Content-Type": "text/event-stream" },
    });
  };
  const send = (value: object) =>
    stream!.enqueue(new TextEncoder().encode(`data: ${JSON.stringify(value)}\n\n`));
  const state = (index: number, status: string, translation?: string) =>
    send({ type: "unit", revision: 1, unit: { index, generation: 0, status, translation } });
  const reader = () => document.querySelector("[data-ui-doc-review]")?.textContent ?? "";
  const show = (mode: "bilingual" | "zh") =>
    render(
      <DesktopDocReview
        key={mode}
        kind="message_ref"
        docPath={`reply:fixture-streaming-${mode}`}
        title="Session reply"
        revision="sha256:streaming"
        text={text}
        sessionId={SESSION}
        initialReadingMode={mode}
        focused
      />,
    );
  const draft = () => {
    send({ revision: 1, degraded: null });
    state(0, "verified", "会话回复");
    state(1, "translating");
    send({ type: "delta", revision: 1, index: 1, generation: 0, text: "第一" });
  };
  try {
    show("bilingual");
    await until(() => stream !== undefined, "The reader did not open the translator");
    draft();
    await until(
      () => document.querySelector("[data-doc-translation-draft]")?.textContent === "第一",
      "Arriving text is not shown beside its source",
    );
    check(reader().includes("会话回复"), "A finished unit waited for the others");
    check(reader().includes("The second paragraph."), "Waiting text lost its source");
    state(1, "verified", "第一段。");
    await until(() => reader().includes("第一段。"), "Verified text did not replace the draft");
    check(!document.querySelector("[data-doc-translation-draft]"), "The draft stayed");

    stream = undefined;
    show("zh");
    await until(() => stream !== undefined, "The Chinese reader did not open the translator");
    check(left === 1, "The closed reader did not leave the translator");
    draft();
    await until(() => reader().includes("会话回复"), "Chinese mode shows no translation");
    check(
      reader().includes("The first paragraph.") && !reader().includes("第一"),
      "Chinese mode shows unchecked text",
    );
    check(blockRoute === 0, "A connected translator also used the block route");
    return "Connected translator streams drafts beside the source, keeps English in Chinese mode until verified, and leaves on close";
  } finally {
    globalThis.fetch = prior;
  }
}

/** A translator that is disconnected while a document is open: the reader asks
 * for its state once more and the Controller's own route takes over. */
async function checkDisconnectedTranslator(render: (child: ReactNode) => void) {
  const prior = globalThis.fetch;
  const source = "The only paragraph.";
  const units = [{ index: 0, kind: "prose", from: 0, to: source.length, linePrefix: "", key: "a" }];
  let stream: ReadableStreamDefaultController<Uint8Array> | undefined;
  let connected = true;
  let statusReads = 0;
  let refused = 0;
  let blockRoute = 0;
  globalThis.fetch = async (input, init) => {
    const { pathname } = new URL(String(input), location.origin);
    if (pathname.endsWith("/doc-translation/translator")) {
      statusReads++;
      return Response.json({ plugin: { id: "torres", version: "1.0.0" }, connected });
    }
    if (/\/doc-translation\/(blocks|cached)$/.test(pathname)) {
      const { blocks } = JSON.parse(String(init?.body)) as { blocks: TranslationBlock[] };
      const translated = pathname.endsWith("/blocks");
      if (translated) blockRoute++;
      return Response.json({
        provider_model: "fixture",
        results: translated
          ? blocks.map(({ id, block_hash }) => ({
              id,
              block_hash,
              status: "verified",
              translated_md: "唯一的一段。",
            }))
          : [],
      });
    }
    if (!pathname.includes("/doc-translation/documents")) return prior(input, init);
    if (!connected) {
      refused++;
      return Response.json({ error: { code: "translator_not_connected" } }, { status: 409 });
    }
    if (pathname.endsWith("/documents"))
      return Response.json({ id: "fixture", units, states: [], degraded: null });
    if (!pathname.endsWith("/events")) return new Response(null, { status: 204 });
    return new Response(new ReadableStream<Uint8Array>({ start: (own) => void (stream = own) }), {
      headers: { "Content-Type": "text/event-stream" },
    });
  };
  const reader = () => document.querySelector("[data-ui-doc-review]")?.textContent ?? "";
  try {
    render(
      <DesktopDocReview
        key="disconnected"
        kind="message_ref"
        docPath="reply:fixture-disconnected"
        title="Session reply"
        revision="sha256:disconnected"
        text={source}
        sessionId={SESSION}
        initialReadingMode="bilingual"
        focused
      />,
    );
    await until(() => stream !== undefined, "The reader did not open the translator");
    check(blockRoute === 0, "A connected translator also used the block route");
    const before = statusReads;
    connected = false;
    stream!.close();
    await until(
      () => reader().includes("唯一的一段。"),
      "The block route did not take over from a disconnected translator",
    );
    check(reader().includes(source), "The source was lost with the translator");
    check(refused > 0, "The reader never saw the refusal");
    check(statusReads === before + 1, "The reader did not read the state exactly once more");
    return "A translator disconnected mid-document hands over to the block route after one more state read";
  } finally {
    globalThis.fetch = prior;
  }
}

export async function runSpecReviewBrowserConformance(
  onlyPinnedDocs = false,
  capture?: () => Promise<void>,
) {
  const original = globalThis.fetch;
  const prior = {
    state: rt.state,
    presented: rt.presentedState,
    abandoned: rt.productSessionAbandoned,
  };
  const transport = fixtureTransport();
  globalThis.fetch = transport.transport;
  rt.productSessionAbandoned = true;
  const session: SessionMeta = {
    id: SESSION,
    title: "Spec review fixture",
    cwd: "/fixture",
    provider: "codex",
    status: "running",
  };
  flushSync(() =>
    setInteractiveState({
      ...rt.state,
      sessionsLoaded: true,
      sessions: [session],
      sessionsById: new Map([[SESSION, session]]),
    }),
  );
  const desktop = classifySurface({
    finePointer: true,
    hover: true,
    tabletWidth: true,
    touchCapable: false,
    desktopHost: true,
  });
  const host = document.createElement("div");
  host.style.cssText = "display:flex;width:1340px;height:650px;min-height:0";
  document.body.append(host);
  const root = createRoot(host);
  function render(child: ReactNode) {
    flushSync(() =>
      root.render(
        <SurfaceScope profile={desktop}>
          <BrowserProductTheme>
            <CssBaseline />
            <ServicesProvider services={createNoopServices()}>
              <DesktopWorkspaceProvider>
                <DesktopCommandProvider>{child}</DesktopCommandProvider>
              </DesktopWorkspaceProvider>
            </ServicesProvider>
          </BrowserProductTheme>
        </SurfaceScope>,
      ),
    );
  }
  try {
    if (onlyPinnedDocs) return await runPinnedDocsBrowserConformance(render, capture);
    // First, while the page has not yet learned that no translator is connected.
    const streaming = await checkStreamingTranslator(render);
    const disconnected = await checkDisconnectedTranslator(render);
    // Independent of the artifact browser's state: runs before it.
    const degraded = await checkDegradedNotice(render);
    render(<DesktopArtifactBrowser sessionId={SESSION} root="" focused />);
    const results = [
      degraded,
      streaming,
      disconnected,
      ...(await checkReader(transport, host)),
      ...(await checkSnapshot(transport)),
    ];
    host.style.width = "1340px";
    results.push(
      ...(await runPinnedReviewBrowserConformance((props) =>
        render(<DesktopDocReview {...props} />),
      )),
    );
    results.push(await checkWidgetReaders(render));
    results.push(...(await runPinnedDocsBrowserConformance(render, capture)));
    return results;
  } finally {
    transport.release();
    flushSync(() => root.unmount());
    host.remove();
    globalThis.fetch = original;
    rt.productSessionAbandoned = prior.abandoned;
    rt.state = prior.state;
    rt.presentedState = prior.presented;
  }
}
