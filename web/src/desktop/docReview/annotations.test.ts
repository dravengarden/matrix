import { test } from "bun:test";
import assert from "node:assert/strict";
import {
  annotationKey,
  compileReviewText,
  migrateAnnotationsToDocId,
  readDocumentNotes,
  readSessionNotes,
  reanchorNotes,
  type ReviewNote,
} from "./annotations";
import { segmentDocument } from "./blockSegmenter";

const note = (overrides: Partial<ReviewNote> = {}): ReviewNote => ({
  id: "1",
  revision: "old",
  section: "Plan",
  quote: "first\nsecond",
  blockHash: "",
  occurrence: 0,
  comment: "Clarify",
  resolved: false,
  readingMode: "en",
  ...overrides,
});

test("v2 key follows session and document, not a revision", () => {
  assert.equal(
    annotationKey("sess-a", "specs/test.md"),
    "matrix:doc-review:v2:sess-a:specs/test.md",
  );
  assert.notEqual(annotationKey("sess-a", "spec.md"), annotationKey("sess-b", "spec.md"));
  assert.notEqual(annotationKey("sess-a", "spec.md"), annotationKey("sess-a", "other.md"));
});
test("quotes multiline canonical passages and excludes resolved notes", () => {
  const result = compileReviewText("plan.md", "rev", [
    note(),
    note({ id: "2", comment: "resolved note", resolved: true }),
  ]);
  assert.ok(result.includes("plan.md @ rev"));
  assert.ok(result.includes("> first\n> second"));
  assert.ok(!result.includes("resolved note"));
});
test("exact occurrences, fuzzy changes and orphans retain their original English quote", async () => {
  const original = await segmentDocument(
    "# Plan\n\nSame.\n\nSame.\n\nThe original delivery must retain all notes.",
  );
  const duplicate = original.blocks[2]!;
  const changed = original.blocks[3]!;
  const notes = [
    note({
      quote: duplicate.enMarkdown,
      blockHash: duplicate.blockHash,
      occurrence: duplicate.occurrence,
    }),
    note({ id: "2", quote: changed.enMarkdown, blockHash: changed.blockHash }),
    note({ id: "3", quote: "Completely unrelated discarded passage." }),
  ];
  const edited = await segmentDocument(
    "# Plan\n\nInserted.\n\nSame.\n\nSame.\n\nThe updated delivery must retain all notes.",
  );
  const anchored = reanchorNotes(notes, edited.blocks);
  assert.equal(anchored[0]?.blockIndex, 3);
  assert.equal(anchored[1]?.blockIndex, 4);
  assert.equal(anchored[1]?.quote, changed.enMarkdown);
  assert.equal(anchored[2]?.orphaned, true);
  assert.match(compileReviewText("a", "new", anchored), /orphaned/);
});
test("Chinese comments include a bounded translated view but canonical quotes remain English", () => {
  const compiled = compileReviewText("spec.md", "new", [
    note({
      readingMode: "zh",
      translatedQuote: "中文".repeat(1000),
      quote: "MUST retain notes",
      comment: "请澄清",
    }),
  ]);
  assert.match(compiled, /^The reviewer read a machine-translated Chinese view/);
  assert.match(compiled, /canonical source of truth in Git is English/);
  assert.match(compiled, /> MUST retain notes/);
  assert.match(compiled, /Translated view seen by reviewer:/);
  assert.ok(compiled.length < 1800);
  assert.match(compiled, /请澄清/);
});

function withStorage(run: (records: Map<string, string>) => void, refuseKey?: string) {
  const prior = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  const records = new Map<string, string>();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      get length() {
        return records.size;
      },
      key: (i: number) => [...records.keys()][i] ?? null,
      getItem: (key: string) => records.get(key) ?? null,
      setItem(key: string, value: string) {
        if (key === refuseKey) throw new Error("storage full");
        records.set(key, value);
      },
    },
  });
  try {
    run(records);
  } finally {
    if (prior) Object.defineProperty(globalThis, "localStorage", prior);
    else Reflect.deleteProperty(globalThis, "localStorage");
  }
}

const SESSION = "sess-a";
const PATH = "plan.md";
const DOC = "doc-k9m2p4vt";
const OTHER_DOC = "doc-k9m2p4vw";

test("doc keys are immutable across retargeting and detachment and never collide with v2 paths", () => {
  const key = annotationKey(SESSION, PATH, DOC);
  assert.equal(key, annotationKey("unbound", PATH, DOC));
  assert.equal(key, annotationKey("sess-b", "another.md", DOC));
  assert.notEqual(key, annotationKey("unbound", PATH, OTHER_DOC));
  assert.notEqual(key, annotationKey(SESSION, PATH));
});

test("pin migration moves legacy notes, preserves destination edits and is idempotent", () =>
  withStorage((records) => {
    const legacyKey = annotationKey(SESSION, PATH);
    const docKey = annotationKey(SESSION, PATH, DOC);
    const edited = note({ comment: "Edited after pin", resolved: true });
    const other = note({ id: "2", comment: "Other path note" });
    records.set(legacyKey, JSON.stringify([note(), other]));
    records.set(docKey, JSON.stringify([edited]));
    records.set(annotationKey("sess-b", PATH), JSON.stringify([note({ id: "foreign" })]));
    migrateAnnotationsToDocId(SESSION, PATH, DOC);
    migrateAnnotationsToDocId(SESSION, PATH, DOC);
    assert.deepEqual(readDocumentNotes("unbound", PATH, DOC), [edited, other]);
    assert.deepEqual(readDocumentNotes(SESSION, PATH), []);
    assert.equal(Object.keys(readSessionNotes(SESSION)).length, 0);
    assert.equal(readDocumentNotes("sess-b", PATH)[0]?.id, "foreign");
    migrateAnnotationsToDocId(SESSION, PATH, OTHER_DOC);
    assert.deepEqual(readDocumentNotes("unbound", PATH, OTHER_DOC), []);
  }));

test("revision-keyed v1 notes migrate once without resurrection or unbound collisions", () =>
  withStorage((records) => {
    records.set(
      "cowboy:doc-review:v1:" + JSON.stringify([`${SESSION}:${PATH}`, "rev1"]),
      JSON.stringify([note()]),
    );
    records.set(annotationKey("unbound", PATH), JSON.stringify([note({ id: "unbound" })]));
    migrateAnnotationsToDocId(SESSION, PATH, DOC);
    assert.equal(readDocumentNotes(SESSION, PATH, DOC)[0]?.revision, "rev1");
    assert.deepEqual(readDocumentNotes(SESSION, PATH), []);
    migrateAnnotationsToDocId("unbound", PATH, OTHER_DOC);
    assert.deepEqual(readDocumentNotes("unbound", PATH, OTHER_DOC), []);
    assert.equal(readDocumentNotes("unbound", PATH)[0]?.id, "unbound");
  }));

test("a failed pin migration never retires the original annotations", () =>
  withStorage(
    (records) => {
      records.set(annotationKey(SESSION, PATH), JSON.stringify([note()]));
      migrateAnnotationsToDocId(SESSION, PATH, DOC);
      assert.deepEqual(readDocumentNotes(SESSION, PATH), [note()]);
    },
    annotationKey(SESSION, PATH, DOC),
  ));

test("pinned notes carry their document and originating session even when staged elsewhere", () => {
  assert.match(
    compileReviewText(PATH, "rev", [note()], { docId: DOC, sessionId: SESSION }),
    /doc_id: doc-k9m2p4vt · Originating session: sess-a/,
  );
  assert.match(
    compileReviewText(PATH, "rev", [note()], { docId: DOC, sessionId: null }),
    /doc_id: doc-k9m2p4vt · Originating session: deleted or unavailable/,
  );
  assert.equal(compileReviewText(PATH, "rev", [note({ resolved: true })], { docId: DOC }), "");
});
