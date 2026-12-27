import { record } from "../../crates/service/contract.generated.ts";
export function wireText(update: Readonly<Record<string, unknown>>): string {
  const content = update["content"];
  return record(content) && typeof content["text"] === "string" ? content["text"] : "";
}
