import { record, type T_AutoPolicy, type T_UpdatePlan } from "../crates/service/contract.generated.ts";
import type { Service } from "./service.ts";

export function updateMeta(plan: T_UpdatePlan | undefined, automatic=false): Readonly<Record<string, unknown>> {
  if (plan == null) return {};
  return {
    provider_version: plan.current,
    provider_generation_digest: plan.source,
    provider_update_available: {
      version: plan.version,
      digest: plan.target,
      when_idle: plan.scheduled,
      ...(automatic && !plan.scheduled ? {automatic_at_ms:0} : {}),
    },
  };
}

export async function updateProvider(service: Service, session: string, req: Request, plan: T_UpdatePlan | undefined, policy?:T_AutoPolicy): Promise<Response> {
  const conflict = () => new Response("Check the current Provider release before updating.", {status:409});
  const url = new URL(req.url);
  let wait: boolean | undefined;
  let enabled:boolean|undefined;
  if (req.method === "PUT" && url.search === "") {
    const body: unknown = await req.json().catch(() => undefined);
    if (!record(body) || Object.keys(body).length !== 1) return conflict();
    if(typeof body["when_idle"]==="boolean") wait=body["when_idle"];
    else if(typeof body["enabled"]==="boolean" && policy != null) enabled=body["enabled"];
    else return conflict();
  } else if (plan == null || req.method !== "POST" || url.searchParams.size !== 2 ||
    url.searchParams.get("upgrade_provider") !== "true" || url.searchParams.get("expected_generation_digest") !== plan.target) {
    return conflict();
  }
  const operation = "u-" + crypto.randomUUID();
  const control=enabled!==undefined && policy != null ? {automatic:{enabled,revision:policy.revision}} : plan != null ?
    {reload:true,update:{source:plan.source,target:plan.target,epoch:plan.epoch,...(wait===undefined?{}:{when_idle:wait})}} : undefined;
  if(control == null) return conflict();
  const result=await service.command({tag:"hibernate",session,operation,...control});
  if (result.tag === "refused") return conflict();
  if (result.tag === "ok" && result.response.tag === "stored" &&
    result.response.session === session && result.response.operation === operation)
    return new Response(null,{status:202});
  return new Response("Update unconfirmed. Check the session before trying again.",{status:503});
}
