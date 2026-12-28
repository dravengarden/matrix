import { expect, test } from "bun:test";
import { reviewResult, selectionResult } from "./selection.ts";
import { Service } from "./service.ts";
import { Matrix } from "./line.ts";

const file = "lib/a.ts";
const issue = {file,title:"Missing check",body:"A row could be absent",line_start:1,line_end:2,severity:"medium"};
const complete = {review_complete:true,verdict:"needs-attention",summary:"One issue",findings:[issue]};

test("only a complete structured result for the selected file can mark lines", () => {
  expect(reviewResult(JSON.stringify(complete),file)["structured"]).toEqual(complete);
  for (const value of [
    {...complete,review_complete:false}, {...complete,verdict:"approve"},
    ...[{line_start:0},{line_end:0},{file:"elsewhere"},{severity:"unknown"}].map((fields) =>
      ({...complete,findings:[issue,{...issue,...fields}]})),
  ]) {
    expect(reviewResult(JSON.stringify(value),file)["structured"]).toBeUndefined();
  }
  for (const text of ['{"verdict":"approve","verdict":"incomplete"}', "looks fine", JSON.stringify(complete).slice(0,-1)])
    expect(reviewResult(text,file)).toEqual({text});
});

test("truncated worker replies keep their text and never produce findings", async () => {
  const text = JSON.stringify(complete);
  const client = new Service(async (path,init) => {
    expect(path).toBe("/v1/reviews/read");
    expect(JSON.parse(String(init.body))).toEqual({session:"n-fork",result:{call:"c-one",offset:0}});
    return Response.json({text,next:200});
  });
  expect(await selectionResult(client,"n-fork","c-one",file)).toEqual({text,truncated:true});
});

test("the old call list and detail use the original task, file and exact attempt", async () => {
  const parent = { session:"n-fork", provider:"codex", title:"Reader", start:{tag:"ready"}, project:"demo",
    activity:"idle", created_ms:1, changed_ms:2, last:1, approvals:0, questions:0, queued:0, calls:true,
    repository:true,worktree:"/trees/n-fork" };
  const captured = {path:file,blob:"a".repeat(40),base:"b".repeat(40),commit:"c".repeat(40)};
  const selection = {task:"desktop-review-one",captured};
  const call = {id:"c-review",purpose:"review",state:"finished",notice:"queued",selection};
  const sessions = [parent,{...parent,parent:parent.session,session:"n-reviewer",call}];
  const line = new Matrix(new Service(async (path, init) => {
    if (path === "/v1/commands") {
      expect(new Headers(init.headers).get("matrix-reads")?.split(",")).toContain("selection");
      return Response.json({tag:"listing",sessions});
    }
    expect(path).toBe("/v1/reviews/read");
    expect(JSON.parse(String(init.body))).toEqual({session:parent.session,result:{call:call.id,offset:0}});
    return Response.json({text:JSON.stringify(complete),next:0});
  }));
  const offers = {projects:[{name:"demo",machine:"device"}],accounts:[],fork:true,review_explain:true};
  await line.connect(()=>{},offers);
  expect(line.reviewOffer(parent.session,"selection")).toBe(false);
  await line.connect(()=>{},{...offers,selection_review:["device"]});
  expect(line.reviewOffer(parent.session,"selection")).toBe(true);
  const list = await line.calls({session:parent.session});
  expect(await list.json()).toMatchObject({calls:[{labels:{review_task:selection.task}}]});
  const detail = await line.calls({session:parent.session,call:call.id});
  expect(await detail.json()).toMatchObject({call:{input_files:[{path:file,blob:captured.blob}],result:{structured:complete}}});
  expect((await line.calls({session:parent.session,call:"foreign"})).status).toBe(404);
});
