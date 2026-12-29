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
