import { expect, test } from "bun:test";
import { decodeEntry, Refusal } from "../crates/service/contract.generated.ts";
import { decide } from "./paid.ts";

function entry(reason = "Paid prompt not sent.") {
  const result = decodeEntry({ prompt:"two", text:"queued", state: { tag:"kept", reason } });
  if (result instanceof Refusal) throw new Error("fixture");
  return result;
}
const item = entry();
test("one decision number across tabs, even on a lost response", async () => {
  const requests: unknown[] = [];
  const service = {command: async (raw: unknown) => {
    if (raw != null && typeof raw === "object" && "tag" in raw && raw.tag === "lookup")
      return {tag:"refused" as const, reason:"never accepted"};
    requests.push(raw);
    return {tag: "unknown" as const};
  }};
  for (const send of [true,false]) {
    expect(await decide(service,"n-a",structuredClone(item),send,()=>true)).toContain("unclear");
    await decide(service,"n-a",item,send,()=>false);
    await decide(service,"n-a",{...item,moved:true},send,()=>true);
    await decide(service,"n-a",entry("unknown"),send,()=>true);
  }
  expect(requests).toEqual(["prompt","save_draft"].map(tag=>({tag,session:"n-a",text:"queued",
    operation:"paid-1fd00d2dbe8125da986655a8907b17b0abfdf61f9b413f213c3c3dcb30da9281"})));
});
