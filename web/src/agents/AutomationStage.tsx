import { newServiceOnly } from "../auth/probeLater";
import { Alert, Button, Stack, TextField, Typography } from "@mui/material";
import { useState } from "react";
import type { Agent } from "../api/agents";
import { newUuid } from "../uuid";
import { AgentPicker } from "./AgentPicker";
import { agentsApi, selectable } from "./useAgents";

export function AutomationStage({ agents }: { agents: Agent[] }) {
  const available = agents.filter((agent) =>
    ["claude-code.anthropic", "codex.openai"].includes(agent.backend),
  );
  const [slug, setSlug] = useState("");
  const [files, setFiles] = useState<File[]>([]);
  const [id, setId] = useState("");
  const [operation, setOperation] = useState(newUuid);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [review, setReview] = useState("");
  const [error, setError] = useState("");
  function changed() {
    setOperation(newUuid());
    setMessage("");
    setReview("");
    setError("");
  }
  async function stage() {
    setBusy(true);
    setError("");
    try {
      if (files.reduce((total, file) => total + file.size, 0) > 1024 * 1024)
        throw new Error("The automation folder exceeds the 1 MiB staging limit.");
      const bundle: Record<string, string> = Object.create(null);
      for (const file of files) {
        const name = file.webkitRelativePath.replace(/^[^/]+\//, "") || file.name;
        bundle[name] = await file.text();
      }
      if (!Object.hasOwn(bundle, "automation.jsonc"))
        throw new Error("Choose the folder containing automation.jsonc.");
      const receipt = await agentsApi.stage(slug.trim(), {
        files: bundle,
        agent_id: id,
        operation_id: operation,
      });
      const path = `/?automation=${encodeURIComponent(slug.trim())}&approval_intent=approve-${receipt.revision_seq}`;
      if (newServiceOnly() && receipt.approval_url === path) setReview(path);
      setMessage(`Revision ${receipt.revision_seq} staged for approval.`);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }
  return (
    <details>
      <summary>Stage automation</summary>
      <Stack spacing={1.5} sx={{ pt: 2 }}>
        <TextField
          size="small"
          label="Automation ID or slug"
          value={slug}
          disabled={busy}
          onChange={(e) => {
            changed();
            setSlug(e.target.value);
          }}
        />
        <AgentPicker
          agents={available}
          value={id}
          onChange={(next) => {
            changed();
            setId(next);
          }}
          disabled={busy}
        />
        <Typography variant="body2">
          {available.find((agent) => agent.id === id)?.automation_model_note ??
            "Automations use the runtime default model"}
          . Choose an enrolled project workspace.
        </Typography>
        <Typography variant="body2">
          Choose a dedicated automation folder. Staging uploads every file in it for review.
        </Typography>
        <input
          type="file"
          aria-label="Automation folder"
          multiple
          {...{ webkitdirectory: "" }}
          disabled={busy}
          onChange={(e) => {
            changed();
            setFiles(Array.from(e.target.files ?? []));
          }}
        />
        {files.length > 0 && (
          <Typography variant="caption" sx={{ overflowWrap: "anywhere" }}>
            {files.map((f) => f.webkitRelativePath || f.name).join(", ")}
          </Typography>
        )}
        {message && <Alert severity="success">{message}</Alert>}
        {review && <Button href={review}>Review staged revision</Button>}
        {error && <Alert severity="error">{error}</Alert>}
        <Button
          variant="outlined"
          disabled={
            busy ||
            Boolean(message) ||
            !files.length ||
            !available.some((a) => a.id === id && selectable(a)) ||
            !/^[-a-zA-Z0-9_]+$/.test(slug.trim())
          }
          onClick={() => void stage()}
        >
          Stage for approval
        </Button>
      </Stack>
    </details>
  );
}
