import { isTruthy } from "./truth.ts";
// A linked copy carries conversation excerpts into a fresh checkout. Never
// silently substitute this for a native thread or a workspace copy.
import { record } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";

export function forkTarget(body: Json, linked: boolean): Record<string, unknown> | false | undefined {
  const {
    agent_id, provider, provider_account_id, overrides, config, inherit_settings,
    copy_workspace, include_uncommitted, project, before_seq, ...rest
  } = body;
  if (Object.keys(rest).length > 0 || (copy_workspace != null && copy_workspace !== false) ||
      (include_uncommitted != null && include_uncommitted !== false)) return false;
  const target: Record<string, unknown> = {};
  if (agent_id != null) {
    if (provider != null || provider_account_id != null || typeof agent_id !== "string") return false;
    const match = /^service:([a-z0-9_-]+):([A-Za-z0-9_-]{1,48})$/.exec(agent_id);
    if (match == null) return false;
    target["provider"] = match[1];
    target["account"] = match[2];
  } else if (provider != null || provider_account_id != null) {
    if (typeof provider !== "string" || typeof provider_account_id !== "string") return false;
    target["provider"] = provider;
    target["account"] = provider_account_id;
  }
  if (before_seq != null) {
    if (!linked || typeof before_seq !== "number" || !Number.isSafeInteger(before_seq) || before_seq < 2) return false;
    target["before"] = before_seq;
  }
  if (linked) {
    if (!isTruthy(target["account"])) return false;
    target["linked"] = true;
  }
  if (project != null) {
    if (typeof project !== "string") return false;
    target["project"] = project;
  }
  if (inherit_settings != null) {
    if (!linked || typeof inherit_settings !== "boolean") return false;
    target["inherit"] = inherit_settings;
  }
  for (const options of [overrides, config]) {
    if (options == null) continue;
    if (!record(options)) return false;
    for (const [name, value] of Object.entries(options)) {
      if (!["model","effort"].includes(name) || typeof value !== "string" || value === "" ||
          target[name] !== undefined) return false;
      target[name] = value;
    }
  }
  return Object.keys(target).length > 0 ? target : undefined;
}
