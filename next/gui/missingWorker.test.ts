import {expect,test} from "bun:test";
import {missingEnd} from "./missingWorker.ts";

test("only a bound missing End on a supported provider offers the decision",()=>{
  const row = {provider:"grok",session:"n-a",
    issue:{state:"held" as const,input_id:"worker:missing:confirm:end:n-a:3",reason:"Exit unconfirmed"}};
  for (const provider of ["grok","codex-deepseek","deepseek-harness", "claude-deepseek","matrix-pi-openai","matrix-pi-deepseek"])
    expect(missingEnd({...row,provider})).toBe("end:n-a:3");
  expect(missingEnd({...row,provider:"unknown"})).toBeUndefined();
  expect(missingEnd({...row,issue:{...row.issue,input_id:"worker:missing:attempt"}})).toBeUndefined();
  expect(missingEnd({...row,issue:{...row.issue,state:"waiting"}})).toBeUndefined();
  expect(missingEnd()).toBeUndefined();
});
