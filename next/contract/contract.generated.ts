// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_Id, decodeId, type T_Number, decodeNumber, type T_Proposal, decodeProposal } from "./contract.part1.generated.ts";


export type T_Turn = { readonly actor: T_Id; readonly input_id: T_Id; readonly source_pos: T_Number; readonly expected_rev: T_Number; readonly proposal: T_Proposal };

export function decodeTurn(raw: unknown): T_Turn | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["actor", "input_id", "source_pos", "expected_rev", "proposal"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "actor")) return new Refusal("actor", "required");
  const v_actor = decodeId(raw["actor"]);
  if (v_actor instanceof Refusal) return v_actor.at("actor");
  if (!Object.hasOwn(raw, "input_id")) return new Refusal("input_id", "required");
  const v_input_id = decodeId(raw["input_id"]);
  if (v_input_id instanceof Refusal) return v_input_id.at("input_id");
  if (!Object.hasOwn(raw, "source_pos")) return new Refusal("source_pos", "required");
  const v_source_pos = decodeNumber(raw["source_pos"]);
  if (v_source_pos instanceof Refusal) return v_source_pos.at("source_pos");
  if (!Object.hasOwn(raw, "expected_rev")) return new Refusal("expected_rev", "required");
  const v_expected_rev = decodeNumber(raw["expected_rev"]);
  if (v_expected_rev instanceof Refusal) return v_expected_rev.at("expected_rev");
  if (!Object.hasOwn(raw, "proposal")) return new Refusal("proposal", "required");
  const v_proposal = decodeProposal(raw["proposal"]);
  if (v_proposal instanceof Refusal) return v_proposal.at("proposal");
  return { actor: v_actor, input_id: v_input_id, source_pos: v_source_pos, expected_rev: v_expected_rev, proposal: v_proposal };
}
