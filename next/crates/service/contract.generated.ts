// Generated from contract.tsp. Do not edit.
export * from "./contract.part3.generated.ts";
import { Refusal, record, refusal, newer, type T_Id, decodeId, type T_FilePath, decodeFilePath, type T_UploadDigest, decodeUploadDigest, type T_Count, decodeCount, type T_Detail, decodeDetail } from "./contract.part3.generated.ts";


export type T_TreeAsk = { readonly session: T_Id; readonly path: T_FilePath };

export function decodeTreeAsk(raw: unknown): T_TreeAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "path"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFilePath(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  return { session: v_session, path: v_path };
}

export type T_UploadReceipt = { readonly digest: T_UploadDigest; readonly bytes: T_Count; readonly media: T_Detail };

export function decodeUploadReceipt(raw: unknown): T_UploadReceipt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["digest", "bytes", "media"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeUploadDigest(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  if (!Object.hasOwn(raw, "bytes")) return new Refusal("bytes", "required");
  const v_bytes = decodeCount(raw["bytes"]);
  if (v_bytes instanceof Refusal) return v_bytes.at("bytes");
  if (!Object.hasOwn(raw, "media")) return new Refusal("media", "required");
  const v_media = decodeDetail(raw["media"]);
  if (v_media instanceof Refusal) return v_media.at("media");
  return { digest: v_digest, bytes: v_bytes, media: v_media };
}
