import {
  decodeAnswer,
  Refusal,
  type T_Answer,
  type T_Command,
  type T_Events,
  type T_Summary,
} from "./contract.generated.ts";

function compact(text: string): string {
  const start = Array.from(text).slice(0, 640).join("");
  const line = start
    .split(/\p{White_Space}+/u)
    .filter((word) => word.length > 0)
    .join(" ");
  return Array.from(line).slice(0, 320).join("");
}

function preview(events: T_Events): string {
  let text = "";
  let remaining = 640;
  for (const event of events.slice(-64).reverse()) {
    if (event.tag === "user" || event.tag === "boundary" || event.tag === "end") break;
    if (event.tag === "message" && event.is_text && event.text !== undefined) {
      const tail = Array.from(event.text).slice(-remaining);
      text = tail.join("") + text;
      remaining -= tail.length;
      if (remaining === 0) break;
    }
    if (event.tag === "tool") {
      if (text.length > 0) break;
      const line = compact(event.title ?? "");
      if (line.length > 0) return line;
    }
  }
  for (const line of text.split("\n").reverse()) {
    const result = compact(line);
    if (result.length > 0) return result;
  }
  return "";
}

function finalText(events: T_Events, afterAnswer: boolean): string {
  const chunks = [];
  let id: string | undefined;
  let length = 0;
  for (const row of events.toReversed()) {
    if (row.tag === "message") {
      if (row.id !== undefined && id !== undefined && row.id !== id) break;
      if (row.text !== undefined) chunks.push(row.text);
      if (row.id !== undefined) {
        id = row.id;
        length = chunks.length;
      }
    } else if (row.tag === "tool" || row.tag === "other") {
      if (!afterAnswer || !row.after) break;
    } else if (row.tag === "boundary" && row.clear) break;
  }
  return chunks
    .slice(0, id === undefined ? chunks.length : length)
    .reverse()
    .join("");
}

function summary(input: T_Summary) {
  const echo = input.events[input.echo];
  if (echo?.tag !== "user") return null;
  const named = new Set<string>();
  let anonymous = 0;
  const turn = [];
  for (const event of input.events.slice(input.echo + 1)) {
    if (event.tag === "end")
      return {
        stop_reason: event.reason,
        final_text: finalText(turn, input.after_answer),
        tool_calls: named.size + anonymous,
      };
    if (
      event.tag === "user" &&
      !event.steering &&
      event.cmid !== undefined &&
      event.cmid !== echo.cmid
    )
      return null;
    if (event.tag === "tool") {
      if (event.id !== undefined && event.id !== "") named.add(event.id);
      else if (!event.update) anonymous++;
    }
    turn.push(event);
  }
  return null;
}

export function view(command: T_Command): T_Answer | Refusal {
  const input = command.facts[0];
  if (input === undefined) return new Refusal();
  switch (input.tag) {
    case "preview":
      return decodeAnswer({ tag: input.tag, text: preview(input.events) });
    case "summary":
      return decodeAnswer({ tag: input.tag, turn: summary(input) });
  }
}
