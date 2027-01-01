import { Box, Button, MenuItem, Select, Stack, Switch, TextField, Typography } from "@mui/material";
import { useEffect, useState } from "react";
import type {
  DocTranslationEffort,
  DocTranslationMode,
  DocTranslationPreferences,
  DocTranslationProvider,
  DocTranslationSpending,
  DocTranslationStats,
} from "../../api/docTranslationApi";
import { newServiceOnly } from "../../auth/probeLater";
import { Choices } from "./Appearance";
import { useDocTranslationSettingsController } from "./useDocTranslationSettings";

const PROVIDERS: readonly { id: DocTranslationProvider; label: string; defaultModel: string }[] = [
  { id: "codex", label: "Codex subscription", defaultModel: "gpt-6-luna" },
  { id: "deepseek", label: "DeepSeek API", defaultModel: "deepseek-chat" },
  { id: "gemini", label: "Gemini API", defaultModel: "gemini-2.5-flash" },
  { id: "openai", label: "OpenAI API", defaultModel: "gpt-4.1-mini" },
  { id: "openai-compatible", label: "OpenAI-compatible", defaultModel: "gpt-4.1-mini" },
];

const MODES: readonly { id: DocTranslationMode; label: string }[] = [
  { id: "en", label: "English" },
  { id: "bilingual", label: "Bilingual" },
  { id: "zh", label: "Chinese" },
];

const EFFORTS: readonly { id: DocTranslationEffort; label: string }[] = [
  { id: "none", label: "None" },
  { id: "low", label: "Low" },
  { id: "medium", label: "Medium" },
];

function TranslationModelRow({
  prefs,
  busy,
  onSave,
}: {
  prefs: DocTranslationPreferences;
  busy: boolean;
  onSave: (changes: Partial<DocTranslationPreferences>) => Promise<void>;
}) {
  const [modelDraft, setModelDraft] = useState(prefs.model);
  const [baseUrlDraft, setBaseUrlDraft] = useState(prefs.base_url ?? "");

  useEffect(() => {
    setModelDraft(prefs.model);
    setBaseUrlDraft(prefs.base_url ?? "");
  }, [prefs.model, prefs.base_url]);

  const commitModel = () => {
    const trimmed = modelDraft.trim();
    if (trimmed && trimmed !== prefs.model) void onSave({ model: trimmed });
  };
  const commitBaseUrl = () => {
    const trimmed = baseUrlDraft.trim();
    const next = trimmed ? trimmed : null;
    if (next !== prefs.base_url) void onSave({ base_url: next });
  };

  return (
    <Stack spacing={1.5}>
      <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={2}>
        <Box>
          <Typography variant="body2" fontWeight={650}>
            Model
          </Typography>
          <Typography variant="caption" color="text.secondary">
            Default for Codex subscription is gpt-6-luna
          </Typography>
        </Box>
        <TextField
          size="small"
          value={modelDraft}
          disabled={busy}
          onChange={(event) => setModelDraft(event.target.value)}
          onBlur={commitModel}
          onKeyDown={(event) => {
            if (event.key === "Enter") commitModel();
          }}
          sx={{ width: 200 }}
        />
      </Stack>
      {prefs.provider === "openai-compatible" && (
        <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={2}>
          <Box>
            <Typography variant="body2" fontWeight={650}>
              Base URL
            </Typography>
            <Typography variant="caption" color="text.secondary">
              OpenAI-compatible endpoint URL
            </Typography>
          </Box>
          <TextField
            size="small"
            value={baseUrlDraft}
            placeholder="https://api.example.com/v1"
            disabled={busy}
            onChange={(event) => setBaseUrlDraft(event.target.value)}
            onBlur={commitBaseUrl}
            onKeyDown={(event) => {
              if (event.key === "Enter") commitBaseUrl();
            }}
            sx={{ width: 240 }}
          />
        </Stack>
      )}
    </Stack>
  );
}

const DEFAULT_CHOICE = "";

/** The Codex route's named account and Machine. */
export function CodexTranslationRows({
  prefs,
  stats,
  busy,
  onSave,
}: {
  prefs: DocTranslationPreferences;
  stats: DocTranslationStats | null;
  busy: boolean;
  onSave: (changes: Partial<DocTranslationPreferences>) => Promise<void>;
}) {
  const accounts = stats?.choices?.accounts ?? [];
  const machines = stats?.choices?.machines ?? [];
  const defaultLabel = stats?.choices?.default_account_label;
  const accountValue = prefs.account_id ?? DEFAULT_CHOICE;
  const machineValue = prefs.machine_id ?? DEFAULT_CHOICE;
  const lastMachine = stats?.last_machine_id;
  return (
    <Stack spacing={1.5} data-doc-translation-codex>
      <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={2}>
        <Box>
          <Typography variant="body2" fontWeight={650}>
            Account
          </Typography>
          <Typography variant="caption" color="text.secondary">
            The named Codex account translation uses; one sign-in serves every Machine
          </Typography>
        </Box>
        <Select
          size="small"
          value={accountValue}
          displayEmpty
          disabled={busy}
          inputProps={{ "aria-label": "Translation account" }}
          onChange={(event) =>
            void onSave({
              account_id: event.target.value === DEFAULT_CHOICE ? null : event.target.value,
            })
          }
          sx={{ minWidth: 200 }}
        >
          <MenuItem value={DEFAULT_CHOICE}>
            {defaultLabel ? `Default (${defaultLabel})` : "Default (none set)"}
          </MenuItem>
          {accounts.map((account) => (
            <MenuItem key={account.id} value={account.id} disabled={!account.available}>
              {account.label}
            </MenuItem>
          ))}
          {prefs.account_id && !accounts.some((account) => account.id === prefs.account_id) && (
            <MenuItem value={prefs.account_id} disabled>
              Removed account
            </MenuItem>
          )}
        </Select>
      </Stack>
      <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={2}>
        <Box>
          <Typography variant="body2" fontWeight={650}>
            Machine
          </Typography>
          <Typography variant="caption" color="text.secondary">
            {lastMachine
              ? `Where translation runs · last batch on ${lastMachine}`
              : "Where translation runs; a chosen Machine never fails over"}
          </Typography>
        </Box>
        <Select
          size="small"
          value={machineValue}
          displayEmpty
          disabled={busy}
          inputProps={{ "aria-label": "Translation Machine" }}
          onChange={(event) =>
            void onSave({
              machine_id: event.target.value === DEFAULT_CHOICE ? null : event.target.value,
            })
          }
          sx={{ minWidth: 200 }}
        >
          <MenuItem value={DEFAULT_CHOICE}>Automatic</MenuItem>
          {machines.map((machine) => (
            <MenuItem key={machine.id} value={machine.id}>
              {machine.connected ? machine.name : `${machine.name} (offline)`}
            </MenuItem>
          ))}
          {prefs.machine_id && !machines.some((machine) => machine.id === prefs.machine_id) && (
            <MenuItem value={prefs.machine_id} disabled>
              Removed Machine
            </MenuItem>
          )}
        </Select>
      </Stack>
    </Stack>
  );
}

const usd = (micros: number) => `$${(micros / 1e6).toFixed(2)}`;

/** What everybody's translations on this service cost, against its limits. */
export function spendingText(spending: DocTranslationSpending | null): string {
  if (!spending) return "The spending cannot be read right now";
  const { day_micros, day_limit_micros, month_micros, month_limit_micros } = spending;
  return [
    `${usd(day_micros)} of ${usd(day_limit_micros)} today`,
    `${usd(month_micros)} of ${usd(month_limit_micros)} this month`,
    spending.model_name,
    ...(spending.stopped ? [`paused: ${spending.stopped}`] : []),
  ].join(" · ");
}

function BudgetRow({ spending }: { spending: DocTranslationSpending | null }) {
  return (
    <Box data-doc-translation-budget>
      <Typography variant="body2" fontWeight={650}>
        Budget
      </Typography>
      <Typography variant="caption" color="text.secondary">
        {spendingText(spending)}
      </Typography>
    </Box>
  );
}

export function DocTranslationSettingsContent(): React.JSX.Element {
  const { prefs, stats, busy, error, patch, clearCache } = useDocTranslationSettingsController();

  if (!prefs) {
    return (
      <Typography variant="caption" color={error ? "error" : "text.secondary"}>
        {error ?? "Loading document translation settings…"}
      </Typography>
    );
  }

  const fixed = newServiceOnly();
  const cachedRows = stats?.stats?.total_rows ?? 0;
  const cachedKb = Math.round(((stats?.stats?.total_bytes ?? 0) / 1024) * 10) / 10;

  return (
    <Stack spacing={2}>
      <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={2}>
        <Box>
          <Typography variant="body2" fontWeight={650}>
            Enable bilingual reading
          </Typography>
          <Typography variant="caption" color="text.secondary">
            {fixed
              ? `Documents read in Chinese are sent to ${stats?.destination ?? "the translator of this service"}. Translations are kept on this server, and the original stays unchanged.`
              : "English Markdown in Git stays canonical. Translations live only in Controller cache."}
          </Typography>
        </Box>
        <Switch
          checked={prefs.enabled}
          disabled={busy}
          onChange={(_, checked) => void patch({ enabled: checked })}
          slotProps={{ input: { "aria-label": "Enable bilingual reading" } }}
        />
      </Stack>

      <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={2}>
        <Box>
          <Typography variant="body2" fontWeight={650}>
            Default reading mode
          </Typography>
          <Typography variant="caption" color="text.secondary">
            Switch anytime in Spec Review with t / T
          </Typography>
        </Box>
        <Choices
          values={MODES.map((m) => m.id)}
          value={prefs.default_mode}
          change={(next) => void patch({ default_mode: next })}
          label={(id) => MODES.find((m) => m.id === id)!.label}
        />
      </Stack>

      {!fixed && (
        <>
          <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={2}>
            <Box>
              <Typography variant="body2" fontWeight={650}>
                Provider
              </Typography>
              <Typography variant="caption" color="text.secondary">
                Codex runs on a Machine with a named account and never refreshes its sign-in
              </Typography>
            </Box>
            <Select
              size="small"
              value={prefs.provider}
              disabled={busy}
              onChange={(event) => {
                const nextProvider = event.target.value as DocTranslationProvider;
                const entry = PROVIDERS.find((p) => p.id === nextProvider);
                void patch({
                  provider: nextProvider,
                  ...(entry ? { model: entry.defaultModel } : {}),
                  ...(nextProvider === "codex" && prefs.reasoning_effort === "none"
                    ? { reasoning_effort: "low" }
                    : {}),
                });
              }}
              sx={{ minWidth: 180 }}
            >
              {PROVIDERS.map((item) => (
                <MenuItem key={item.id} value={item.id}>
                  {item.label}
                </MenuItem>
              ))}
            </Select>
          </Stack>

          {prefs.provider === "codex" && (
            <CodexTranslationRows prefs={prefs} stats={stats} busy={busy} onSave={patch} />
          )}

          <TranslationModelRow prefs={prefs} busy={busy} onSave={patch} />
        </>
      )}

      {fixed ? (
        <BudgetRow spending={stats?.spending ?? null} />
      ) : (
        <>
          <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={2}>
            <Box>
              <Typography variant="body2" fontWeight={650}>
                Reasoning effort
              </Typography>
              <Typography variant="caption" color="text.secondary">
                Codex subscription normalizes None to Low
              </Typography>
            </Box>
            <Choices
              values={EFFORTS.map((e) => e.id)}
              value={prefs.reasoning_effort}
              change={(next) => void patch({ reasoning_effort: next })}
              label={(id) => EFFORTS.find((e) => e.id === id)!.label}
            />
          </Stack>

          <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={2}>
            <Box>
              <Typography variant="body2" fontWeight={650}>
                Cache & daily budget
              </Typography>
              <Typography variant="caption" color="text.secondary">
                {stats
                  ? `${cachedRows} cached blocks (${cachedKb} KiB) · ${stats.daily_tokens_used.toLocaleString()} / ${stats.daily_token_budget.toLocaleString()} tokens today · ${stats.provider_model}`
                  : "Stats unavailable"}
              </Typography>
            </Box>
            <Button
              size="small"
              variant="outlined"
              disabled={busy || cachedRows === 0}
              onClick={() => void clearCache()}
            >
              Clear cache
            </Button>
          </Stack>
        </>
      )}

      {error && (
        <Typography variant="caption" color="error">
          {error === "step_up_required" ? "Sign in again to confirm translation settings." : error}
        </Typography>
      )}
    </Stack>
  );
}
