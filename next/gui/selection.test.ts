import { matcher, readObject, objectValue } from "./fixture/inspect.ts";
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

const paged = (pages: readonly (readonly [number,string,number])[]) => {
  const left = [...pages];
  return new Service(async (path,init) => {
    expect(path).toBe("/v1/reviews/read");
    const [offset,text,next] = left.shift() ?? [-1,"",0];
    expect(readObject(init.body)).toEqual({session:"n-fork",result:{call:"c-one",offset}});
    return Response.json({text,next});
  });
};

test("a long answer is read to its end before it is judged", async () => {
  const text = JSON.stringify(complete);
  const all = paged([[0,text.slice(0,50),50],[50,text.slice(50),0]]);
  expect(await selectionResult(all,"n-fork","c-one",file)).toMatchObject({text,structured:complete});
});

test("an answer without an end keeps its text and never produces findings", async () => {
  const text = JSON.stringify(complete);
  const stuck = paged([[0,text,200],[200,"",200]]);
  expect(await selectionResult(stuck,"n-fork","c-one",file)).toEqual({text,truncated:true});
  const long = paged(Array.from({length:8},(_,n)=>[n*10,"0123456789",n*10+10] as const));
  expect(await selectionResult(long,"n-fork","c-one",file)).toEqual({text:"0123456789".repeat(8),truncated:true});
});

test("the old call list and detail use the original task, file and exact attempt", async () => {
  const parent = { session:"n-fork", provider:"codex", title:"Reader", start:{tag:"ready"}, project:"demo",
    activity:"idle", created_ms:1, changed_ms:2, last:1, approvals:0, questions:0, queued:0, calls:true,
    repository:true,worktree:"/trees/n-fork" };
  const captured = {path:file,blob:"a".repeat(40),base:"b".repeat(40),commit:"c".repeat(40)};
  const selection = {task:"desktop-review-one",captured};
  const call = {id:"c-review",purpose:"review",state:"finished",notice:"queued",selection};
  const sessions = [parent,{...parent,parent:parent.session,session:"n-reviewer",call}];
  let answer = JSON.stringify(complete), earlier = 0, next = false;
  const line = new Matrix(new Service(async (path, init) => {
    if (path === "/v1/commands") {
      expect(new Headers(init.headers).get("matrix-reads")?.split(",")).toContain("selection");
      return Response.json({tag:"listing",sessions});
    }
    expect(path).toBe("/v1/reviews/read");
    const offset = Number(objectValue(readObject(init.body)["result"])["offset"]);
    expect(readObject(init.body)).toEqual({session:parent.session,result:{call:call.id,offset}});
    if (!next) expect(offset).toBe(0);
    return Response.json({text:answer,next:next ? offset + answer.length : 0,state:"finished",earlier});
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
  // What cannot be read as findings stays readable for the person.
  answer = "Example: " + JSON.stringify(complete) + "\nThis example is incorrect.";
  const quoted = await line.calls({session:parent.session,call:call.id});
  expect(await quoted.json()).toMatchObject({call:{error:{code:"review_incomplete"},result:{text:answer}}});
  answer = "I could not read the file.";
  earlier = 2;
  const prose = await line.calls({session:parent.session,call:call.id});
  expect(await prose.json()).toMatchObject({call:{error:{code:"review_incomplete",detail:matcher(expect.stringContaining("2 earlier messages are not shown"))},result:{text:answer}}});
  [answer, earlier] = ["", 0];
  const none = await line.calls({session:parent.session,call:call.id});
  expect(await none.json()).toMatchObject({call:{error:{detail:"It ended without an answer."}}});
  // A cut text says where it ends and where the rest is.
  [answer, next] = ["x".repeat(8192), true];
  const cut = await line.calls({session:parent.session,call:call.id});
  expect(await cut.json()).toMatchObject({call:{error:{detail:matcher(expect.stringContaining("Only its first 65536 characters are shown"))}}});
  [answer, next] = [JSON.stringify(complete), false];
  expect((await line.calls({session:parent.session,call:"foreign"})).status).toBe(404);
});

test("Inspector accepts one review in prose without picking among candidates", async () => {
  const approve = {review_complete:true, verdict:"approve", summary:"Done.", findings:[]};
  const yes = JSON.stringify(approve);
  const note = "I read the file.\n\n" + yes + "\n  ";
  expect(await selectionResult(paged([[0,note.slice(0,23),23],[23,note.slice(23),0]]),"n-fork","c-one",file))
    .toEqual({text:note,structured:approve,truncated:false});
  const data = {...complete,summary:'braces } { [ ] and a quote " in text'};
  const fenced = "Review:\n```json\n"+JSON.stringify(data)+"\n```";
  expect(reviewResult(fenced,file)).toEqual({text:fenced,structured:data,truncated:false});
  for (const text of [
    note+yes, note+JSON.stringify(complete), "{\"verdict\":null} "+note, note+" {", "} "+note,
    '['+yes+']', '{"wrapped":'+yes+'}', '{"broken": '+yes, note+']',
    "result "+yes.replace('{"review_complete":','{"review_complete":false,"review_complete":'),
    "result "+JSON.stringify({...complete,findings:[{...issue,file:"elsewhere"}]}),
    "result "+JSON.stringify({...approve,review_complete:false}), "é".repeat(33000)+note,
  ]) expect(reviewResult(text,file)).toEqual({text});
});
