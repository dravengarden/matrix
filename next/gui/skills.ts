import { record } from "../crates/service/contract.generated.ts";
import { freshSignIn } from "./freshSignIn.ts";
import {
  decodeSkillRead,
  decodeSkillWrite,
  Refusal,
} from "../crates/service/preferences/contract.generated.ts";

export async function skillRequest(
  req: Request,
  path: string,
  choice: unknown,
  call: (path: string, init: RequestInit) => Promise<Response>,
): Promise<Response | undefined> {
  if (!record(choice) || choice["settings_integration"] !== true) return undefined;
  const url = "/v1/settings/skills";
  if (req.method === "GET" && path === "/api/cowboy-integration/skills") {
    const response = await call(url, { signal: req.signal });
    if (!response.ok) return response;
    const data = decodeSkillRead(await response.json());
    if (data instanceof Refusal)
      return Response.json({ error: "Invalid directory" }, { status: 503 });
    // The tiers of the service name models, so every list can show them.
    const families = {
      codex: ["default", "gpt-6.3-astra"],
      antigravity: ["default", "gemini-4-neon", "gemini-helium"],
      "claude-code": ["default", "opus"],
    };
    return Response.json({
      ...data,
      skills: data.skills.map((s) => ({
        ...s,
        uri: "cowboy://skills/" + s.id + "/SKILL.md",
        slash_command: "/matrix:" + s.id,
      })),
      migrated: { review: true, delegation: true },
      routing_source: { review: "skills" },
      choices: {
        providers: Object.keys(families),
        efforts: ["default", "low", "medium", "high", "xhigh"],
        families: { review: families, analysis: families, delegation: families },
        availability_fallback: ["switch_executor_then_planner", "planner", "stop"],
        post_delivery_review: ["off", "routine", "high_risk"],
      },
    });
  }
  if (req.method !== "PUT" || path !== "/api/preferences") return undefined;
  const raw: unknown = await req
    .clone()
    .json()
    .catch(() => undefined);
  if (!record(raw) || raw["scope"] !== "skills") return undefined;
  const { scope: _, ...body } = raw;
  const write = decodeSkillWrite(body);
  if (write instanceof Refusal)
    return Response.json({ error: { code: "invalid_skill_config" } }, { status: 422 });
  const reply = await call(url, {
    method: "PUT",
    signal: req.signal,
    headers: { "content-type": "application/json" },
    body: JSON.stringify(write),
  });
  // The one change that says it in its answer instead of with 428.
  const refusal: unknown = reply.status === 409 ? await reply.clone().json().catch(() => undefined) : undefined;
  if (record(refusal) && record(refusal["error"]) && refusal["error"]["code"] === "step_up_required") {
    freshSignIn({ place: "skills" });
    return Response.json({ error: { code: "Sign in again to confirm this change." } }, { status: 409 });
  }
  return reply;
}
