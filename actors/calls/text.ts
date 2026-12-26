import {
  decodeDisplayed,
  decodeLine,
  Refusal,
  type T_Display,
  type T_ReviewLine,
} from "./contract.generated.ts";

function id(value: string) {
  return /^[A-Za-z0-9_.-]{1,128}$/.test(value);
}

function inputHint(detail?: string) {
  switch (detail ?? "") {
    case "context_unsupported":
      return "every files entry must be a regular file inside root, not a directory or a symlink; list a directory's files one by one";
    case "context_unreadable":
      return "a files entry does not exist under root on the target machine; pass existing paths relative to root";
    case "source_unavailable":
      return "root must be an existing Git worktree inside a workspace this session may read";
    case "subdirectory_unsupported":
      return "root must be the top of a Git worktree (git rev-parse --show-toplevel), not a subdirectory";
    case "not_a_repository":
      return "root must be a Git worktree";
    case "unborn_head":
      return "root needs at least one commit";
    case "base_not_found":
      return "resolve base with git rev-parse in this worktree and pass the full SHA";
    case "nothing_to_review":
      return "commit or save the change, or pass base as the commit before it";
    case "submodule_unsupported":
      return "a submodule has local changes or an unsupported path; clean submodules are retained only as commit pointers, so review submodule contents from that submodule's own Git root";
    case "symlink_unsupported":
      return "the worktree contains a symlink pointing outside root, which a snapshot cannot carry";
    default:
      return null;
  }
}

function hintFor(input: T_Display) {
  const code: string = input.error?.code ?? "";
  switch (code) {
    case "account_purge_in_progress":
      return "native conversation cleanup temporarily blocks this account from starting; retry the call on the same account and preset after cleanup finishes";
    case "provider_startup_failed":
      return "the child runtime crashed or was interrupted before configuration was confirmed; inspect its lifecycle events for memory admission or authentication failures before retrying; do not change the requested preset to work around a startup failure";
    case "configuration_unconfirmed":
      return "no prompt was sent: compare expected and observed configuration in detail and inspect the child's configuration/lifecycle events; check the exact Provider generation before retrying; do not switch models or lower effort to hide the mismatch";
    default:
      return inputHint(input.error?.detail);
  }
}

function notice(input: T_Display) {
  const title = input.title === undefined ? "" : " (" + input.title + ")";
  const error = input.error !== undefined ? ", error " + input.error.code : "";
  const hint = inputHint(input.error?.detail);
  let text =
    "[Matrix] Managed call " +
    input.call_id +
    title +
    " finished: " +
    input.state +
    error +
    '. Read it with matrix_read: matrix.calls.result("' +
    input.call_id +
    '",{offset:0,chars:12000}). A running, failed or partial review is never evidence of a clean review.';
  if (hint !== null) text += " No agent ran: " + hint + ", then start a new call.";
  if (input.error?.code === "refusal" && input.error.detail === "cyber_flag")
    text +=
      ' The provider\'s safety filter withheld the result after the work ran; the same input on this provider will likely be refused again. Use another provider (for example provider:"claude-code") or narrow the request.';
  if (
    input.error?.code === "review_incomplete" &&
    input.state === "failed" &&
    input.review &&
    input.findings > 0
  )
    text +=
      " Its result still holds " +
      input.findings +
      " findings: read them with calls.result before deciding whether to continue that child or start a fresh review.";
  return text;
}

export function display(input: T_Display): ReturnType<typeof decodeDisplayed> {
  if (!id(input.call_id)) return new Refusal();
  const terminal = ["completed", "failed", "cancelled"].includes(input.state);
  return decodeDisplayed({
    tag: input.tag,
    next: terminal ? "result" : "wait",
    hint: hintFor(input),
    notice: terminal ? notice(input) : null,
  });
}

function reviewLine(input: T_ReviewLine) {
  if (input.unknown && input.request_id !== undefined && id(input.request_id))
    return "review outcome unknown; inspect with: matrix call observe " + input.request_id;
  const code: string = input.code ?? "unknown";
  switch (code) {
    case "calls_disabled":
    case "policy_denied":
    case "calls_declined":
    case "same_agent":
      return "skipped: reviews are off for this session (" + code + ")";
    case "concurrency_limit":
      return "skipped: review budget reached (concurrency_limit)";
    case "call_limit":
      if (input.used !== undefined && input.limit !== undefined)
        return (
          "skipped: review budget for this turn reached (call_limit: " +
          input.used +
          " of " +
          input.limit +
          " calls used; do not retry this turn: the owner's next message, or its creator's first message in each creator turn, resets it, and only the owner can raise it in Tools)"
        );
      return "skipped: review budget for this turn reached (call_limit)";
    default:
      return "review unavailable: " + code;
  }
}

export function line(input: T_ReviewLine): ReturnType<typeof decodeLine> {
  return decodeLine({ tag: input.tag, text: reviewLine(input) });
}
