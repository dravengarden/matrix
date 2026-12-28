import { Button, MenuItem, Stack, TextField, Typography } from "@mui/material";
import { useEffect, useState } from "react";
import { fetchCodeChanges } from "../review/codeApi";
import { joinedSession } from "../joinedSession";
import { useStoreSelector } from "../store";
import { heldReason } from "./serviceFunctions";

interface Reviewer {
  provider: string;
  account: string;
}
interface Review {
  call: string;
  child: string;
  state: string;
  approval_waiting: boolean;
}
interface Page {
  calls: Review[];
  next?: number;
}
interface Reviews {
  accounts(project: string): Promise<Reviewer[]>;
  start(input: unknown): Promise<Review>;
  list(session: string, before?: number): Promise<Page>;
  result(session: string, id: string, offset: number): Promise<{ text: string; next?: number }>;
}
function api() {
  return (globalThis as { matrixReviews?: Reviews }).matrixReviews;
}

export function reviewsAvailable(session?: string | null) {
  return (
    !!session && joinedSession(session) && !!api() && !heldReason("session.reviewCalls", session)
  );
}

function Result({ service, session, row }: { service: Reviews; session: string; row: Review }) {
  const [text, setText] = useState("");
  const [next, setNext] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  async function read() {
    setBusy(true);
    try {
      const page = await service.result(session, row.call, next);
      setText((previous) => previous + page.text);
      setNext(page.next ?? 0);
      setError(false);
    } catch {
      setError(true);
    } finally {
      setBusy(false);
    }
  }
  return (
    <Stack gap={1}>
      <Typography variant="body2">
        {row.child} · {row.approval_waiting ? "Waiting for approval" : row.state}
      </Typography>
      {text && <Typography sx={{ whiteSpace: "pre-wrap" }}>{text}</Typography>}
      {error && (
        <Typography role="status">No answer available. Check the review session.</Typography>
      )}
      {row.state !== "open" && (!text || next > 0) && (
        <Button disabled={busy} onClick={() => void read()}>
          {text ? "Read more" : "Read result"}
        </Button>
      )}
    </Stack>
  );
}

// The work-tabs comparison includes working files. Its revision is a
// fingerprint, never a commit id. Only a chosen path becomes review focus.
function ChangeFocus({ session, add }: { session: string; add: (path: string) => void }) {
  const [paths, setPaths] = useState<string[]>([]);
  const [partial, setPartial] = useState(false);
  useEffect(() => {
    const abort = new AbortController();
    void fetchCodeChanges(session, abort.signal)
      .then(async (current) => {
        const list = current.defaultComparison
          ? await fetchCodeChanges(session, abort.signal, current.defaultComparison)
          : current;
        if (!abort.signal.aborted) {
          setPaths(list.changes.map((c) => c.path));
          setPartial(list.truncated);
        }
      })
      .catch(() => {});
    return () => abort.abort();
  }, [session]);
  if (!paths.length) return null;
  return (
    <TextField
      select
      label="Focus on a changed file"
      value=""
      helperText={
        partial
          ? "Partial list, including working files. Only commits are reviewed."
          : "Includes working files. Only commits are reviewed."
      }
      onChange={(e) => add(e.target.value)}
    >
      {paths.map((path) => (
        <MenuItem key={path} value={path}>
          {path}
        </MenuItem>
      ))}
    </TextField>
  );
}

export function ReviewCalls({ session }: { session: string }) {
  const service = api();
  const source = useStoreSelector((s) => s.sessions.find((row) => row.id === session));
  const project = source?.cwd;
  const changes = (source as { next_changes?: boolean } | undefined)?.next_changes === true;
  const { accounts, account, setAccount } = useReviewers(service, project);
  const [base, setBase] = useState("");
  const [commit, setCommit] = useState("");
  const [notes, setNotes] = useState("");
  const [page, setPage] = useState<Page>();
  const [before, setBefore] = useState<number>();
  const [revision, refresh] = useState(0);
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const [offline, setOffline] = useState(false);
  useEffect(() => {
    if (!service) return;
    let stale = false;
    let timer: ReturnType<typeof setTimeout>;
    async function load() {
      if (!service) return;
      try {
        const data = await service.list(session, before);
        if (!stale) {
          setPage(data);
          setOffline(false);
        }
      } catch {
        if (!stale) setOffline(true);
      }
      if (!stale) timer = setTimeout(() => void load(), 5000);
    }
    void load();
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  }, [service, session, before, revision]);
  const reviewer = accounts.find((row) => row.account === account);
  const valid =
    /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/i.test(base) &&
    base.length === commit.length &&
    /^[a-f0-9]+$/i.test(commit) &&
    base.toLowerCase() !== commit.toLowerCase();
  async function start() {
    if (!service || !reviewer || !valid || busy) return;
    setBusy(true);
    const operation = "review-" + crypto.randomUUID();
    try {
      const row = await service.start({
        session,
        operation,
        request: {
          ...reviewer,
          project,
          purpose: "review",
          base,
          commit,
          title: "Review " + commit.slice(0, 12),
          text: notes.trim() || "Check for concrete defects and regressions.",
        },
      });
      setMessage("Review accepted · " + row.child);
    } catch {
      setMessage(
        "Review unconfirmed. Check the list before starting another. Operation " + operation,
      );
    } finally {
      setBusy(false);
      setBefore(undefined);
      refresh((n) => n + 1);
    }
  }
  return (
    <Stack gap={2} p={2} sx={{ flex: 1, minHeight: 0, overflow: "auto", overflowWrap: "anywhere" }}>
      <Typography variant="h6">Review</Typography>
      <Typography variant="body2">
        Only committed changes in {project || "this project"}. Enter both full commit IDs. Keep the
        source worker running to start a review.
      </Typography>
      {reviewer && !source?.parent_session_id ? (
        <>
          <TextField
            select
            label="Reviewer"
            value={account}
            onChange={(e) => setAccount(e.target.value)}
          >
            {accounts.map((row) => (
              <MenuItem key={row.account} value={row.account}>
                {row.provider} · {row.account}
              </MenuItem>
            ))}
          </TextField>
          <TextField
            label="Base commit"
            value={base}
            onChange={(e) => setBase(e.target.value.trim())}
          />
          <TextField
            label="Commit to review"
            value={commit}
            onChange={(e) => setCommit(e.target.value.trim())}
          />
          {changes && (
            <ChangeFocus
              session={session}
              add={(path) =>
                setNotes((old) => [old, "Check " + JSON.stringify(path)].filter(Boolean).join("\n"))
              }
            />
          )}
          <TextField
            label="Focus (optional)"
            multiline
            value={notes}
            onChange={(e) => setNotes(e.target.value)}
          />
          <Button
            variant="contained"
            disabled={busy || !valid || notes.length > 7000}
            onClick={() => void start()}
          >
            Start review
          </Button>
        </>
      ) : (
        <Typography>No reviewer available for this session.</Typography>
      )}
      {message && <Typography role="status">{message}</Typography>}
      {offline && <Typography role="status">Review list unavailable</Typography>}
      {page?.calls.map(
        (row) => service && <Result key={row.call} session={session} row={row} service={service} />,
      )}
      {!!page?.next && <Button onClick={() => setBefore(page.next)}>Older reviews</Button>}
      {!!before && <Button onClick={() => setBefore(undefined)}>Latest reviews</Button>}
    </Stack>
  );
}

function useReviewers(service: Reviews | undefined, project: string | undefined) {
  const [accounts, setAccounts] = useState<Reviewer[]>([]);
  const [account, setAccount] = useState("");
  useEffect(() => {
    if (!service || !project) return;
    let stale = false;
    void service.accounts(project).then(
      (rows) => {
        if (!stale) {
          setAccounts(rows);
          setAccount(rows[0]?.account ?? "");
        }
      },
      () => {
        if (!stale) setAccounts([]);
      },
    );
    return () => {
      stale = true;
    };
  }, [project, service]);
  return { accounts, account, setAccount };
}
