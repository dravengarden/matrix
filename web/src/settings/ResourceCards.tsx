import { Alert, Button, Stack, Typography } from "@mui/material";
import { useCallback, createContext, lazy, Suspense, useContext, useEffect, useState } from "react";
import { CardDenied, cardRetryDelay, cardQuery, type useCardAccess } from "../useCardAccess";
import { IdentityChoices } from "../IdentityChoices";
import { useAboutPreferences } from "../aboutPreferences";
import { useAgents } from "../agents/useAgents";
const AgentsPage = lazy(() => import("../agents/AgentsPage"));
import { SettingsSearchScope, useSettingsRowVisible } from "./DesktopSettingsPrimitives";
import { matchingSettingsRows } from "./v4/settingsSearch";
import { resources, resourceRows } from "./resourceSections";
export { resources } from "./resourceSections";
export const CardAccess = createContext<ReturnType<typeof useCardAccess>>(undefined);
type Row = {
  ref: string;
  name: string;
  state: string;
  rev: string;
  view_rev?: string;
  facts?: Record<string, string | number | boolean>;
  links?: string[];
  facets?: Record<string, { rev?: string }>;
};
type Page = { items: Row[]; next?: string };
function AgentEditor() {
  const [open, setOpen] = useState(false);
  const { agents, error } = useAgents(open);
  const visible = useSettingsRowVisible("a");
  return (
    <>
      {visible && (
        <Button data-settings-shortcut="a" data-settings-row="" onClick={() => setOpen(true)}>
          Edit or replace Agents
        </Button>
      )}
      {open && error && <Alert severity="error">{error}</Alert>}
      {open && agents && (
        <Suspense fallback="Opening editor…">
          <AgentsPage agents={agents} onClose={() => setOpen(false)} />
        </Suspense>
      )}
    </>
  );
}
export function ResourceCards({ index }: { index: number }) {
  const access = useContext(CardAccess);
  const destination = resources.find((r) => r.index === index);
  if (!destination || access?.mode !== "ready") return null;
  const kinds = resourceRows(index).filter((row) => access.domains.includes(row.kind));
  return (
    <Stack spacing={1} sx={{ py: 1 }} key={access.owner + index}>
      {kinds.length === 0 && <Alert severity="info">No access to these resources.</Alert>}
      {kinds.length > 0 && <Explorer kinds={kinds} />}
      {index === 3 && <AgentEditor />}
      {index === 6 && <StatusBarChoices />}
    </Stack>
  );
}
function StatusBarChoices() {
  const layout = useAboutPreferences(true);
  return (
    <Stack spacing={1}>
      <Typography fontWeight={600}>Status Bar</Typography>
      {layout.error && (
        <Alert
          severity="warning"
          action={
            <>
              <Button disabled={layout.saving} onClick={() => void layout.retry()}>
                Retry
              </Button>
              {layout.pending && <Button onClick={layout.discard}>Discard</Button>}
            </>
          }
        >
          {layout.error}
        </Alert>
      )}
      {layout.data && (
        <IdentityChoices
          choices={layout.data.choices}
          values={{ ...layout.data.preferences.values, ...layout.pending?.changes }}
          disabled={layout.saving || !!layout.pending}
          onChange={(changes) => void layout.save(changes)}
        />
      )}
    </Stack>
  );
}
function Explorer({ kinds }: { kinds: ReturnType<typeof resourceRows> }) {
  const scope = useContext(SettingsSearchScope);
  const matches =
    scope &&
    matchingSettingsRows(scope.section, scope.query, scope.localOwner, undefined, scope.ready);
  const visible = kinds.filter((row) => !matches || matches.includes(row.shortcut));
  const [selected, setKind] = useState(kinds[0]!.kind);
  const kind = visible.find((row) => row.kind === selected)?.kind ?? visible[0]?.kind;
  if (!kind) return null;
  return (
    <>
      <Stack direction="row" flexWrap="wrap">
        {visible.map(({ kind: k, shortcut }) => (
          <Button
            key={k}
            data-settings-row=""
            data-settings-shortcut={shortcut}
            aria-pressed={kind === k}
            variant={kind === k ? "contained" : "text"}
            sx={{ minHeight: 44 }}
            onClick={() => setKind(k)}
          >
            {k.replaceAll("_", " ")}
          </Button>
        ))}
      </Stack>
      <ResourceList key={kind} kind={kind} />
    </>
  );
}
function ResourceList({ kind }: { kind: string }) {
  const [cursor, page] = useState<string>();
  const [data, setData] = useState<Page>();
  const [selected, select] = useState("");
  const [epoch, refresh] = useState(0);
  const [error, fail] = useState("");
  useEffect(() => {
    const reload = () => refresh((v) => v + 1);
    globalThis.addEventListener("cowboy:agents-updated", reload);
    globalThis.addEventListener("focus", reload);
    return () => {
      globalThis.removeEventListener("cowboy:agents-updated", reload);
      globalThis.removeEventListener("focus", reload);
    };
  }, []);
  useEffect(() => {
    const c = new AbortController();
    void cardQuery<Page>({ from: kind, take: 8, cursor }, c.signal)
      .then((reply) => {
        if (c.signal.aborted) return;
        if (!reply) throw new Error("Catalog unavailable");
        setData(reply.result);
        fail("");
        select((old) => (reply.result.items.some((row) => row.ref === old) ? old : ""));
      })
      .catch((e) => {
        if (!c.signal.aborted) {
          fail(String(e));
          select("");
          setData(undefined);
        }
      });
    return () => c.abort();
  }, [kind, cursor, epoch]);
  const denied = useCallback(() => {
    select("");
    setData(undefined);
    fail("Resource access unavailable");
  }, []);
  function move(next?: string) {
    select("");
    page(next);
    setData(undefined);
    fail("");
  }
  return (
    <>
      {error ? (
        <Alert
          severity="warning"
          action={
            <Button
              onClick={() => {
                move();
                refresh((v) => v + 1);
              }}
            >
              Retry
            </Button>
          }
        >
          {error}
        </Alert>
      ) : !data ? (
        <span role="status">Loading…</span>
      ) : !data.items.length ? (
        <Typography>No entries</Typography>
      ) : null}
      {data?.items.map((row) => (
        <Button
          key={row.ref}
          aria-pressed={selected === row.ref}
          sx={{ justifyContent: "start", minHeight: 44, textTransform: "none" }}
          onClick={() => select(row.ref)}
        >
          {row.name} · {row.state}
        </Button>
      ))}
      <Stack direction="row">
        {cursor && <Button onClick={() => move()}>First page</Button>}
        {data?.next && <Button onClick={() => move(data.next)}>Next page</Button>}
      </Stack>
      {selected && <Detail key={selected} id={selected} epoch={epoch} denied={denied} />}
    </>
  );
}
function Detail({ id, epoch, denied }: { id: string; epoch: number; denied: () => void }) {
  const [attempt, retry] = useState(0);
  const [facet, setFacet] = useState("");
  const [position, page] = useState<{
    cursor: string;
    facet: string;
    revision: string;
    view: string;
  }>();
  const cursor = position?.cursor;
  const [current, set] = useState<{ row: Row; epoch: number; attempt: number }>();
  const [detail, show] = useState<{ key: string; data: unknown; next?: string | undefined }>();
  const [error, fail] = useState("");
  useEffect(() => {
    const c = new AbortController();
    show(undefined);
    void cardQuery<Row>({ ref: id }, c.signal)
      .then(({ result }) => {
        if (c.signal.aborted) return;
        fail("");
        page((old) =>
          old && old.view === result.view_rev && old.revision === result.facets?.[old.facet]?.rev
            ? old
            : undefined,
        );
        setFacet((f) => (Object.hasOwn(result.facets ?? {}, f) ? f : ""));
        set({ row: result, epoch, attempt });
      })
      .catch((e) => {
        if (c.signal.aborted) return;
        if (e instanceof CardDenied) denied();
        else {
          set(undefined);
          fail(String(e));
        }
      });
    return () => c.abort();
  }, [epoch, id, denied, attempt]);
  const card = current?.row;
  useEffect(() => {
    show(undefined);
    if (!facet || !current || current.epoch !== epoch || current.attempt !== attempt) return;
    const c = new AbortController();
    void cardQuery<{ data: unknown; next?: string; rev: string; view_rev: string }>(
      { ref: id, facet, cursor },
      c.signal,
    )
      .then(({ result }) => {
        if (c.signal.aborted) return;
        const metadata = current.row.facets?.[facet];
        if (result.view_rev !== current.row.view_rev || result.rev !== metadata?.rev) {
          denied();
          return;
        }
        fail("");
        show({ key: facet, data: result.data, next: result.next });
      })
      .catch((e) => {
        if (c.signal.aborted) return;
        if (e instanceof CardDenied) denied();
        else fail(String(e));
      });
    return () => c.abort();
  }, [current, epoch, facet, id, cursor, denied, attempt]);
  const refresh = useCallback(() => {
    fail("");
    retry((v) => v + 1);
  }, []);
  useEffect(() => {
    const wait = cardRetryDelay();
    if (!error || !wait) return;
    const timer = setTimeout(refresh, wait);
    return () => clearTimeout(timer);
  }, [error, refresh]);
  if (error)
    return (
      <Alert
        severity="warning"
        action={
          <Button disabled={cardRetryDelay() > 0} onClick={refresh}>
            Retry
          </Button>
        }
      >
        {error}
      </Alert>
    );
  if (!card) return <span role="status">Loading details…</span>;
  const facets = Object.keys(card.facets ?? {});
  return (
    <Stack sx={{ overflowWrap: "anywhere" }}>
      <Typography fontWeight={600}>
        {card.name} · {card.rev}
      </Typography>
      {Object.entries(card.facts ?? {}).map(([k, v]) => (
        <Typography key={k}>
          {k.replaceAll("_", " ")} · {String(v)}
        </Typography>
      ))}
      {card.links?.map((link) => (
        <Typography key={link}>{link}</Typography>
      ))}
      {Array.from(facets).map((k) => (
        <Button
          key={k}
          onClick={() => {
            page(undefined);
            setFacet(facet === k ? "" : k);
          }}
        >
          {k.replaceAll("_", " ")}
        </Button>
      ))}
      {detail?.next && (
        <Button
          onClick={() => {
            const revision = card.facets?.[facet]?.rev;
            if (detail.next && revision && card.view_rev)
              page({ cursor: detail.next, facet, revision, view: card.view_rev });
          }}
        >
          Next bindings
        </Button>
      )}
      {cursor && <Button onClick={() => page(undefined)}>First bindings</Button>}
      {facet &&
      detail?.key === facet &&
      (facet === "usage" || facet === "quota_pools") &&
      detail.data &&
      typeof detail.data === "object"
        ? Object.entries(detail.data).map(([key, value]) => (
            <Typography key={key}>
              {key === "ids" ? "Quota Pools" : key} ·{" "}
              {Array.isArray(value) ? value.join(", ") || "None" : String(value)}
            </Typography>
          ))
        : facet &&
          detail?.key === facet && (
            <Typography component="pre" sx={{ whiteSpace: "pre-wrap" }}>
              {JSON.stringify(detail.data, null, 2)}
            </Typography>
          )}
    </Stack>
  );
}
