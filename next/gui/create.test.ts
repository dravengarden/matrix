import { record } from "../crates/service/contract.generated.ts";
import { test, expect } from "bun:test";
import { Creation } from "./create.ts";
import type { Side } from "./both.ts";

const post = (body: string, read = false) =>
  new Request("https://fixture.invalid/api/sessions", {
    method: "POST",
    headers: { "idempotency-key": "operation", ...(read ? { "matrix-receipt-only": "1" } : {}) },
    body,
  });
const payload = JSON.stringify({
  provider: "codex",
  project: "demo",
  provider_account_id: "a",
  machine_id: "m",
  initial_prompt: "first",
});
test("a lost creation answer is only looked up even after the policy changes", async () => {
  const store = new Map<string, string>();
  let policy: Side = "new";
  const sent: string[] = [];
  const make = (ledger?:string) =>
    new Creation({
      ...(ledger ? {ledger} : {}),
      read: (k) => store.get(k) ?? null,
      write: (k, v) => {
        store.set(k, v);
      },
      side: () => policy,
      old: async () => {
        throw new Error("wrong server");
      },
      call: async (path, init) => {
        if (path === "/v1/projects")
          return Response.json({
            projects: [{ name: "demo", machine: "m" }],
            accounts: [{ scope: "a", provider: "codex", machine: "m" }],
          });
        expect(store.size).toBe(1);
        const q: unknown = JSON.parse(typeof init.body === "string" ? init.body : "");
        if (!record(q) || typeof q["tag"] !== "string") throw new Error("bad call");
        sent.push(q["tag"]);
        if (q["tag"] === "create") {
          expect(path).toBe("/accounts/a/v1/commands");
          expect(q["project"]).toBe("demo");
          throw new Error("lost answer");
        }
        return Response.json({
          tag: "lookup_result",
          operation: "operation",
          record: {
            tag: "record",
            summary: {
              title: "First",
              created_ms: 1,
              changed_ms: 2,
              last: 0,
              activity: "idle",
              approvals: 0,
              questions: 0,
              queued: 0,
              session: q["session"],
              provider: "codex",
              project: "demo",
              start: { tag: "ready" },
            },
            items: [],
          },
        });
      },
    });
  expect((await make().handle(post(payload))).ok).toBe(false);
  const inFlight = store.get("create:operation");
  policy = "old";
  const found = await make().handle(post("", true));
  expect(found.status).toBe(200);
  expect(await found.text()).toContain("n-");
  expect((await make().handle(post(payload))).status).toBe(200);
  expect((await make().handle(post(payload.replace("first", "changed")))).ok).toBe(false);
  expect(sent).toEqual(["create", "lookup"]);
  // Upgrading a tab with a negative lookup cached by an older adapter
  // must still recover the real receipt without posting again.
  const saved: unknown = JSON.parse(inFlight ?? "null");
  if (!record(saved)) throw new Error("missing creation");
  store.set("create:operation", JSON.stringify({
    ...saved,
    refusal: "No creation was found for this request. Check Sessions before creating another.",
  }));
  expect(await (await make().handle(post("", true))).json()).toEqual({ session_id: saved["session"] });
  expect(sent).toEqual(["create", "lookup", "lookup"]);
  const ledger = "a".repeat(24);
  store.set("create:operation", JSON.stringify({...saved,ledger}));
  await make(ledger).handle(post("",true));
  await make("b".repeat(24)).handle(post("",true));
  expect(sent.slice(3)).toEqual(["create","lookup"]);
});

test("a refused placement and unavailable durable storage cannot send Create", async () => {
  for (const deny of [true, false]) {
    let writes = 0;
    const c = new Creation({
      read: () => null,
      write: () => {
        throw new Error("full");
      },
      side: () => "new",
      old: async () => {
        writes++;
        return new Response();
      },
      call: async (path) => {
        if (path !== "/v1/projects") writes++;
        return deny
          ? new Response(null, { status: 401 })
          : Response.json({
              projects: [{ name: "demo", machine: "m" }],
              accounts: [{ scope: "a", provider: "codex", machine: "m" }],
            });
      },
    });
    expect((await c.handle(post(payload))).ok).toBe(false);
    expect(writes).toBe(0);
  }
});

test("an old creation stays old after the switch and checks only the receipt", async () => {
  const store = new Map<string, string>();
  let policy: Side = "old";
  const writes: string[] = [];
  const ports = {
    read: (k: string) => store.get(k) ?? null,
    write: (k: string, v: string) => {
      store.set(k, v);
    },
    side: () => policy,
    old: async (req: Request) => {
      expect(store.size).toBe(1);
      writes.push(req.headers.get("matrix-receipt-only") ?? (await req.text()));
      return new Response();
    },
    call: async () => {
      throw new Error("wrong side");
    },
  };
  await new Creation(ports).handle(post(payload));
  policy = "new";
  await new Creation(ports).handle(post(payload));
  expect(writes).toEqual([payload, "1"]);
});

test("pinned agent selection, refusal and uncertain first text stay on the chosen side", async () => {
  for (const backend of ["codex", "codex.deepseek"]) {
    const store = new Map<string, string>();
    const hits: string[] = [];
    const make = () =>
      new Creation({
        read: (k) => store.get(k) ?? null,
        write: (k, v) => {
          store.set(k, v);
        },
        side: (p) => (p === "codex" ? "new" : "old"),
        old: async () => {
          hits.push("old");
          return new Response();
        },
        call: async (path) => {
          if (path === "/api/agents")
            return Response.json({
              agents: [{ id: "choice", runtime: "codex", revision: 1, backend }],
            });
          if (path === "/v1/projects")
            return Response.json({
              projects: [{ name: "demo", machine: "m" }],
              accounts: [{ scope: "a", provider: "codex", machine: "m" }],
            });
          hits.push(path);
          return new Response(null, { status: 401 });
        },
      });
    const body = (rev: number) =>
      JSON.stringify({
        agent_id: "choice",
        agent_revision: rev,
        project: "demo",
        provider_account_id: "a",
        machine_id: "m",
        initial_prompt: "typed",
      });
    expect((await make().handle(post(body(2)))).ok).toBe(false);
    expect(hits).toEqual([]);
    const reply = await make().handle(post(body(1)));
    if (backend === "codex") {
      expect(reply.status).toBe(409);
      expect(store.get("create:operation")).toContain("typed");
      expect((await make().handle(post("", true))).ok).toBe(false);
      expect(hits).toEqual(["/accounts/a/v1/commands"]);
    } else expect(hits).toEqual(["old"]);
  }
});

test("expiry before the chooser keeps the first prompt and pinned destination, no send on a receipt check", async () => {
  const store = new Map<string, string>();
  let attempts = 0;
  const run = (policy: Side) =>
    new Creation({
      read: (key) => store.get(key) ?? null,
      write: (k, v) => {
        store.set(k, v);
      },
      side: () => policy,
      old: async () => {
        attempts++;
        return new Response();
      },
      call: async (path) => {
        if (path !== "/v1/projects") attempts++;
        return new Response(null, { status: 401 });
      },
    });
  expect((await run("new").handle(post(payload))).status).toBe(409);
  expect(store.get("create:operation")).toContain("first");
  expect((await run("old").handle(post("", true))).status).toBe(409);
  expect((await run("old").handle(post(payload))).status).toBe(409);
  expect(attempts).toBe(0);
});
test("a missing create stays pending until explicit release, never resending", async () => {
  const store = new Map<string, string>();
  const sent: unknown[] = [];
  let choices = 0;
  const c = new Creation({
    stopChecking: async () => [2, 4].includes(++choices),
    read: (k) => store.get(k) ?? null,
    write: (k, v) => {
      store.set(k, v);
    },
    side: () => "new",
    old: async () => {
      throw new Error("old");
    },
    call: async (path, init) => {
      if (path === "/v1/projects")
        return Response.json({
          projects: [{ name: "demo", machine: "m" }],
          accounts: [{ scope: "a", provider: "codex", machine: "m" }],
        });
      const q: unknown = JSON.parse(typeof init.body === "string" ? init.body : "");
      if (!record(q)) throw new Error("bad request");
      sent.push(q["tag"]);
      if (sent.length === 1) throw new Error("cut");
      return Response.json(
        {
          tag: "error",
          field: "operation",
          rule:
            sent.length === 2
              ? "still in progress"
              : sent.length < 5
                ? "unavailable, inspect history before acting"
                : "never accepted",
          value: "",
        },
        { status: 409 },
      );
    },
  });
  expect((await c.handle(post(payload))).status).toBe(503);
  expect((await c.handle(post("", true))).status).toBe(503);
  expect(choices).toBe(0);
  expect((await c.handle(post("", true))).status).toBe(503);
  expect((await c.handle(post("", true))).headers.get("matrix-creation-final")).toBe("1");
  expect(choices).toBe(2);
  expect(store.get("create:operation")).not.toContain("refusal");
  expect((await c.handle(post("", true))).status).toBe(503);
  expect(choices).toBe(3);
  expect(sent).toEqual(["create", ...Array(4).fill("lookup")]);
  expect((await c.handle(post("", true))).headers.get("matrix-creation-final")).toBe("1");
  expect((await c.handle(post(payload))).status).toBe(503);
  expect(choices).toBe(5);
  expect(sent).toEqual(["create", ...Array(6).fill("lookup")]);
  expect(store.get("create:operation")).not.toContain("refusal");
  expect(JSON.stringify([...store.values()])).toContain("first");
});
test("only an explicit service offer admits first model and effort preferences", async () => {
  for (const enabled of [false, true]) {
    const sent: unknown[] = [];
    const creation = new Creation({
      read: () => null,
      write: () => {},
      side: () => "new",
      old: async () => {
        throw new Error("wrong side");
      },
      call: async (path, init) => {
        if (path === "/v1/projects")
          return Response.json({
            session_options: enabled,
            projects: [{ name: "demo", machine: "m" }],
            accounts: [{ scope: "a", provider: "codex", machine: "m" }],
          });
        sent.push(JSON.parse(typeof init.body === "string" ? init.body : ""));
        throw new Error("lost");
      },
    });
    await creation.handle(
      post(
        JSON.stringify({
          provider: "codex",
          project: "demo",
          provider_account_id: "a",
          machine_id: "m",
          model: "small",
          effort: "low",
        }),
      ),
    );
    if (enabled) expect(sent).toMatchObject([{ model: "small", effort: "low" }]);
    else expect(sent).toHaveLength(0);
  }
});
test("an access mode goes only to an account that offers it", async () => {
  for (const [offered, mode, reaches] of [
    [false, "read-only", false],
    [true, "read-only", true],
    [true, "everything", false],
  ] as const) {
    const sent: unknown[] = [];
    const creation = new Creation({
      read: () => null,
      write: () => {},
      side: () => "new",
      old: async () => {
        throw new Error("wrong side");
      },
      call: async (path, init) => {
        if (path === "/v1/projects")
          return Response.json({
            projects: [{ name: "demo", machine: "m" }],
            accounts: [
              {
                scope: "a",
                provider: "codex",
                machine: "m",
                ...(offered
                  ? {
                      access_modes: [
                        { value: "read-only", name: "Read-only" },
                        { value: "agent-full-access", name: "Full access", default: true },
                      ],
                    }
                  : {}),
              },
            ],
          });
        sent.push(JSON.parse(typeof init.body === "string" ? init.body : ""));
        throw new Error("lost");
      },
    });
    await creation.handle(
      post(
        JSON.stringify({
          provider: "codex",
          project: "demo",
          provider_account_id: "a",
          machine_id: "m",
          mode,
        }),
      ),
    );
    if (reaches) expect(sent).toMatchObject([{ tag: "create", mode }]);
    else expect(sent).toHaveLength(0);
  }
});

test("a new session goes into its folder once, even when the page closed in between", async () => {
  const store = new Map<string, string>();
  const asked: unknown[] = [];
  const told: string[] = [];
  let offered = true;
  let away = true;
  const make = () =>
    new Creation({
      read: (k) => store.get(k) ?? null,
      write: (k, v) => {
        store.set(k, v);
      },
      alone: true,
      unfiled: () => told.push("unfiled"),
      side: () => "new",
      old: async () => {
        throw new Error("wrong server");
      },
      call: async (path, init) => {
        if (path === "/v1/projects")
          return Response.json({
            folders: offered,
            projects: [{ name: "demo", machine: "m" }],
            accounts: [{ scope: "a", provider: "codex", machine: "m" }],
          });
        const q: unknown = JSON.parse(typeof init.body === "string" ? init.body : "");
        if (!record(q)) throw new Error("bad call");
        asked.push(path === "/v1/folders" ? q : q["tag"]);
        if (path === "/v1/folders") {
          if (away) throw new Error("lost");
          return Response.json({ revision: 1, folders: [], places: [], sessions: [], rows: [] });
        }
        expect(JSON.stringify(q)).not.toContain("folder");
        return Response.json({ tag: "accepted", session: q["session"], operation: q["operation"] });
      },
    });
  const body = JSON.stringify({ ...JSON.parse(payload), folder_id: "f1" });
  expect((await make().handle(post(body))).status).toBe(200);
  // Asked twice under one ID, then said, and the creation itself is not repeated.
  expect(asked[0]).toBe("create");
  expect(asked[1]).toMatchObject({ operation: "f-operation", change: { tag: "file", folder: "f1" } });
  expect(asked[2]).toEqual(asked[1]);
  expect(told).toEqual(["unfiled"]);
  expect((await make().handle(post(body))).status).toBe(200);
  expect(asked).toHaveLength(3);
  store.clear();
  offered = false;
  away = false;
  const refused = await make().handle(post(body));
  expect(await refused.text()).toContain("Folders are unavailable");
  expect(asked).toHaveLength(3);
});

test("Pi crash brake is a final refusal and a receipt check cannot send Create again", async () => {
  const store = new Map<string, string>();
  const provider = "matrix-pi-openai";
  const rule = "not accepted: command not sent because the crash brake is temporarily active";
  const writes: string[] = [];
  const creation = new Creation({
    read: (key) => store.get(key) ?? null,
    write: (key, value) => { store.set(key, value); },
    side: () => "new",
    old: async () => { throw new Error("wrong server"); },
    call: async (path) => {
      if (path === "/v1/projects")
        return Response.json({
          projects: [{ name: "demo", machine: "m" }],
          accounts: [{ scope: "a", provider, machine: "m", ready: true }],
        });
      writes.push(path);
      return Response.json({ tag: "error", field: "operation", rule, value: "" }, { status: 409 });
    },
  });
  for (const request of [post(payload.replace("codex", provider)), post("", true)]) {
    const reply = await creation.handle(request);
    expect(reply.status).toBe(409);
    expect(reply.headers.get("matrix-creation-final")).toBe("1");
    expect(await reply.text()).toBe(rule);
  }
  expect(writes).toEqual(["/accounts/a/v1/commands"]);
});

test("the same form submitted together or after reload can only create once", async () => {
  const store = new Map<string, string>();
  const sent: string[] = [];
  const writer = new Creation({
    alone: true,
    title: "Typed",
    read: (key) => store.get(key) ?? null,
    write: (key, value) => { store.set(key, value); },
    side: () => "new",
    old: async () => { throw new Error("wrong server"); },
    call: async (path, init) => {
      if (path === "/v1/projects")
        return Response.json({
          rename: true,
          projects: [{ name: "demo", machine: "m" }],
          accounts: [{ scope: "a", provider: "codex", machine: "m" }],
        });
      sent.push(String(init.body));
      throw new Error("lost reply");
    },
  });
  await Promise.all([writer.handle(post(payload)), writer.handle(post(payload))]);
  await writer.handle(post(payload.replace("first", "changed")));
  await writer.handle(post("", true));
  expect(sent.map((s) => JSON.parse(s))).toMatchObject([
    { tag: "create", session: "n-operation", operation: "operation", first: "first", title: "Typed" },
    ...Array(1).fill({ tag: "lookup", session: "n-operation", operation: "operation" }),
  ]);
});

test("a long title names the limit before any Create", async () => {
  const sent: string[] = [];
  const writer = new Creation({
    alone: true, title: "x".repeat(161),
    read: () => null, write: () => {},
    side: () => "new", old: async () => { throw new Error("wrong server"); },
    call: async path => {
      if (path !== "/v1/projects") sent.push(path);
      return Response.json({ rename: true, projects: [{ name: "demo", machine: "m" }],
        accounts: [{ scope: "a", provider: "codex", machine: "m" }] });
    },
  });
  const reply = await writer.handle(post(payload));
  expect(await reply.text()).toMatch(/title.*160/i);
  expect(sent).toEqual([]);
});

test("receipt recovery cannot recreate Claude or use an unverified account",async()=>{
  const ledger="a".repeat(24);
  for(const [provider,actual] of [["claude-code","claude-code"],["codex","claude-code"],["codex",undefined],["antigravity","antigravity"]] as const){
    const sent:string[]=[];
    const session="n-one",operation="operation";
    const request={tag:"create",session,operation,provider};
    const saved={operation,session,account:"a",request,ledger,side:"new"};
    const creation=new Creation({
      ledger,read:()=>JSON.stringify(saved),write:()=>{},side:()=>"new",
      old:async()=>{throw Error("old");},
      projects:{projects:[],accounts:[{scope:"a",provider:actual,machine:"m"}]},
      call:async(_,init)=>{sent.push(JSON.parse(String(init.body)).tag);throw Error("cut");}
    });
    await creation.handle(post("",true));
    expect(sent).toEqual([provider==="antigravity"?"create":"lookup"]);
  }
});
