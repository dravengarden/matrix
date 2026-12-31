import { readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { decodeUpdatePlan, Refusal } from "../crates/service/contract.generated.ts";
import { Service } from "./service.ts";
import { updateProvider } from "./providerUpdate.ts";

test("an update cannot stop work, follow a changed digest or repeat an uncertain write",async()=>{
  const plan=decodeUpdatePlan({epoch:2,source:"first",target:"second",current:"1",version:"2",scheduled:false});
  if(plan instanceof Refusal) throw Error("fixture");
  let requests=0;
  const service=new Service(async(_,init)=>{
    requests++;
    expect(readObject(init.body)).toMatchObject({tag:"hibernate",session:"n-test",reload:true,
      update:{epoch:2,source:"first",target:"second",when_idle:true}});
    throw Error("lost reply");
  });
  const post=(suffix:string)=>new Request("https://example.invalid/reload?upgrade_provider=true&expected_generation_digest="+suffix,{method:"POST"});
  const ask=(req:Request)=>updateProvider(service,"n-test",req,plan);
  expect((await ask(post("stale"))).status).toBe(409);
  expect((await ask(post("second&confirm_active_turn=true"))).status).toBe(409);
  const schedule=new Request("https://example.invalid/reload",{method:"PUT",body:JSON.stringify({when_idle:true})});
  expect((await updateProvider(service,"n-test",schedule.clone(),undefined)).status).toBe(409);
  expect((await ask(schedule)).status).toBe(503);
  expect(requests).toBe(1);
});
