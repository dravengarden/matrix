import { test, expect } from "bun:test";
import { TrashClock } from "./trashClock.ts";

test("downtime never advances folder and draft clocks or changes a purge identity", () => {
  const clock = new TrashClock();
  const now = 9_000_000_000;
  clock.learn([{folder:"f",at:1,waited:100},{draft:"d",revision:2,at:2,waited:0}],now);
  const file = {id:"inside",parent_id:"f",revision:5};
  const loose = {id:"d",revision:2,deleted:true,trashed_at_ms:2};
  expect(clock.patch({type:"sync_patch",state:"folders",value:{folders:[{id:"f",trashed_at_ms:1}]}}))
    .toMatchObject({value:{folders:[{trashed_at_ms:now-100}]}});
  expect(clock.patch({type:"sync_patch",state:"drafts",value:[file,loose]}))
    .toMatchObject({value:[file,{trashed_at_ms:now}]});
  expect(clock.original({folders:[{id:"f",expected_trashed_at_ms:now-100}],drafts:[
    {id:"inside",expected_trashed_at_ms:now-100},{id:"d",expected_revision:2,expected_trashed_at_ms:now}]}))
    .toMatchObject({folders:[{expected_trashed_at_ms:1}],drafts:[{expected_trashed_at_ms:1},{expected_trashed_at_ms:2}]});
  expect(clock.display({...loose,revision:3})).toMatchObject({trashed_at_ms:2});
  clock.clear();
  expect(clock.display(loose)).toEqual(loose);
});

for (const [scenario, gap, waited] of [
  ["65s without sweep", 65000, 0],
  ["service downtime", 900000, 1000],
  ["edit resets elapsed time", 5000, 0],
] as const) {
  const now = 9000000;
  const initial = scenario.startsWith("edit") ? 180000 : 0;
  const held = now - initial;
  for (const [name, request, expected] of [
    ["folder",{folders:[{id:"f",expected_trashed_at_ms:held}]},{folders:[{expected_trashed_at_ms:1000}]}],
    ["filed draft",{targets:[{id:"inside",expected_revision:5,expected_trashed_at_ms:held}]},{targets:[{expected_trashed_at_ms:1000}]}],
    ["loose draft",{targets:[{id:"d",expected_revision:2,expected_trashed_at_ms:held}]},{targets:[{expected_trashed_at_ms:2000}]}],
    ["Empty Trash",{folders:[{id:"f",expected_trashed_at_ms:held}],drafts:[
      {id:"inside",expected_revision:5,expected_trashed_at_ms:held},{id:"d",expected_revision:2,expected_trashed_at_ms:held}]},
      {folders:[{expected_trashed_at_ms:1000}],drafts:[{expected_trashed_at_ms:1000},{expected_trashed_at_ms:2000}]}],
  ] as const) test(name+" retains the displayed identity after "+scenario,()=>{
    const clock=new TrashClock();
    const learn=(ms:number,t:number)=>clock.learn([{folder:"f",at:1000,waited:ms},{draft:"d",revision:2,at:2000,waited:ms}],t);
    const display=()=>{
      clock.display({id:"inside",parent_id:"f",revision:5});
      return [clock.display({id:"f",trashed_at_ms:1000},true),clock.display({id:"d",revision:2,deleted:true,trashed_at_ms:2000})];
    };
    learn(initial,now);
    expect(display()).toMatchObject([{trashed_at_ms:held},{trashed_at_ms:held}]);
    learn(waited,now+gap);
    expect(clock.original(request)).toMatchObject(expected);
    expect(display()).toMatchObject([{trashed_at_ms:now+gap-waited},{trashed_at_ms:now+gap-waited}]);
    expect(clock.original(request)).toMatchObject(expected);
    expect(clock.original(JSON.parse(JSON.stringify(request).replaceAll(String(held),String(now+gap-waited))))).toMatchObject(expected);
  });
}

test("a later move cannot inherit an earlier confirmation even at the same display time",()=>{
  const clock=new TrashClock();
  const t=9000000;
  clock.learn([{folder:"f",at:1000,waited:0}],t);
  clock.display({id:"f",trashed_at_ms:1000},true);
  clock.learn([],t);
  clock.learn([{folder:"f",at:t,waited:0}],t);
  const stale={folders:[{id:"f",expected_trashed_at_ms:t}]};
  expect(clock.original(stale)).not.toMatchObject({folders:[{expected_trashed_at_ms:t}]});
});

test("a malformed purge request reaches the ordinary refusal without throwing",async()=>{
  const clock=new TrashClock();
  const req=new Request("https://service.invalid/api/drafts/purge",{method:"POST",body:"{"});
  expect(await (await clock.purgeRequest(req)).text()).toBe("{");
});
