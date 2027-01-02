import { pins } from "./pins.ts";
import type { Envelope } from "./wire.ts";
import {
  decodeDocumentList,
  decodeDocumentRead,
  fromService,
  Refusal,
  type T_PinMeta,
  type T_PinDetail,
  record,
} from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";

/** From here on a position is no place in the conversation: a person pinned
 *  the file, and no card shows it (join/file_pin.rs). */
const APART = 2 ** 52;

function metadata(m: T_PinMeta, ranges?: ReplyRanges) {
  const file = m.presentation;
  const card = file != null && m.first < APART;
  return {
    id: m.id,
    session_id: m.session,
    owner_user_id: "",
    presented_by: card ? "agent" : "human",
    status: m.unpinned === true ? "unpinned" : "active",
    source_kind: file != null ? "workspace_file" : "session_message",
    title: m.title,
    title_source: file?.agent_title === true ? "agent" : file != null && !card && String(m.title) !== String(file.path) ? "human" : "controller",
    summary: file?.summary ?? null,
    change_id: null,
    workspace_path: file?.path ?? null,
    message_id: file != null ? null : ranges?.message(m) ?? `reply-${m.first}-${m.last}`,
    draft_id: null,
    machine_id: null,
    branch: null,
    worktree_head_sha: null,
    closed_commit_sha: null,
    revision_label: file?.revision ?? "Reply",
    spec_digest: null,
    snapshot_sha: m.digest,
    previous_snapshot_sha: null,
    promoted_to_sidebar: false,
    sidebar_folder_id: "",
    trashed_at_ms: null,
    card_id: card ? m.id : null,
    card_event_seq: card ? m.first : null,
    ...(file != null ? { request_feedback: file.feedback } : {}),
    created_at_ms: m.created,
    updated_at_ms: m.created,
  };
}

export function documentCard(pin: T_PinMeta): Record<string, unknown> {
  const doc = metadata(pin);
  return {
    kind: "_cowboy.doc_card",
    doc_id: doc.id,
    session_id: doc.session_id,
    presented_by: doc.presented_by,
    source_kind: doc.source_kind,
    workspace_path: doc.workspace_path,
    title: doc.title,
    title_source: doc.title_source,
    revision_label: doc.revision_label,
    summary: doc.summary,
    request_feedback: doc.request_feedback,
  };
}

export async function documents(
  call: Call,
  request: Request,
  ranges?: ReplyRanges,
): Promise<Response> {
  const trashed = new URL(request.url).searchParams.get("include_trashed") === "true";
  const docs: ReturnType<typeof metadata>[] = [];
  let before: number | undefined;
  for (let page = 0; page < 64; page++) {
    const query = decodeDocumentRead({ trashed, ...(before === undefined ? {} : { before }) });
    if (query instanceof Refusal) break;
    const res = await call("/v1/documents", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(query),
      signal: request.signal,
    });
    if (!res.ok) return res;
    const raw: unknown = await res.json();
    const list = fromService(() => decodeDocumentList(raw));
    if (list instanceof Refusal) break;
    docs.push(...list.docs.map((doc) => metadata(doc, ranges)));
    if (list.before === undefined) return Response.json({ docs });
    if (before !== undefined && list.before >= before) break;
    before = list.before;
  }
  return Response.json({ error: "Could not read the complete document list." }, { status: 409 });
}

// The legacy page identifies a reply by the worker message ID. Resolve it
// only against observed text, including pages arriving in reverse order.
// The service verifies completion, identity and every intervening frame.
export class ReplyRanges {
  readonly #ranges = new Map<string, { first: number; last: number; key: string }>();
  readonly #messages = new Map<string, string>();
  message(doc: T_PinMeta): string | undefined {
    const id = this.#messages.get(JSON.stringify([doc.session, doc.first]));
    if ((id == null || id === "")) return;
    const range = this.find(doc.session, id);
    return range?.last === doc.last ? id : undefined;
  }
  observe(envelope: Envelope): void {
    if (envelope.kind !== "update") return;
    const { sessionUpdate, messageId, content } = envelope.update;
    if (
      sessionUpdate !== "agent_message_chunk" ||
      typeof messageId !== "string" ||
      messageId === "" ||
      !record(content) ||
      content["type"] !== "text"
    )
      return;
    const key = JSON.stringify([envelope.session_id, messageId]);
    const seq = envelope.seq;
    const range = this.#ranges.get(key);
    if (range != null) {
      if (seq < range.first) {
        this.#messages.delete(range.key);
        range.key = JSON.stringify([envelope.session_id, seq]);
        this.#messages.set(range.key, messageId);
        range.first = seq;
      }
      range.last = Math.max(range.last, seq);
    } else {
      const firstKey = JSON.stringify([envelope.session_id, seq]);
      this.#ranges.set(key, { first: seq, last: seq, key: firstKey });
      this.#messages.set(firstKey, messageId);
      if (this.#ranges.size > 8192) {
        const oldest = this.#ranges.entries().next().value;
        if (oldest != null) {
          this.#ranges.delete(oldest[0]);
          this.#messages.delete(oldest[1].key);
        }
      }
    }
  }
  find(session: string, id: string): { first: number; last: number } | undefined {
    return this.#ranges.get(JSON.stringify([session, id]));
  }
}

function detail(snapshot: T_PinDetail, ranges?: ReplyRanges) {
  return {
    doc: metadata(snapshot.doc, ranges),
    state: "live",
    text: snapshot.text,
    previous_text: null,
    snapshot_truncated: false,
    disk_changed: false,
    provenance: { machine_id: null, branch: null, head_sha: null },
    spec: null,
    closed_in: null,
    living_spec_targets: [],
    originating_session_status: null,
    diagnostic: null,
  };
}

export async function documentRequest(
  req: Request,
  call: Call,
  offers: unknown,
  ranges?: ReplyRanges,
): Promise<Response | undefined> {
  const url = new URL(req.url);
  const list = /^\/api\/sessions\/(n-[\w.:-]+)\/(pinned-docs|delegated-reviews)$/.exec(
    url.pathname,
  );
  const item = /^\/api\/pinned-docs\/(n-pin-[a-z0-9]+)(\/reload)?$/.exec(url.pathname);
  const get = req.method === "GET";
  if (
    get &&
    url.pathname === "/api/review-recognizers" &&
    url.searchParams.get("session_id")?.startsWith("n-") === true
  )
    return Response.json({ scan_cap_bytes: 0, recognizers: [] });
  if (list == null && item == null) return;
  const unavailable = () =>
    Response.json({ error: "This document action is unavailable." }, { status: 409 });
  if (url.search !== "") return unavailable();
  const enabled = record(offers) && offers["message_pins"] === true;
  const client = pins(call);
  try {
    const session = list?.[1];
    if ((session != null && session !== "")) {
      if (list?.[2] === "delegated-reviews")
        return get ? Response.json({ planner_session_id: session, children: [] }) : unavailable();
      if (get)
        return Response.json({
          docs: enabled
            ? (await client.list(session, req.signal)).map((doc) => metadata(doc, ranges))
            : [],
          active_spec_id: null,
        });
      if (!enabled || req.method !== "POST") return unavailable();
      const body: unknown = await req.json();
      if (record(body) && body["source_kind"] === "workspace_file") {
        const { path, title, revision_label: revision, source_kind: _, ...rest } = body;
        if (typeof path !== "string" || Object.keys(rest).length > 0 ||
            (title !== undefined && typeof title !== "string") ||
            (revision !== undefined && typeof revision !== "string"))
          return unavailable();
        return Response.json(detail(await client.file(session, path, {
          ...(title === undefined ? {} : { title }), ...(revision === undefined ? {} : { revision }),
        }, req.signal), ranges));
      }
      if (
        !record(body) ||
        Object.keys(body).length !== 2 ||
        body["source_kind"] !== "session_message" ||
        typeof body["message_id"] !== "string"
      )
        return unavailable();
      const range = ranges?.find(session, body["message_id"]);
      if (range == null) return unavailable();
      return Response.json(
        detail(await client.save(session, range.first, range.last, req.signal), ranges),
      );
    }
    const id = item?.[1];
    if (!enabled || (id == null || id === "")) return unavailable();
    if ((item?.[2] != null && item?.[2] !== "") ? req.method === "POST" && req.body == null : get)
      return Response.json(detail(await client.get(id, "read", req.signal), ranges));
    if ((item?.[2] != null && item?.[2] !== "")) return unavailable();
    if (req.method === "PATCH") {
      const body: unknown = await req.json();
      if (!record(body) || Object.keys(body).length !== 1) return unavailable();
      const status = body["status"];
      if (status !== "active" && status !== "unpinned") return unavailable();
      const result = await client.get(id, status === "active" ? "repin" : "unpin", req.signal);
      const doc = metadata(result.doc, ranges);
      if (doc.status !== status) throw new Error("Unexpected pin status");
      return Response.json(doc);
    }
    if (req.method !== "DELETE" || req.body != null) return unavailable();
    await client.get(id, "remove", req.signal);
    return new Response(null, { status: 204 });
  } catch {
    req.signal.throwIfAborted();
    return Response.json(
      { error: "Document unconfirmed. Check the list before trying again." },
      { status: 409 },
    );
  }
}
