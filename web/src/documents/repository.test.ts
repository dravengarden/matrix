import { test } from "../../../next/gui/fixture/time.ts";
import { assertEquals, assertRejects } from "../../../tools/test-assert.ts";
import type { ClientSnapshot, LocalPersistence } from "@cowboy/state-sync";
import { configureInactivePayloadBudget, MIB } from "../clientResources/payloadBudget";
import { createDraftRepository } from "./repository.ts";
import { sanitizeDraftTitle } from "./repositoryPurge.ts";
import {
  type DraftDocument,
  type DraftMutationArgs,
  expectedRevision,
  projectDraft,
  snapshotSummary,
} from "./model.ts";

function fixture() {
  const local = new Map<string, ClientSnapshot<DraftDocument | null>>();
  const server = new Map<string, DraftDocument>();
  const tombstones = new Map<string, number>();
  const operations = new Map<string, string>();
  let holdList: (() => Promise<void>) | undefined;
  let holdHistory: (() => Promise<void>) | undefined;
  const history: DraftDocument[] = [];
  const notices: string[] = [];
  const requests: string[] = [];
  const lifetime = new AbortController();
  let blocked = false;
  let offline = false;
  let gateway = false;
  let dropReply = false;
  let refuseRename = false;
  // False: a Controller from before the History index.
  let indexed = true;
  let saving: (() => Promise<void>) | undefined;
  let index: unknown = null;
  const client = (
    local: Map<string, ClientSnapshot<DraftDocument | null>>,
    offline: () => boolean,
  ) =>
    createDraftRepository({
      signal: lifetime.signal,
      persistence: (
        id,
      ): LocalPersistence<ClientSnapshot<DraftDocument | null>> => ({
        load: () => Promise.resolve(local.get(id) ?? null),
        save: async (snapshot) => {
          if (blocked) throw new Error("quota");
          await saving?.();
          local.set(id, structuredClone(snapshot));
        },
      }),
      cache: {
        load: () => Promise.resolve(index as never),
        save: (value) => {
          index = value;
          return Promise.resolve();
        },
        discard: () => Promise.resolve(),
      },
      localIds: () => Promise.resolve([...local.keys()]),
      peekLocal: (id) => Promise.resolve(local.has(id) ? structuredClone(local.get(id)!) : null),
      discardLocal: (id) => {
        local.delete(id);
        return Promise.resolve();
      },
      discardLocalIf: (id, check) => {
        const stored = local.has(id) ? structuredClone(local.get(id)!) : null;
        if (!check(stored)) return Promise.resolve(false);
        local.delete(id);
        return Promise.resolve(true);
      },
      notify: (message) => notices.push(message),
      request: (path, init) => {
        if (offline()) return Promise.reject(new Error("offline"));
        requests.push(path);
        if (path === "/api/drafts") {
          const snapshotEntries = [...server.values()];
          const gate = holdList;
          if (gate) {
            holdList = undefined;
            return gate().then(() => Response.json({ entries: snapshotEntries }));
          }
          return Promise.resolve(Response.json({ entries: snapshotEntries }));
        }
        if (path === "/api/drafts/purge") {
          const body = JSON.parse(String(init?.body)) as {
            targets: { id: string; expected_revision: number; expected_trashed_at_ms: number }[];
          };
          const entries: { id: string; revision: number }[] = [];
          for (const target of body.targets) {
            const current = server.get(target.id);
            if (!current || !current.deleted || current.revision !== target.expected_revision || current.trashed_at_ms !== target.expected_trashed_at_ms) {
              return Promise.resolve(Response.json({ error: "Draft changed since Trash was opened" }, { status: 409 }));
            }
          }
          for (const target of body.targets) {
            const current = server.get(target.id)!;
            server.delete(target.id);
            tombstones.set(target.id, current.revision + 1);
            entries.push({ id: target.id, revision: current.revision + 1 });
          }
          return Promise.resolve(Response.json({ purged: entries.map((e) => e.id), entries }));
        }
        if (path === "/api/drafts/mutations") {
          // A proxy in front of a restarting controller: no JSON body.
          if (gateway) {
            return Promise.resolve(new Response("", { status: 502 }));
          }
          const args = JSON.parse(String(init?.body)) as DraftMutationArgs & {
            operation_id: string;
          };
          const purgedRev = tombstones.get(args.document_id);
          if (purgedRev !== undefined) {
            return Promise.resolve(
              Response.json({ error: "Purged", id: args.document_id, purged: true, revision: purgedRev }, { status: 410 }),
            );
          }
          const current = server.get(args.document_id) ?? null;
          if (refuseRename && args.change.type === "rename")
            return Promise.resolve(Response.json({ error: "Rename refused" }, { status: 422 }));
          if (
            args.change.type === "write" &&
            args.change.body.includes("OVERSIZE")
          ) {
            return Promise.resolve(
              Response.json({ error: "Too large" }, { status: 422 }),
            );
          }
          if (operations.has(args.operation_id)) {
            return Promise.resolve(Response.json(current));
          }
          if (
            args.change.type !== "create" &&
            (!current ||
              expectedRevision(current, args.change) !== args.expected_revision)
          ) {
            return Promise.resolve(
              Response.json({ current, error: "Conflict" }, { status: 409 }),
            );
          }
          const next = projectDraft(current, {
            ...args,
            authored_at_ms: Date.now(),
          })!;
          server.set(next.id, next);
          operations.set(args.operation_id, next.id);
          if (dropReply) {
            dropReply = false;
            return Promise.reject(new Error("timeout"));
          }
          return Promise.resolve(Response.json(next));
        }
        if (path.endsWith("/history")) {
          return Promise.resolve(Response.json(history));
        }
        if (path.endsWith("/history/index")) {
          if (!indexed) return Promise.resolve(new Response("", { status: 404 }));
          return Promise.resolve(Response.json(history.map(snapshotSummary)));
        }
        const snapshot = /\/history\/(\d+)$/.exec(path);
        if (snapshot) {
          const kept = indexed ? history.find((d) => d.revision === Number(snapshot[1])) : undefined;
          const response = kept ? Response.json(kept) : Response.json({}, { status: 404 });
          return holdHistory ? holdHistory().then(() => response) : Promise.resolve(response);
        }
        const row = server.get(path.split("/").at(-1)!);
        return Promise.resolve(
          row ? Response.json(row) : Response.json({}, { status: 404 }),
        );
      },
    });
  const create = () => client(local, () => offline);
  return {
    create,
    /** Another device of the same account: its own storage and connection. */
    device: () => {
      let disconnected = false;
      const deviceLocal = new Map<string, ClientSnapshot<DraftDocument | null>>();
      return {
        local: deviceLocal,
        repository: client(deviceLocal, () => disconnected),
        offline: (value: boolean) => {
          disconnected = value;
        },
      };
    },
    local,
    server,
    requests,
    operations,
    history,
    notices,
    setHoldList(fn: (() => Promise<void>) | undefined) { holdList = fn; },
    setHoldHistory(fn: (() => Promise<void>) | undefined) { holdHistory = fn; },
    block: () => {
      blocked = true;
    },
    offline: (value: boolean) => {
      offline = value;
    },
    gateway: (value: boolean) => {
      gateway = value;
    },
    cacheIndex: (entries: readonly DraftDocument[]) => {
      index = entries.map(({ body: _b, attachments: _a, ...entry }) => entry);
    },
    legacyHistory: () => {
      indexed = false;
    },
    /** The next accepted mutation is applied, but its reply never arrives. */
    dropReply: () => {
      dropReply = true;
    },
    refuseRename: (value: boolean) => { refuseRename = value; },
    /** Runs inside every local save, before it becomes durable. */
    whileSaving: (hook: (() => Promise<void>) | undefined) => {
      saving = hook;
    },
  };
}
async function settle(check: () => boolean): Promise<void> {
  for (let i = 0; i < 100; i++) {
    if (check()) return;
    await new Promise((resolve) => setTimeout(resolve, 2));
  }
  throw new Error("Draft owner did not settle");
}

test("storage failure never sends authored content", async () => {
  const f = fixture();
  const repository = f.create();
  f.block();
  await assertRejects(() =>
    repository.create("Private text", null, "document", "Unsaved")
  );
  assertEquals(f.requests, []);
  assertEquals(f.server.size, 0);
  await repository.dispose().catch(() => undefined);
});

test("offline create and edits survive reload and replay exactly once", async () => {
  const f = fixture();
  f.offline(true);
  const first = f.create();
  const id = await first.create("离线文档", null, "document", "initial");
  assertEquals(/^doc-[0123456789abcdefghjkmnpqrstvwxyz]{8}$/.test(id), true);
  await first.document(id).change({
    type: "write",
    body: "离线编辑 📝",
    attachments: [],
  });
  assertEquals(f.server.size, 0);
  assertEquals(first.document(id).get().document?.body, "离线编辑 📝");
  await first.dispose();
  f.offline(false);
  const second = f.create();
  await second.start();
  await settle(() => second.document(id).get().phase === "saved");
  assertEquals(f.server.get(id)?.body, "离线编辑 📝");
  assertEquals(f.server.get(id)?.body_revision, 2);
  await second.document(id).retry();
  assertEquals(f.operations.size, 2);
  await second.dispose();
});

test("an ancestor-less competing write is kept as a copy and never blocks the document", async () => {
  const f = fixture();
  const first = f.create();
  const id = await first.create("Draft", null, "document", "base");
  await settle(() => first.document(id).get().phase === "saved");
  f.server.set(id, {
    ...f.server.get(id)!,
    body: "other device",
    revision: 2,
    body_revision: 2,
  });
  await first.document(id).refresh();
  // An outbox write queued by an older client: a stale revision, no base.
  await first.document(id).change({
    type: "write",
    body: "my unsaved typing",
    attachments: [],
  }, 1);
  await settle(() =>
    first.document(id).get().phase === "saved" &&
    [...f.server.values()].some((d) => d.body === "my unsaved typing")
  );
  assertEquals(f.server.get(id)?.body, "other device");
  assertEquals(first.document(id).get().document?.body, "other device");
  const copy = [...f.server.values()].find((d) => d.id !== id)!;
  assertEquals(copy.title, "Draft (conflicted copy)");
  assertEquals(f.notices.length, 1);
  // Later edits save normally.
  await first.document(id).change({
    type: "write",
    body: "other device, continued",
    attachments: [],
  });
  await settle(() => f.server.get(id)?.body === "other device, continued");
  await first.dispose();
});

test("an ancestor-less write merges through the server's recovery history", async () => {
  const f = fixture();
  const first = f.create();
  const id = await first.create("Draft", null, "document", "alpha beta");
  await settle(() => first.document(id).get().phase === "saved");
  f.history.push(f.server.get(id)!);
  f.server.set(id, {
    ...f.server.get(id)!,
    body: "alpha beta gamma",
    revision: 2,
    body_revision: 2,
  });
  await first.document(id).change({
    type: "write",
    body: "ALPHA beta",
    attachments: [],
  }, 1);
  await settle(() => f.server.get(id)?.body === "ALPHA beta gamma");
  assertEquals(f.server.size, 1);
  assertEquals(f.notices, []);
  await first.dispose();
});

test("a write refused by a newer server text merges both edits and resends", async () => {
  const f = fixture();
  const phone = f.create();
  const id = await phone.create(
    "Draft",
    null,
    "document",
    "first line\nsecond line\n",
  );
  await settle(() => phone.document(id).get().phase === "saved");
  // Another device appended while this one was offline.
  f.server.set(id, {
    ...f.server.get(id)!,
    body: "first line\nsecond line\nfrom desktop\n",
    revision: 2,
    body_revision: 2,
  });
  f.offline(true);
  await phone.document(id).change({
    type: "write",
    body: "first line edited\nsecond line\n",
    attachments: [],
  });
  await phone.document(id).change({
    type: "write",
    body: "first line edited twice\nsecond line\n",
    attachments: [],
  });
  f.offline(false);
  await phone.document(id).retry();
  await settle(() =>
    phone.document(id).get().phase === "saved" &&
    f.server.get(id)?.body_revision === 3
  );
  assertEquals(
    f.server.get(id)?.body,
    "first line edited twice\nsecond line\nfrom desktop\n",
  );
  assertEquals(phone.document(id).get().document?.body, f.server.get(id)?.body);
  await phone.dispose();
});

test("an editor writing against stale content merges with the newer replica", async () => {
  const f = fixture();
  const first = f.create();
  const id = await first.create("Draft", null, "document", "alpha beta");
  await settle(() => first.document(id).get().phase === "saved");
  f.server.set(id, {
    ...f.server.get(id)!,
    body: "alpha beta gamma",
    revision: 2,
    body_revision: 2,
  });
  await first.document(id).refresh();
  await first.document(id).change(
    { type: "write", body: "ALPHA beta", attachments: [] },
    undefined,
    { body: "alpha beta", attachments: [] },
  );
  await settle(() => first.document(id).get().phase === "saved");
  assertEquals(f.server.get(id)?.body, "ALPHA beta gamma");
  await first.dispose();
});

test("a refused rename is reapplied over the newer metadata", async () => {
  const f = fixture();
  const first = f.create();
  const id = await first.create("Old", null, "document", "body");
  await settle(() => first.document(id).get().phase === "saved");
  f.server.set(id, {
    ...f.server.get(id)!,
    title: "Elsewhere",
    revision: 2,
    metadata_revision: 2,
  });
  await first.document(id).change({ type: "rename", title: "Mine" }, 1);
  await settle(() =>
    first.document(id).get().phase === "saved" &&
    f.server.get(id)?.title === "Mine"
  );
  assertEquals(f.server.get(id)?.metadata_revision, 3);
  await first.dispose();
});

test("acknowledged rename survives a metadata rebase and waits for the server receipt", async () => {
  const f = fixture();
  const first = f.create();
  const id = await first.create("Old", null, "document", "body");
  const owner = first.document(id);
  await settle(() => owner.get().phase === "saved");
  f.server.set(id, {
    ...f.server.get(id)!,
    title: "Elsewhere", revision: 2, metadata_revision: 2,
  });
  await owner.rename("Mine");
  assertEquals(f.server.get(id)?.title, "Mine");
  assertEquals(f.server.get(id)?.metadata_revision, 3);
  await first.dispose();
});

test("addressed draft rename refusal rolls back only that metadata intent and permits Retry", async () => {
  const f = fixture();
  const repository = f.create();
  const id = await repository.create("Old", null, "document", "body");
  const owner = repository.document(id);
  await settle(() => owner.get().phase === "saved");
  f.refuseRename(true);
  await assertRejects(() => owner.rename("Refused"));
  assertEquals(owner.get().document?.title, "Old");
  assertEquals(repository.get().entries.find((entry) => entry.id === id)?.title, "Old");
  assertEquals(owner.get().document?.body, "body");
  f.refuseRename(false);
  await owner.rename("Retry");
  assertEquals(f.server.get(id)?.title, "Retry");
  await repository.dispose();
});

test("a pushed revision refreshes only an open document that lacks it", async () => {
  const f = fixture();
  const first = f.create();
  const id = await first.create("Draft", null, "document", "body");
  await settle(() => first.document(id).get().phase === "saved");
  await first.start();
  const before = f.requests.filter((p) => p === `/api/drafts/${id}`).length;
  first.announce({ [id]: { ...f.server.get(id)!, body: undefined } });
  f.server.set(id, {
    ...f.server.get(id)!,
    body: "pushed",
    revision: 2,
    body_revision: 2,
  });
  first.announce({
    [id]: {
      id,
      kind: "document",
      title: "Draft",
      parent_id: null,
      revision: 2,
      body_revision: 2,
      metadata_revision: 1,
      updated_at_ms: 1,
      deleted: false,
    },
  });
  await settle(() => first.document(id).get().document?.body === "pushed");
  assertEquals(
    f.requests.filter((p) => p === `/api/drafts/${id}`).length,
    before + 1,
  );
  assertEquals(
    first.get().entries.find((e) => e.id === id)?.revision,
    2,
  );
  await first.dispose();
});

test("merging a refused write never shows an older text than the local one", async () => {
  const f = fixture();
  const phone = f.create();
  const id = await phone.create("Draft", null, "document", "one\ntwo\n");
  const owner = phone.document(id);
  await settle(() => owner.get().phase === "saved");
  f.server.set(id, {
    ...f.server.get(id)!,
    body: "one\ntwo\nthree\n",
    revision: 2,
    body_revision: 2,
  });
  const shown: string[] = [];
  owner.subscribe(() => shown.push(owner.get().document?.body ?? ""));
  await owner.change({ type: "write", body: "ONE\ntwo\n", attachments: [] });
  await settle(() =>
    owner.get().phase === "saved" &&
    f.server.get(id)?.body === "ONE\ntwo\nthree\n"
  );
  // Neither the pre-edit text nor the remote text without the local edit: an
  // open editor would fold either one in as if another device had typed it.
  assertEquals(shown.filter((body) => !body.startsWith("ONE")), []);
  await phone.dispose();
});

test("a write authored while a refused write is merged survives", async () => {
  const f = fixture();
  const phone = f.create();
  const id = await phone.create("Draft", null, "document", "one\ntwo\n");
  const owner = phone.document(id);
  await settle(() => owner.get().phase === "saved");
  f.server.set(id, {
    ...f.server.get(id)!,
    body: "one\ntwo\nthree\n",
    revision: 2,
    body_revision: 2,
  });
  await owner.change({ type: "write", body: "ONE\ntwo\n", attachments: [] });
  // The next local save is the merge of the refused write. The editor's
  // autosave lands exactly then, authored against its last written text.
  let typed: Promise<void> | undefined;
  f.whileSaving(async () => {
    if (typed) return;
    typed = owner.change(
      { type: "write", body: "ONE\ntwo\nextra\n", attachments: [] },
      undefined,
      { body: "ONE\ntwo\n", attachments: [] },
    );
    await new Promise((resolve) => setTimeout(resolve, 5));
  });
  await settle(() => typed !== undefined);
  await typed;
  f.whileSaving(undefined);
  await settle(() =>
    owner.get().phase === "saved" &&
    owner.get().document?.body === f.server.get(id)?.body
  );
  assertEquals(f.server.get(id)?.body, "ONE\ntwo\nthree\nextra\n");
  assertEquals(f.server.size, 1);
  assertEquals(f.notices, []);
  await phone.dispose();
});

test("a gateway reply without JSON keeps the write queued instead of failing it", async () => {
  const f = fixture();
  const first = f.create();
  const id = await first.create("Draft", null, "document", "base");
  const owner = first.document(id);
  await settle(() => owner.get().phase === "saved");
  f.gateway(true);
  await owner.change({ type: "write", body: "typed", attachments: [] });
  await settle(() => owner.get().phase !== "saving");
  assertEquals(owner.get().phase, "local");
  assertEquals(owner.get().document?.body, "typed");
  f.gateway(false);
  await owner.retry();
  await settle(() => owner.get().phase === "saved");
  assertEquals(f.server.get(id)?.body, "typed");
  await first.dispose();
});

test("a write the server rejects does not block the corrected text", async () => {
  const f = fixture();
  const first = f.create();
  const id = await first.create("Draft", null, "document", "base");
  const owner = first.document(id);
  await settle(() => owner.get().phase === "saved");
  await owner.change({ type: "write", body: "OVERSIZE", attachments: [] });
  await settle(() => owner.get().phase === "error");
  assertEquals(owner.get().error, "Too large");
  assertEquals(owner.get().document?.body, "OVERSIZE");
  // Polling does not upload the same rejected content again.
  const sent = f.requests.filter((p) => p === "/api/drafts/mutations").length;
  await first.refresh();
  await new Promise((resolve) => setTimeout(resolve, 10));
  assertEquals(
    f.requests.filter((p) => p === "/api/drafts/mutations").length,
    sent,
  );
  assertEquals(owner.get().phase, "error");
  await owner.change({ type: "write", body: "fits now", attachments: [] });
  await settle(() => owner.get().phase === "saved");
  assertEquals(f.server.get(id)?.body, "fits now");
  assertEquals(f.server.get(id)?.body_revision, 2);
  await first.dispose();
});

test("writes queued offline fold behind the one already dispatched", async () => {
  const f = fixture();
  const first = f.create();
  await first.start();
  const id = await first.create("Draft", null, "document", "base");
  const owner = first.document(id);
  await settle(() => owner.get().phase === "saved");
  f.offline(true);
  for (const body of ["one", "one two", "one two three"]) {
    await owner.change({ type: "write", body, attachments: [] });
  }
  // The first one was dispatched and keeps its identity; the rest fold.
  await settle(() => f.local.get(id)?.pending.length === 2);
  assertEquals(owner.get().document?.body, "one two three");
  // A title change after the fold still reaches the sidebar index.
  await owner.change({ type: "rename", title: "Renamed" });
  assertEquals(first.get().entries.find((e) => e.id === id)?.title, "Renamed");
  f.offline(false);
  const sent = f.requests.filter((p) => p === "/api/drafts/mutations").length;
  await owner.retry();
  await settle(() => owner.get().phase === "saved");
  assertEquals(f.server.get(id)?.body, "one two three");
  assertEquals(f.server.get(id)?.body_revision, 3);
  assertEquals(f.server.get(id)?.title, "Renamed");
  assertEquals(
    f.requests.filter((p) => p === "/api/drafts/mutations").length,
    sent + 3,
  );
  await first.dispose();
});

test("a write whose reply was lost is retried, not merged with its own text", async () => {
  const f = fixture();
  const first = f.create();
  const id = await first.create("Draft", null, "document", "a");
  const owner = first.document(id);
  await settle(() => owner.get().phase === "saved");
  f.dropReply();
  await owner.change({ type: "write", body: "a b", attachments: [] });
  await settle(() => owner.get().phase === "local");
  assertEquals(f.server.get(id)?.body, "a b");
  // Issue both writes before either can be dispatched: whether a write that
  // has already left folds with a later one depends on the runtime's task
  // ordering, which is not what this test is about.
  await Promise.all(["a b c", "a b c d"].map((body) =>
    owner.change({ type: "write", body, attachments: [] })
  ));
  await settle(() => owner.get().phase === "saved");
  assertEquals(f.server.get(id)?.body, "a b c d");
  assertEquals(f.server.get(id)?.body_revision, 3);
  await first.dispose();
});

test("two devices editing through outages converge without losing a word", async () => {
  for (let seed = 1; seed <= 60; seed++) {
    let state = seed;
    const random = (bound: number): number => {
      state = (state * 1103515245 + 12345) & 0x7fffffff;
      return state % bound;
    };
    const f = fixture();
    const devices = [f.device(), f.device()];
    const id = await devices[0]!.repository.create(
      "Shared",
      null,
      "document",
      "alpha beta gamma delta",
    );
    await settle(() =>
      devices[0]!.repository.document(id).get().phase === "saved"
    );
    await devices[1]!.repository.document(id).refresh();
    const typed: string[] = [];
    for (let step = 0; step < 30; step++) {
      const device = devices[random(2)]!;
      const owner = device.repository.document(id);
      const action = random(10);
      if (action < 6) {
        const body = owner.get().document!.body;
        const words = body.split(" ");
        const word = `w${typed.length}`;
        typed.push(word);
        words.splice(random(words.length + 1), 0, word);
        await owner.change(
          { type: "write", body: words.join(" "), attachments: [] },
          undefined,
          { body, attachments: [] },
        );
      } else if (action < 8) device.offline(random(2) === 0);
      else if (action === 8) f.dropReply();
      else await owner.refresh();
      if (random(3) === 0) await new Promise((r) => setTimeout(r, 1));
    }
    for (const device of devices) device.offline(false);
    const owners = devices.map((d) => d.repository.document(id));
    for (let round = 0; round < 50; round++) {
      for (const owner of owners) {
        await owner.retry();
        await owner.refresh();
      }
      await new Promise((r) => setTimeout(r, 2));
      const body = f.server.get(id)!.body;
      if (
        owners.every((o) =>
          o.get().phase === "saved" && o.get().document?.body === body
        )
      ) break;
    }
    const body = f.server.get(id)!.body;
    for (const owner of owners) {
      assertEquals(owner.get().phase, "saved", `seed ${seed}`);
      assertEquals(owner.get().document?.body, body, `seed ${seed}`);
    }
    const words = body.split(" ");
    for (const word of ["alpha", "beta", "gamma", "delta", ...typed]) {
      assertEquals(
        words.filter((w) => w === word).length,
        1,
        `seed ${seed}: ${word} in ${body}`,
      );
    }
    assertEquals(f.server.size, 1, `seed ${seed}`);
    assertEquals(f.notices, [], `seed ${seed}`);
    for (const device of devices) await device.repository.dispose();
  }
});

test("a rejected write does not hold back a rename, and stays reported", async () => {
  const f = fixture();
  const first = f.create();
  const id = await first.create("Draft", null, "document", "base");
  const owner = first.document(id);
  await settle(() => owner.get().phase === "saved");
  await owner.change({ type: "write", body: "OVERSIZE", attachments: [] });
  await settle(() => owner.get().phase === "error");
  await owner.change({ type: "rename", title: "Renamed" });
  await settle(() => f.server.get(id)?.title === "Renamed");
  await settle(() => owner.get().phase === "error");
  assertEquals(owner.get().error, "Too large");
  assertEquals(owner.get().document?.body, "OVERSIZE");
  assertEquals(f.server.get(id)?.body, "base");
  // Polling leaves the rejected text alone.
  const sent = f.requests.filter((p) => p === "/api/drafts/mutations").length;
  await first.refresh();
  await new Promise((resolve) => setTimeout(resolve, 10));
  assertEquals(
    f.requests.filter((p) => p === "/api/drafts/mutations").length,
    sent,
  );
  await owner.change({ type: "write", body: "fits now", attachments: [] });
  await settle(() => owner.get().phase === "saved");
  assertEquals(f.server.get(id)?.body, "fits now");
  assertEquals(f.server.get(id)?.title, "Renamed");
  await first.dispose();
});

test("a rename queued offline outranks a newer cached index entry", async () => {
  const f = fixture();
  const first = f.create();
  const id = await first.create("Old", null, "document", "body");
  await settle(() => first.document(id).get().phase === "saved");
  await first.dispose();
  // The index later heard of a newer revision this replica never fetched.
  f.cacheIndex([{ ...f.server.get(id)!, title: "Elsewhere", revision: 5 }]);
  f.offline(true);
  const second = f.create();
  await second.start();
  assertEquals(
    second.get().entries.find((e) => e.id === id)?.title,
    "Elsewhere",
  );
  await second.document(id).change({ type: "rename", title: "Mine" });
  assertEquals(second.get().entries.find((e) => e.id === id)?.title, "Mine");
  await second.dispose();
});

test("History lists versions without content and fetches one at a time", async () => {
  for (const legacy of [false, true]) {
    const f = fixture();
    if (legacy) f.legacyHistory();
    const first = f.create();
    const id = await first.create("Draft", null, "document", "one");
    await settle(() => first.document(id).get().phase === "saved");
    for (const [revision, body] of [[1, "one"], [2, "one two"]] as const) {
      f.history.unshift({
        ...f.server.get(id)!,
        body,
        revision,
        body_revision: revision,
      });
    }
    const index = await first.historyIndex(id);
    assertEquals(index.map((v) => [v.revision, v.preview, v.characters]), [
      [2, "one two", 7],
      [1, "one", 3],
    ]);
    const before = f.requests.length;
    assertEquals((await first.historySnapshot(id, 1)).body, "one");
    // A kept version never changes: the second open reads the cache.
    assertEquals((await first.historySnapshot(id, 1)).body, "one");
    assertEquals(f.requests.length - before, legacy ? 0 : 1);
    const prefetch = new AbortController();
    await first.prefetchHistory(id, [2, 1], prefetch.signal);
    assertEquals(f.requests.length - before, legacy ? 0 : 2);
    if (!legacy) {
      assertEquals(
        f.requests.filter((p) => p.endsWith(`/history`)).length,
        0,
        "the full history list is never downloaded",
      );
    }
    await first.dispose();
  }
});

for (const legacy of [false, true]) {
  test(`History reopens cold attachment-heavy versions within the shared byte budget (${legacy ? "legacy" : "indexed"})`, async () => {
    configureInactivePayloadBudget("mobile");
    const f = fixture();
    if (legacy) f.legacyHistory();
    const repository = f.create();
    try {
      const id = await repository.create("Draft", null, "document", "current");
      await settle(() => repository.document(id).get().phase === "saved");
      const current = f.server.get(id)!;
      const data = "YQ==".repeat(3 * MIB / 4);
      for (let revision = 1; revision <= 3; revision++) {
        f.history.unshift({
          ...current,
          revision,
          body_revision: revision,
          body: `saved version ${revision}`,
          attachments: [{
            id: "large",
            name: "capture.png",
            mimeType: "image/png",
            isImage: true,
            previewUrl: `data:image/png;base64,${data}`,
            block: { type: "image", data, mimeType: "image/png" },
          }],
        });
      }
      assertEquals((await repository.historyIndex(id)).map(({ revision }) => revision), [3, 2, 1]);
      const route = `/api/drafts/${id}/history`;
      if (!legacy) {
        for (let revision = 1; revision <= 3; revision++) await repository.historySnapshot(id, revision);
      }
      const before = f.requests.length;
      assertEquals((await repository.historySnapshot(id, 3)).body, "saved version 3");
      if (legacy) await repository.prefetchHistory(id, [1], new AbortController().signal);
      assertEquals(f.requests.length, before);

      const restored = await repository.historySnapshot(id, 1);
      assertEquals(restored.body, "saved version 1");
      assertEquals(restored.attachments[0]?.block.data, data);
      assertEquals(f.requests.slice(before), [legacy ? route : `${route}/1`]);
    } finally {
      await repository.dispose();
    }
  });
}

test("purging a document revokes a history response that already left the server", async () => {
  const f = fixture();
  const repository = f.create();
  try {
    const id = await repository.create("Draft", null, "document", "retired", [], { trashed: true });
    await settle(() => repository.document(id).get().phase === "saved");
    const document = f.server.get(id)!;
    f.history.push(document);
    const began = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    f.setHoldHistory(() => { began.resolve(); return release.promise; });
    const reading = repository.historySnapshot(id, document.revision);
    const outcome = assertRejects(() => reading, Error, "This version is no longer kept");
    try {
      await began.promise;
      const purged = await repository.purge([{
        id,
        expected_revision: document.revision,
        expected_trashed_at_ms: document.trashed_at_ms!,
      }]);
      assertEquals(purged, [{ id, revision: document.revision + 1 }]);
    } finally {
      release.resolve();
    }
    await outcome;
  } finally {
    await repository.dispose();
  }
});

test("purge uses optimistic targets, deletes local IndexedDB storage, and blocks stale announcements", async () => {
  const f = fixture();
  const primary = f.create();
  const peer = f.device();
  const id = await primary.create("Scratch note", null, "document", "temporary", [], {
    trashed: true,
    source_session_id: "sess-origin",
  });
  await settle(() => primary.document(id).get().phase === "saved");
  const saved = f.server.get(id)!;
  assertEquals(saved.deleted, true);
  assertEquals(typeof saved.trashed_at_ms, "number");
  assertEquals(saved.source_session_id, "sess-origin");

  await peer.repository.refresh();
  assertEquals(peer.repository.get().entries.some((entry) => entry.id === id), true);

  // Stale revision is rejected without removing the draft.
  await assertRejects(
    () => primary.purge([{ id, expected_revision: saved.revision + 1, expected_trashed_at_ms: saved.trashed_at_ms! }]),
    Error,
    "Draft changed",
  );
  assertEquals(f.server.has(id), true);

  // Exact optimistic target succeeds, deletes IndexedDB record, and survives reload without resurrecting.
  const purged = await primary.purge([{
    id,
    expected_revision: saved.revision,
    expected_trashed_at_ms: saved.trashed_at_ms!,
  }]);
  assertEquals(purged, [{ id, revision: saved.revision + 1 }]);
  assertEquals(f.server.has(id), false);
  assertEquals(f.local.has(id), false);
  assertEquals(primary.get().entries.some((entry) => entry.id === id), false);
  await primary.dispose();

  const reloaded = f.create();
  await reloaded.start();
  await reloaded.refresh();
  assertEquals(reloaded.get().entries.some((entry) => entry.id === id), false);

  // Peer evicts on revisioned purge announcement and ignores an older out-of-order announcement.
  peer.repository.announce({ [id]: { id, purged: true, revision: saved.revision + 1 } });
  assertEquals(peer.repository.get().entries.some((entry) => entry.id === id), false);
  peer.repository.announce({ [id]: { ...saved } });
  assertEquals(peer.repository.get().entries.some((entry) => entry.id === id), false);

  await reloaded.dispose();
  await peer.repository.dispose();
});

test("sanitizeDraftTitle normalizes tabs and control characters while keeping readable text", () => {
  assertEquals(sanitizeDraftTitle("col1\tcol2\r\n"), "col1 col2");
  assertEquals(sanitizeDraftTitle("\u0000\t\u0007  "), "Draft");
  assertEquals(sanitizeDraftTitle("  hello\t\tworld  "), "hello world");
});


test("pushed purge tombstone and 410 preserve dirty unsynced edits as a conflicted copy", async () => {
  const f = fixture();
  const primary = f.create();
  const peer = f.device();
  const id = await primary.create("Important", null, "document", "v1");
  await settle(() => primary.document(id).get().phase === "saved");
  await peer.repository.refresh();
  await peer.repository.document(id).refresh();

  // Peer goes offline and edits locally while primary trashes & purges the draft.
  peer.offline(true);
  await peer.repository.document(id).change({ type: "write", body: "unsynced local work", attachments: [] });
  await primary.document(id).change({ type: "trash" });
  await settle(() => primary.document(id).get().document?.deleted === true);
  const trashed = f.server.get(id)!;
  await primary.purge([{ id, expected_revision: trashed.revision, expected_trashed_at_ms: trashed.trashed_at_ms! }]);

  // Pushed purge tombstone arrives on dirty peer -> must preserve conflicted copy BEFORE evicting!
  peer.repository.announce({ [id]: { id, purged: true, revision: trashed.revision + 1 } });
  await settle(() => peer.repository.get().entries.some((e) => e.title.includes("(conflicted copy)")));
  const copyMeta = peer.repository.get().entries.find((e) => e.title.includes("(conflicted copy)"))!;
  assertEquals(peer.repository.document(copyMeta.id).get().document?.body, "unsynced local work");
  assertEquals(f.notices.some((n) => n.includes("permanently deleted")), true);

  // Also verify 410 Gone during drain() preserves a dirty unsynced draft!
  const id2 = await primary.create("Second", null, "document", "v1");
  await settle(() => primary.document(id2).get().phase === "saved");
  const peer2 = f.device();
  await peer2.repository.refresh();
  await peer2.repository.document(id2).refresh();
  peer2.offline(true);
  await peer2.repository.document(id2).change({ type: "write", body: "offline edit before 410", attachments: [] });
  await primary.document(id2).change({ type: "trash" });
  await settle(() => primary.document(id2).get().document?.deleted === true);
  const trashed2 = f.server.get(id2)!;
  await primary.purge([{ id: id2, expected_revision: trashed2.revision, expected_trashed_at_ms: trashed2.trashed_at_ms! }]);
  // Peer2 reconnects and drains against 410 Gone -> preserves conflicted copy!
  peer2.offline(false);
  await peer2.repository.refresh();
  await settle(() => peer2.repository.get().entries.some((e) => e.title.includes("Second (conflicted copy)")));
  const copy2 = peer2.repository.get().entries.find((e) => e.title.includes("Second (conflicted copy)"))!;
  assertEquals(peer2.repository.document(copy2.id).get().document?.body, "offline edit before 410");

  await primary.dispose();
  await peer.repository.dispose();
  await peer2.repository.dispose();
});

test("in-flight GET /api/drafts never evicts or tombstones a newly created draft", async () => {
  const f = fixture();
  let releaseList!: () => void;
  const listGate = new Promise<void>((r) => { releaseList = r; });
  f.setHoldList(() => listGate);
  const repo = f.create();

  const pendingRefresh = repo.refresh();
  // Create and sync a brand-new draft WHILE the initial GET /api/drafts is still in flight.
  const newId = await repo.create("Brand new", null, "document", "fresh text");
  await settle(() => repo.document(newId).get().phase === "saved");
  // Now release the stale GET /api/drafts response (which does not contain newId).
  releaseList();
  await pendingRefresh;
  // The newly created draft must stay present and NOT be hidden by a fabricated tombstone!
  assertEquals(repo.get().entries.some((e) => e.id === newId), true);
  assertEquals(f.local.has(newId), true);
  await repo.refresh();
  assertEquals(repo.get().entries.some((e) => e.id === newId), true);
  await repo.dispose();
});


test("R3: stale purge receipt never evicts newer incarnation, unhydrated outbox is preserved, and stale list merges pushed entries", async () => {
  const f = fixture();
  const primary = f.create();
  const id = await primary.create("Live note", null, "document", "v1");
  await settle(() => primary.document(id).get().phase === "saved");
  await primary.document(id).change({ type: "write", body: "v2", attachments: [] });
  await settle(() => primary.document(id).get().document?.revision === 2);

  // R3-16: delayed purge receipt with older revision (1 <= 2) must NOT evict rev 2!
  primary.announce({ [id]: { id, purged: true, revision: 1 } });
  await settle(() => true);
  assertEquals(primary.get().entries.some((e) => e.id === id), true);
  assertEquals(f.local.has(id), true);

  // R3-1: pushed purge arriving BEFORE hydration of a peer tab still recovers unsynced IDB outbox!
  const peerA = f.device();
  await peerA.repository.refresh();
  await peerA.repository.document(id).refresh();
  peerA.offline(true);
  await peerA.repository.document(id).change({ type: "write", body: "unhydrated tab edit", attachments: [] });
  const peerB = createDraftRepository({
    signal: new AbortController().signal,
    persistence: (docId) => ({
      load: () => Promise.resolve(peerA.local.get(docId) ?? null),
      save: (snap) => { peerA.local.set(docId, structuredClone(snap)); return Promise.resolve(); },
    }),
    peekLocal: (docId) => Promise.resolve(peerA.local.has(docId) ? structuredClone(peerA.local.get(docId)!) : null),
    discardLocalIf: (docId, check) => {
      const stored = peerA.local.has(docId) ? structuredClone(peerA.local.get(docId)!) : null;
      if (!check(stored)) return Promise.resolve(false);
      peerA.local.delete(docId);
      return Promise.resolve(true);
    },
    cache: { load: () => Promise.resolve(null), save: () => Promise.resolve(), discard: () => Promise.resolve() },
    localIds: () => Promise.resolve([...peerA.local.keys()]),
    request: (path) =>
      path === "/api/drafts"
        ? Promise.resolve(Response.json({ entries: [] }))
        : Promise.reject(new Error("offline")),
  });
  await peerB.refresh();
  // peerB has NOT hydrated `id`, yet receives a purge push for rev 5: must rescue "unhydrated tab edit"!
  peerB.announce({ [id]: { id, purged: true, revision: 5 } });
  await settle(() => peerB.get().entries.some((e) => e.title.includes("(conflicted copy)")));
  const rescued = peerB.get().entries.find((e) => e.title.includes("(conflicted copy)"))!;
  assertEquals(peerB.document(rescued.id).get().document?.body, "unhydrated tab edit");
  await settle(() => !peerA.local.has(id));
  assertEquals(peerA.local.has(rescued.id), true);

  // R3-23: pushed unopened draft arriving while GET /api/drafts is in flight survives stale list response!
  let releaseList!: () => void;
  const gate = new Promise<void>((r) => { releaseList = r; });
  f.setHoldList(() => gate);
  const inflight = primary.refresh();
  const pushedDoc = { ...f.server.get(id)!, id: "doc-pushed-midflight", title: "Pushed while listing", revision: 1 };
  primary.announce({ [pushedDoc.id]: pushedDoc });
  releaseList();
  await inflight;
  assertEquals(primary.get().entries.some((e) => e.id === "doc-pushed-midflight"), true);

  await primary.dispose();
  await peerA.repository.dispose();
  await peerB.dispose();
});

test("legacy UUID and sd drafts remain editable, movable and trashable", async () => {
  const f = fixture();
  const ids = ["12345678-1234-4234-8234-123456789abc", "sd-legacy"];
  for (const id of ids) {
    f.server.set(id, projectDraft(null, {
      document_id: id,
      expected_revision: 0,
      authored_at_ms: 1,
      change: { type: "create", kind: "document", title: "Legacy", parent_id: null, body: "old", attachments: [] },
    })!);
  }
  const repo = f.create();
  await repo.start();
  const parent = await repo.create("Folder", null, "folder");
  for (const id of ids) {
    const owner = repo.document(id);
    await owner.refresh();
    assertEquals(owner.get().document?.body, "old");
    await owner.change({ type: "write", body: "updated", attachments: [] });
    await owner.change({ type: "move", parent_id: parent });
    await owner.change({ type: "trash" });
    await settle(() => owner.get().phase === "saved");
    assertEquals(f.server.get(id)?.body, "updated");
    assertEquals(f.server.get(id)?.parent_id, parent);
    assertEquals(f.server.get(id)?.deleted, true);
  }
  await repo.dispose();
});

test("read-only document preview uses an existing owner without allocating or fetching another", async () => {
  const fixtureData = fixture();
  const repository = fixtureData.create();
  assertEquals(repository.peekDocument("not-open"), undefined);
  assertEquals(fixtureData.requests, []);
  const id = await repository.create("Preview", null, "document", "Local document body");
  const before = fixtureData.requests.length;
  assertEquals(repository.peekDocument(id)?.body, "Local document body");
  assertEquals(repository.peekDocument("not-open"), undefined);
  assertEquals(fixtureData.requests.length, before);
  await repository.dispose();
  assertEquals(repository.peekDocument(id), undefined);
});
