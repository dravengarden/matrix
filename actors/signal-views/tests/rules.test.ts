import {test} from "bun:test";
import {assert,assertEquals} from "../../../tools/test-assert.ts";
import {decodeCommand,Refusal} from "../contract.generated";
import {view} from "../rules";

test("empty facts are no digest",()=>{
  const input=decodeCommand({nowMs:1,facts:[]});
  assert(!(input instanceof Refusal));
  assertEquals(view(input),{tag:"digest",value:{schema:"matrix.signal-digest/v1",status:"no_digest",coverage_complete:false,findings:[]}});
});
