import {
  type T_PinDetail,
  type T_PinMeta,
  decodeWorkRead,
  decodePinRead,
  decodePinMessage,
  decodePinFile,
  decodePinDetail,
  decodePinList,
  Refusal,
  fromService,
} from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";

export function pins(call: Call) {
  async function post(
    path: string,
    body: unknown,
    signal?: AbortSignal,
  ): Promise<unknown> {
    if (body instanceof Refusal) throw new Error("Invalid message position");
    const res = await call("/v1/pins" + path, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
      signal: signal ?? AbortSignal.timeout(15000),
    });
    if (!res.ok)
      throw new Error(
        "Pin unavailable. Use a completed reply of up to 262144 characters. Each session holds 128 pins.",
      );
    return res.json();
  }
  async function detail(path: string, body: unknown, signal?: AbortSignal) {
    const raw = await post(path, body, signal);
    const result = fromService(() => decodePinDetail(raw));
    if (result instanceof Refusal) throw new Error("Invalid pinned reply");
    return result;
  }
  return {
    async list(
      session: string,
      signal?: AbortSignal,
    ): Promise<readonly T_PinMeta[]> {
      const raw = await post("/list", decodeWorkRead({ session }), signal);
      const result = fromService(() => decodePinList(raw));
      if (
        result instanceof Refusal ||
        result.docs.some((d) => d.session !== session)
      )
        throw new Error("Invalid session pins");
      return result.docs;
    },
    async save(
      session: string,
      first: number,
      last: number,
      signal?: AbortSignal,
    ): Promise<T_PinDetail> {
      const result = await detail(
        "",
        decodePinMessage({ session, first, last }),
        signal,
      );
      if (
        result.doc.session !== session ||
        result.doc.first !== first ||
        result.doc.last !== last
      )
        throw new Error("Unexpected pinned reply");
      return result;
    },
    /** The service reads the file from its Machine. */
    async file(
      session: string,
      path: string,
      more: { readonly title?: string; readonly revision?: string },
      signal?: AbortSignal,
    ): Promise<T_PinDetail> {
      const result = await detail("/file", decodePinFile({ session, path, ...more }), signal);
      if (result.doc.session !== session || result.doc.presentation?.path !== path)
        throw new Error("Unexpected pinned file");
      return result;
    },
    async get(
      id: string,
      action: "read" | "remove" | "repin" | "unpin",
      signal?: AbortSignal,
    ): Promise<T_PinDetail> {
      const result = await detail(
        "/" + action,
        decodePinRead({ id }),
        signal,
      );
      if (result.doc.id !== id) throw new Error("Unexpected pinned reply");
      return result;
    },
  };
}
