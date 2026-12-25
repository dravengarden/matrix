// Turns what the fake API saw into comparable and storable evidence.
import { createHash } from "node:crypto";

const VOLATILE = [
  [/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>"],
  [/toolu_plugin_[A-Za-z0-9]+/g, "<call>"],
  [/[0-9a-f]{24,}/g, "<hex>"],
  [/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z/g, "<time>"],
  [/127\.0\.0\.1:\d+/g, "<loopback>"],
];

/** Text without the names, times and addresses that differ between two equal sessions. */
export function normal(text, session) {
  let result = text.replaceAll(session.root, "<root>").replaceAll(session.name, "<name>");
  for (const [pattern, name] of VOLATILE) result = result.replace(pattern, name);
  return result;
}

/** The first difference of two texts with its surroundings, or null. */
export function difference(left, right) {
  if (left === right) return null;
  let at = 0;
  while (at < left.length && left[at] === right[at]) at++;
  const part = (text) => text.slice(Math.max(0, at - 80), at + 160);
  return { at, left: part(left), right: part(right) };
}

// A text of one block is written as a plain string where no cache mark stands.
const plain = (value) =>
  JSON.stringify(value, (key, item) => {
    if (key === "cache_control") return undefined;
    const single = key === "content" && Array.isArray(item) && item.length === 1 && item[0];
    return single && single.type === "text" ? single.text : item;
  });

/**
 * Whether `later` goes on from `earlier`: same model, system prompt and tools,
 * and its messages begin with the earlier ones. The marks that say where to
 * cache move with every request and are left out here.
 */
export function continues(earlier, later) {
  for (const key of ["model", "system", "tools", "thinking", "tool_choice"]) {
    const changed = difference(plain(earlier[key]) ?? "", plain(later[key]) ?? "");
    if (changed) return { key, ...changed };
  }
  for (const [index, message] of earlier.messages.entries()) {
    const changed = difference(plain(message), plain(later.messages[index]) ?? "");
    if (changed) return { key: `messages[${index}]`, ...changed };
  }
  return null;
}

/** Headers of a request as `name: value`, without what differs by session. */
export function headers(request, session) {
  const lines = [];
  for (let index = 0; index < request.headers.length; index += 2) {
    const name = request.headers[index].toLowerCase();
    const secret = name === "authorization" || name === "x-api-key";
    const value = name === "content-length" ? "<n>" : normal(request.headers[index + 1], session);
    lines.push(`${name}: ${secret ? "<made up>" : value}`);
  }
  return lines;
}

/** Requests with each large part stored once, under its digest. */
export class Store {
  parts = {};

  part(value) {
    const text = JSON.stringify(value);
    if (text === undefined || text.length < 400) return value;
    const key = createHash("sha256").update(text).digest("hex").slice(0, 16);
    this.parts[key] = value;
    return `part:${key}`;
  }

  request(request, session) {
    const { at, method, url, body, side, kind, id, open, finished } = request;
    const kept = body && {
      ...body,
      system: this.part(body.system),
      tools: this.part(body.tools),
      ...(body.messages
        ? { messages: body.messages.map((message) => this.part(message)) }
        : undefined),
    };
    return {
      at,
      method,
      url,
      side,
      kind,
      id,
      answered: finished === true && !open,
      sha256: createHash("sha256").update(request.raw).digest("hex"),
      headers: headers(request, session),
      body: kept,
    };
  }
}
