import { textBody } from "./fixture/inspect.ts";
import { decodeSummary, Refusal } from "../crates/service/contract.generated.ts";
import { expect, test } from "bun:test";
import { diagnostics } from "./diagnostics.ts";
import type { Located } from "./maintenance.ts";

const rows: Located[] = ["n-a", "n-b"].map(session => {
  const summary = decodeSummary({
    session, title: "private title", created_ms: 100, changed_ms: 200, last: 0, activity: "idle",
    approvals: 0, questions: 0, queued: 0, provider: "test", start: { tag: "held", reason: "private reason" },
  });
  if (summary instanceof Refusal) throw new Error("Bad fixture");
  return { summary, machine: "test" };
});
test("logs page by stable identity and omit free text even in detail and incidents", async () => {
  const get = (path: string) => diagnostics(new URL("https://example.test/api/" + path), rows, 300);
  expect(await get("logs?limit=1").json()).toMatchObject({ next_cursor: "n-b.200.start_held" });
  expect(await get("logs?cursor=n-b.200.start_held").json()).toMatchObject({ items: [{ session_ref: "n-b" }] });
  expect(await get("logs?severity=warning").json()).toEqual({ items: [] });
  expect(await get("logs?from_ms=250").json()).toEqual({ items: [] });
  for (const path of ["logs", "logs/n-a.200.start_held", "observability/overview?window=1h"]) {
    const reply = get(path);
    expect(reply.ok).toBe(true);
    expect(await reply.text()).not.toContain("private");
  }
});

import { evaluateSessions } from "./evals.ts";
test("Evals uses real cohorts and withholds unsupported or empty estimates", async () => {
  const get = (path: string) => evaluateSessions(new URL("https://example.test/api/evals/" + path), rows, 300);
  expect(await get("metric?window=1d").json()).toMatchObject({ summary: { estimate: 1, n_units: 2 } });
  expect(await get("metric?provider=other").json()).toMatchObject({ summary: { estimate: null, n_units: 0 } });
  expect(await get("compare?a_window=1d&b_window=7d").json()).toMatchObject({ shared_units: 2 });
  expect(get("metric?metric=missing").ok).toBe(false);
  for (const name of ["registry","overview","health","drilldown","exemplars"]) {
    const response = get(name);
    expect(response.ok).toBe(true);
    expect(await response.text()).not.toContain("private");
  }
});

import { UiLogs } from "./uiLogs.ts";
test("the old telemetry spool reports an anomaly once, excluding context and other datasets", async () => {
  const logs = new UiLogs();
  const now = Date.now();
  const event = { ts_ms: now, code: "transcript.scroll.viewport_restore", level: "info",
    fields: { timed_out: true }, msg: "private" };
  const body = JSON.stringify({ principal: "me", batch_id: "a", build:"test", surface:"mobile",
    events: [event, {...event,context_only:true}] });
  const submit = (who:string, dataset:string) => logs.submit(new Request("https://example.test/api/telemetry/ui-logs",
    { method: "POST", headers: {"content-type":"application/json","x-cowboy-dataset":"d"}, body }), who, dataset);
  expect((await submit("other","d")).status).toBe(403);
  expect((await submit("me","new")).status).toBe(409);
  for (let n=0;n<2;n++) expect((await submit("me","d")).status).toBe(204);
  const read = (path:string) => diagnostics(new URL("https://example.test/api/observability/"+path), [], now, logs);
  expect(await read("overview?window=1h").json()).toMatchObject({anomaly_rollups:[{count:1,level:"warning"}]});
  expect(await read("ui-anomalies?window=24h&domain=draft").json()).toMatchObject({items:[]});
  const text = await read("ui-anomalies?window=24h&domain=transcript").text();
  expect(text).toContain("transcript.viewport_restore.timeout");
  expect(text).not.toContain("private");
});

import { operationalRead } from "./operations.ts";
import { descriptions } from "./uiCodes.ts";
import { decodeUiBatch, decodeUiCode, Refusal as BadHistory } from "../crates/service/account/contract.generated.ts";
import type { Call } from "./service.ts";

test("reopening Diagnostics reads earlier UI failures using the service, with no log text", async () => {
  for (const code of Object.keys(descriptions))
    expect(decodeUiCode(code.replaceAll(".", "_dot_"))).not.toBeInstanceOf(BadHistory);
  const body = JSON.stringify({ principal:"owner", surface:"desktop", build:"v1", batch_id:"same",
    events:[{ts_ms:Date.now(), code:"network.anomaly.bootstrap_failed", level:"error", msg:"private",
      fields:{title:"secret"}}, {ts_ms:Date.now(),code:"network.anomaly.bootstrap_failed",context_only:true}]});
  const request = () => new Request("https://example.test/api/telemetry/ui-logs",
    {method:"POST",headers:{"content-type":"application/json","x-cowboy-dataset":"d"},body});
  const stored = new Map<string,unknown>();
  const service:Call = async (path,init) => {
    if (path === "/v1/settings/observability") return Response.json({about:"test"});
    expect(path).toBe("/v1/settings/ui-history");
    if (init.method==="POST") {
      const text = textBody(init.body);
      for (const word of ["secret","owner","private","msg","fields"]) expect(text).not.toContain(word);
      const batch = decodeUiBatch(JSON.parse(text));
      if (batch instanceof BadHistory) throw new Error("invalid packet");
      const {items,...common}=batch;
      expect(items).toHaveLength(1);
      for (const item of items) stored.set(common.digest+item.index, {...common,item});
      return new Response(null,{status:204});
    }
    return Response.json({items:[...stored.values()],truncated:true});
  };
  for (let i=0;i<2;i++) expect((await new UiLogs().submit(request(),"owner","d",service)).status).toBe(204);
  const query = (history:boolean) => operationalRead(
    new Request("https://example.test/api/observability/ui-anomalies?window=7d&level=error"),
    service,async()=>[],{ui_history:history},new UiLogs());
  expect(await (await query(true))?.json()).toMatchObject({truncated:true,items:[{code:"network.anomaly.bootstrap_failed",surface:"desktop"}]});
  expect(await (await query(false))?.json()).toMatchObject({items:[]});
  expect((await new UiLogs().submit(request(),"owner","d",async()=>new Response(null,{status:503}))).status).toBe(503);
});

test("the overview says whether timings are off, arrive, or stay away", async () => {
  const overview = async (choice: unknown, told: () => Response): Promise<unknown> => (await operationalRead(
    new Request("https://example.test/api/observability/overview?window=1h"),
    async (path) => path === "/v1/timings" ? told() : Response.json({ about: "test" }), async () => [], choice, new UiLogs()))?.json();
  const never = () => { throw new Error("not asked without the offer"); };
  expect(await overview({}, never)).toMatchObject({ pilot: { enabled: false }, storage: { frontend_performance: { available: false } },
    issues: ["Timings are off. The service has no collector.", expect.any(String), expect.any(String)] });
  const on = { timings: true };
  const told = (last_ms: number | null) => () => Response.json({ arrived: 7, batches: 2, lost: 1, last_ms });
  expect(await overview(on, told(Date.now()))).toMatchObject({ pilot: { enabled: true },
    storage: { controller_logs: { available: false, health: { accepted: 2, accepted_events: 7, dropped: 1 } } } });
  for (const last of [null, Date.now() - 600_000])
    expect(await overview(on, told(last))).toMatchObject({ pilot: { enabled: false }, storage: { controller_logs: { available: false } } });
  // A service of before knows the setting, but not the question.
  expect(await overview(on, () => new Response(null, { status: 405 }))).toMatchObject({
    issues: ["The service did not say whether timings arrive.", expect.any(String), expect.any(String)] });
  const health = (choice: unknown) => operationalRead(new Request("https://example.test/api/evals/health"),
    async () => Response.json({ about: "test" }), async () => [], choice);
  expect(await (await health(on))?.json()).toMatchObject({ vela: { configured: true, readable: false } });
  expect(await (await health({}))?.json()).toMatchObject({ vela: { configured: false } });
});
