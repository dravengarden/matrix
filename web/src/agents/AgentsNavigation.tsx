import { ServiceGate } from "../service/ServiceGate";
import { heldMark, heldReason } from "../service/serviceFunctions";
import { useState, lazy, Suspense } from "react";
import { Button, Alert, Stack } from "@mui/material";
import { SmartToyOutlined } from "@mui/icons-material";
import { ChromeAction } from "../ui";
import { agentsApi, useAgents, useSessionAgent } from "./useAgents";
import type { SessionMeta } from "../protocol";
import { requestNewFrom } from "../sessionSettingsOpen";
const AgentsPage = lazy(() => import("./AgentsPage"));

export function useAgentsPage() {
  const { agents } = useAgents();
  const [open, setOpen] = useState(false);
  const held = heldReason("settings.agents");
  return {
    held,
    show: agents || held ? () => setOpen(!held) : undefined,
    page: open && agents && (
      <Suspense fallback={<span>Loading…</span>}>
        <AgentsPage agents={agents} onClose={() => setOpen(false)} />
      </Suspense>
    ),
  };
}
export function AgentsNavigation({ compact = false }: { compact?: boolean }) {
  const { show, page, held } = useAgentsPage();
  if (!show) return null;
  return (
    <>
      {compact ? (
        <ServiceGate fn="settings.agents">
          <ChromeAction label="Agents" icon={<SmartToyOutlined />} onClick={show} />
        </ServiceGate>
      ) : (
        <Button size="small" {...heldMark(held)} onClick={show}>
          Agents
        </Button>
      )}
      {page}
    </>
  );
}

export function AgentChangeNotice({ session }: { session: SessionMeta }) {
  const { agents } = useAgents(!session.system, true);
  const binding = useSessionAgent(session, agents);
  const [state, setState] = useState<"idle" | "pending" | "saved">("idle");
  const [error, setError] = useState("");
  const id = binding?.agent_id;
  if (!binding?.agent_changed || !agents || !id) return null;
  async function switchNext(agentId: string) {
    setState("pending");
    setError("");
    try {
      await agentsApi.switchNext(session.id, agentId);
      setState("saved");
    } catch (cause) {
      setState("idle");
      setError(String(cause));
    }
  }
  return (
    <Alert severity="info">
      <strong>Agent changed</strong>
      {state === "saved" ? (
        " · Switch scheduled"
      ) : (
        <Stack direction="row" flexWrap="wrap">
          {binding.agent_switch_admissible === true && (
            <Button size="small" disabled={state === "pending"} onClick={() => void switchNext(id)}>
              Switch at next turn
            </Button>
          )}
          <Button
            size="small"
            disabled={state === "pending"}
            onClick={() => requestNewFrom(session.id)}
          >
            Continue in a new session
          </Button>
        </Stack>
      )}
      {error && <span role="alert">{error}</span>}
    </Alert>
  );
}
