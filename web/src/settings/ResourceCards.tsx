import { Alert, Button, Stack, Typography } from "@mui/material";
import { createContext, lazy, Suspense, useContext, useEffect, useState } from "react";
import { cardQuery, type useCardAccess } from "../useCardAccess";
import { IdentityChoices } from "../IdentityChoices";
import { useAboutPreferences } from "../aboutPreferences";
import { useAgents } from "../agents/useAgents";
const AgentsPage = lazy(() => import("../agents/AgentsPage"));
export const resources = [
  {
    id: "agent",
    index: 3,
    label: "Agents",
    kinds: ["agent", "route"],
    description: "Defaults, revisions, Replace Agent and Routes",
  },
  {
    id: "providers",
    index: 4,
    label: "Accounts",
    kinds: ["account", "identity", "entitlement"],
    description: "Identity groups, credentials and entitlements",
  },
  {
    id: "integration",
    index: 10,
    label: "Skills & MCP",
    kinds: ["skill", "mcp_server", "policy_profile"],
    description: "Skills, MCP servers, policy profiles and Agent bindings",
  },
  {
    id: "machines",
    index: 5,
    label: "Machines & Placement",
    kinds: ["machine", "workspace"],
    description: "Availability, workspaces and restrictions",
  },
  {
    id: "usage",
    index: 6,
    label: "Usage",
    kinds: ["account", "agent"],
    description: "Account and Agent metrics, quota pools and status bar",
  },
  {
    id: "automations",
    index: 11,
    label: "Automations",
    kinds: ["automation"],
    description: "Definitions, revisions and approval state",
  },
] as const;
export const CardAccess = createContext<ReturnType<typeof useCardAccess>>(undefined);
type Row = {
  ref: string;
  name: string;
  state: string;
  rev: string;
  facts?: Record<string, string | number | boolean>;
  links?: string[];
  facets?: Record<string, unknown>;
};
type Page = { items: Row[]; next?: string };
function AgentEditor() {
  const [open, setOpen] = useState(false);
  const { agents, error } = useAgents(open);
  return (
    <>
      <Button onClick={() => setOpen(true)}>Edit or replace Agents</Button>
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
  const kinds = destination.kinds.filter((k) => access.domains.includes(k));
  return (
    <Stack spacing={1} sx={{ py: 1 }} key={access.owner + index}>
      {kinds.length === 0 && <Alert severity="info">No access to these resources.</Alert>}
      {kinds.length > 0 && <Explorer kinds={kinds} usage={index === 6} />}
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
function Explorer({ kinds, usage }: { kinds: string[]; usage: boolean }) {
  const [kind, setKind] = useState(kinds[0]!);
  return (
    <>
      <Stack direction="row" flexWrap="wrap">
        {kinds.map((k) => (
          <Button
            key={k}
            aria-pressed={kind === k}
            variant={kind === k ? "contained" : "text"}
            sx={{ minHeight: 44 }}
            onClick={() => setKind(k)}
          >
            {k.replaceAll("_", " ")}
          </Button>
        ))}
      </Stack>
      <ResourceList key={kind} kind={kind} usage={usage} />
    </>
  );
}
function ResourceList({ kind, usage }: { kind: string; usage: boolean }) {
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
      {selected && <Detail key={selected} id={selected} epoch={epoch} usage={usage} />}
    </>
  );
}
function Detail({ id, epoch, usage }: { id: string; epoch: number; usage: boolean }) {
  const [facet, setFacet] = useState("");
  const [card, set] = useState<Row>();
  const [detail, show] = useState<{ key: string; data: unknown }>();
  const [error, fail] = useState("");
  useEffect(() => {
    const c = new AbortController();
    void cardQuery<Row & { data?: unknown }>({ ref: id, facet: facet || undefined }, c.signal)
      .then((reply) => {
        if (c.signal.aborted) return;
        if (!reply) throw new Error("Unavailable");
        fail("");
        if (facet) show({ key: facet, data: reply.result.data });
        else set(reply.result);
      })
      .catch((e) => {
        if (!c.signal.aborted) {
          set(undefined);
          show(undefined);
          fail(String(e));
        }
      });
    return () => c.abort();
  }, [id, epoch, facet]);
  if (error) return <Alert severity="warning">{error}</Alert>;
  if (!card) return <span role="status">Loading details…</span>;
  const facets = new Set(Object.keys(card.facets ?? {}));
  if (usage) facets.add("usage");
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
        <Button key={k} onClick={() => setFacet(facet === k ? "" : k)}>
          {k.replaceAll("_", " ")}
        </Button>
      ))}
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
