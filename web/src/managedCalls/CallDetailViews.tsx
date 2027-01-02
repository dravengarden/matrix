import { uiSize } from "../ui/tokens/designTokens";
import { InfoOutlined, OpenInNew, ScheduleOutlined, StopCircleOutlined } from "@mui/icons-material";
import {
  Box,
  Button,
  ButtonBase,
  Chip,
  CircularProgress,
  Divider,
  Stack,
  Typography,
} from "@mui/material";
import { useState } from "react";
import { CallTranscript } from "../CallTranscript";
import { DetailRow } from "../components/InfoRow";
import {
  callActive,
  callAgeLabel,
  callConversationId,
  callExecutionParameters,
  callModelLabel,
  callStateLabel,
  callTimesTitle,
  callTitle,
  callTone,
  callUsageRows,
  cancelCall,
  elapsedLabel,
  machineName,
  type ManagedCallDetail,
  type ManagedCallSummary,
  providerLabel,
  reviewFindings,
  reviewSummary,
  reviewVerdict,
  shortRevision,
  startedLabel,
  useCallClock,
  useManagedCall,
} from "../managedCalls";
import { Markdown } from "../Markdown";
import { ProviderIcon } from "../ProviderIcon";
import { ConfirmSheet } from "../Sheet";
import { desktopSize } from "../surface/desktopSize";
import { MicroBadge, StatusGlyph, type GlyphStatus } from "../ui";
import {
  CallAccountBadge,
  CallAccountDetails,
  CallBadge,
  displayTitle,
  placementLabel,
  StateChip,
  VerdictChip,
} from "./CallBadges";

/** The floating mobile footer island the newest message passes under. */
const MOBILE_FOOTER_CLEARANCE =
  "var(--matrix-sheet-dock-clearance, var(--cowboy-sheet-dock-clearance, calc(76px + env(safe-area-inset-bottom, 0px))))";

export function ResultSection({
  detail,
  touch,
}: {
  detail: ManagedCallDetail;
  touch: boolean;
}): React.JSX.Element {
  const result = detail.result;
  if (!result) {
    return (
      <Typography variant="body2" color="text.secondary">
        {callActive(detail.state)
          ? "The child is still working. The result appears here when its turn ends."
          : "No result was captured."}
      </Typography>
    );
  }
  const structured = result.structured ?? null;
  const findings = reviewFindings(structured);
  const verdict = reviewVerdict(structured);
  const summary = reviewSummary(structured);
  if (findings !== null || verdict !== null) {
    return (
      <Stack spacing={1}>
        <Stack direction="row" spacing={1} alignItems="center">
          <Typography variant="overline">Review result</Typography>
          <VerdictChip verdict={verdict} findings={findings?.length} desktop={!touch} />
        </Stack>
        {summary && <Typography variant="body2">{summary}</Typography>}
        {(findings ?? []).map((finding, index) => (
          <Box
            key={index}
            sx={{ border: 1, borderColor: "divider", borderRadius: 1, p: 1 }}
          >
            <Stack direction="row" spacing={1} alignItems="center" sx={{ mb: 0.5 }}>
              {finding.severity && (
                <Chip
                  size="small"
                  label={finding.severity}
                  color={
                    finding.severity === "critical" || finding.severity === "high"
                      ? "error"
                      : finding.severity === "medium"
                        ? "warning"
                        : "default"
                  }
                  sx={{ height: uiSize(20), textTransform: "capitalize" }}
                />
              )}
              <Typography variant="body2" sx={{ fontWeight: 600, minWidth: 0 }}>
                {finding.title}
              </Typography>
            </Stack>
            {finding.location && (
              <Typography
                variant="caption"
                color="text.secondary"
                sx={{ fontFamily: "monospace", overflowWrap: "anywhere" }}
              >
                {finding.location}
              </Typography>
            )}
            {finding.body && <Markdown text={finding.body} touchWrap={touch} />}
          </Box>
        ))}
        <Typography variant="caption" color="text.secondary">
          Accepting, fixing or dismissing these findings is recorded by the
          calling workflow, not by Matrix.
        </Typography>
      </Stack>
    );
  }
  if (structured !== null) {
    return (
      <Markdown
        text={"```json\n" + JSON.stringify(structured, null, 2) + "\n```"}
        touchWrap={touch}
      />
    );
  }
  return <Markdown text={result.text ?? ""} touchWrap={touch} />;
}

/** Structured execution metadata rows for a managed call. */
export function CallExecutionMetadata({
  call,
  detail,
}: {
  call: ManagedCallSummary;
  detail: ManagedCallDetail | null;
}): React.JSX.Element {
  const labels = Object.entries(call.labels);
  const reusedFrom = call.reused_from ?? detail?.result?.reused_from?.call_id;
  return (
    <Stack spacing={0.5}>
      <CallAccountDetails call={detail ?? call} />
      {reusedFrom && <DetailRow label="Reused result" value={reusedFrom} mono />}
      {callUsageRows(detail?.result?.usage ?? call.usage, reusedFrom).map((row) => (
        <DetailRow key={row.label} label={row.label} value={row.value} />
      ))}
      <DetailRow label="Model / effort" value={callModelLabel(call)} />
      <DetailRow label="Selected preset" value={call.preset ?? "Provider default"} />
      <DetailRow
        label="Selection"
        value={call.labels["selection_reason"] ?? call.selection ?? "Not recorded"}
      />
      <DetailRow
        label="Status"
        value={
          call.cancel_requested && callActive(call.state)
            ? "Stop requested; waiting for the child to confirm"
            : callStateLabel(call)
        }
      />
      {call.waiting && (
        <DetailRow
          label="Waiting"
          value={`${elapsedLabel(call.waiting.since_ms, Date.now())} · ${call.waiting.reason}`}
        />
      )}
      {call.error && (
        <DetailRow
          label="Cause"
          value={
            call.error.detail
              ? `${call.error.code}: ${call.error.detail}`
              : call.error.code
          }
        />
      )}
      <DetailRow label="AI runtime" value={machineName(call.runtime_machine_id)} />
      <DetailRow label="Runs on" value={machineName(call.placement.machine_id)} />
      <DetailRow label="Input snapshot" value={shortRevision(call.input_revision)} mono />
      {call.labels["review_base"] && (
        <DetailRow label="Review base" value={call.labels["review_base"]} mono />
      )}
      {detail?.result?.review_input?.root && (
        <DetailRow
          label="Review repository"
          value={detail.result.review_input.root}
          mono
        />
      )}
      <DetailRow label="Created" value={new Date(call.created_at_ms).toLocaleString()} />
      <DetailRow
        label="Started"
        value={
          call.started_at_ms == null
            ? "Not recorded"
            : new Date(call.started_at_ms).toLocaleString()
        }
      />
      <DetailRow
        label="Finished"
        value={
          call.finished_at_ms == null
            ? callActive(call.state)
              ? "In progress"
              : "Not recorded"
            : new Date(call.finished_at_ms).toLocaleString()
        }
      />
      <DetailRow
        label="Elapsed"
        value={
          call.started_at_ms == null
            ? "Not recorded"
            : elapsedLabel(
                call.started_at_ms,
                call.finished_at_ms ??
                  (callActive(call.state) ? Date.now() : call.updated_at_ms),
              )
        }
      />
      <DetailRow
        label="Browser time zone"
        value={Intl.DateTimeFormat().resolvedOptions().timeZone}
      />
      <DetailRow label="Updated" value={new Date(call.updated_at_ms).toLocaleString()} />
      {labels.length > 0 && (
        <DetailRow
          label="Labels"
          value={labels.map(([key, value]) => `${key}: ${value}`).join(" · ")}
        />
      )}
      <DetailRow label="Call" value={call.call_id} mono />
      <DetailRow label="Request" value={call.request_id} mono />
    </Stack>
  );
}

/** The desktop lifecycle occupies one fixed glyph slot, independently of
 * outcome data. The accessible name retains the precise call state. */
function CallLifecycleGlyph({ call }: { call: ManagedCallSummary }) {
  const label = callStateLabel(call);
  const status: GlyphStatus =
    call.state === "completed"
      ? "done"
      : call.state === "failed"
        ? "failed"
        : call.state === "cancelled" || call.state === "waiting_input"
          ? "interrupted"
          : call.state === "queued" && !call.cancel_requested
            ? "waiting"
            : "running";
  return <StatusGlyph status={status} label={label} />;
}

export function CallDetailView({
  parent,
  call,
  desktop,
  onOpenChild,
  prefetched,
  hideStop = false,
}: {
  parent: string;
  call: ManagedCallSummary;
  desktop: boolean;
  onOpenChild?: ((child: string) => void) | undefined;
  prefetched?: { detail: ManagedCallDetail | null; error: string | null } | undefined;
  hideStop?: boolean | undefined;
}): React.JSX.Element {
  const fetched = useManagedCall(
    prefetched ? null : parent,
    prefetched ? null : call.call_id,
    call.updated_at_ms,
  );
  const { detail, error } = prefetched ?? fetched;
  const [confirmStop, setConfirmStop] = useState(false);
  const [stopError, setStopError] = useState<string | null>(null);
  const stoppable = !hideStop && callActive(call.state) && !call.cancel_requested;
  return (
    <Stack spacing={1.25} sx={{ minWidth: 0 }}>
      <Stack direction="row" spacing={1} alignItems="center" data-call-detail-header>
        <ProviderIcon provider={call.provider} sx={{ fontSize: "1.375rem" }} />
        <Box sx={{ flex: 1, minWidth: 0 }}>
          <Typography variant="subtitle2" noWrap sx={{ textTransform: "capitalize" }}>
            {callTitle(call)}
          </Typography>
          <Typography variant="caption" color="text.secondary" noWrap component="div">
            {providerLabel(call.provider)} {call.provider_version ?? ""} · read-only{" "}
            {call.purpose}
          </Typography>
        </Box>
        {desktop ? <CallLifecycleGlyph call={call} /> : <StateChip call={call} />}
      </Stack>
      <Stack direction="row" spacing={1} flexWrap="wrap" useFlexGap>
        {onOpenChild && (
          <Button
            size="small"
            variant="outlined"
            startIcon={<OpenInNew fontSize="small" />}
            onClick={(): void => onOpenChild(callConversationId(call))}
            sx={{ minHeight: desktop ? 32 : 44 }}
          >
            Open as session
          </Button>
        )}
        {stoppable && (
          <Button
            size="small"
            color="error"
            variant="outlined"
            startIcon={<StopCircleOutlined fontSize="small" />}
            onClick={(): void => setConfirmStop(true)}
            sx={{ minHeight: desktop ? 32 : 44 }}
          >
            Stop call
          </Button>
        )}
      </Stack>
      {stopError && (
        <Typography variant="caption" color="error">
          {stopError}
        </Typography>
      )}
      <Divider />
      <Typography variant="overline">Execution</Typography>
      <CallExecutionMetadata call={call} detail={detail} />
      <Divider />
      {error && !detail && (
        <Typography variant="caption" color="error">
          {error}
        </Typography>
      )}
      {detail ? (
        <ResultSection detail={detail} touch={!desktop} />
      ) : (
        !error && <CircularProgress size="1rem" />
      )}
      <ConfirmSheet
        open={confirmStop}
        onClose={(): void => setConfirmStop(false)}
        title="Stop this call?"
        confirm={{
          label: "Stop call",
          cancelLabel: "Keep running",
          color: "error",
          onConfirm: (): void => {
            setConfirmStop(false);
            void cancelCall(parent, call.call_id).catch((reason: unknown) => {
              setStopError(
                reason instanceof Error ? reason.message : "Stop was not recorded",
              );
            });
          },
        }}
      >
        <Typography variant="body2">
          Matrix asks the child to stop its current turn. If the child finishes
          first, its real result is kept.
        </Typography>
      </ConfirmSheet>
    </Stack>
  );
}

/** A compact phone header: title above status, placement, time and recorded configuration.
 * It replaces the sheet's grab handle. */
export function CallHeader({ call }: { call: ManagedCallSummary }): React.JSX.Element {
  const now = useCallClock();
  const end = callActive(call.state)
    ? now
    : (call.finished_at_ms ?? call.updated_at_ms);
  const parameters = callExecutionParameters(call).filter(
    ({ label, value }) =>
      value !== "Not recorded" && !(label === "Preset" && call.configuration?.model),
  );
  const configuration = parameters.map(({ value }) => value).join(" · ");
  const tone = callTone(call.state);
  const attention =
    call.verdict !== undefined &&
    call.verdict !== null &&
    call.verdict !== "approve";
  const outcome =
    call.finding_count !== undefined && call.verdict
      ? `${call.finding_count} finding${call.finding_count === 1 ? "" : "s"}`
      : call.verdict
        ? call.verdict.replace(/-/g, " ")
        : null;
  return (
    <Box
      data-call-header={call.call_id}
      sx={{
        display: "flex",
        flexDirection: "column",
        gap: 0.25,
        minWidth: 0,
        pl: 2,
        pr: "max(env(safe-area-inset-right), 16px)",
        py: 0.75,
        borderBottom: 1,
        borderColor: "divider",
        typography: "caption",
        lineHeight: 1.4,
        color: "text.secondary",
      }}
    >
      <Box sx={{ display: "flex", alignItems: "center", gap: 0.75, minWidth: 0 }}>
        <ProviderIcon provider={call.provider} sx={{ fontSize: "1rem", flexShrink: 0 }} />
        <Box
          component="span"
          role="heading"
          aria-level={2}
          sx={{
            fontSize: "0.8125rem",
            fontWeight: 700,
            color: "text.primary",
            whiteSpace: "nowrap",
            overflow: "hidden",
            textOverflow: "ellipsis",
            minWidth: 0,
            flexShrink: 1,
          }}
        >
          {displayTitle(call)}
        </Box>
      </Box>
      <Box
        data-call-header-metadata
        sx={{
          display: "flex",
          alignItems: "center",
          flexWrap: "nowrap",
          columnGap: 0.75,
          rowGap: 0.5,
          minWidth: 0,
          overflowX: "auto",
          scrollbarWidth: "none",
          "& > *": { flexShrink: 0 },
        }}
      >
        <CallAccountBadge call={call} />
        {(call.state !== "completed" || !outcome) && (
          <CallBadge
            label={callStateLabel(call)}
            color={
              tone === "success"
                ? "success"
                : tone === "error"
                  ? "error"
                  : tone === "active"
                    ? "primary"
                    : "default"
            }
          />
        )}
        {outcome && (
          <CallBadge label={outcome} color={attention ? "warning" : "success"} />
        )}
        {configuration && (
          <Box
            component="span"
            data-call-header-configuration
            title={parameters.map(({ label, value }) => `${label}: ${value}`).join(" · ")}
            sx={{ display: "inline-flex", whiteSpace: "nowrap" }}
          >
            <CallBadge label={configuration} color="default" />
          </Box>
        )}
        <Box
          component="span"
          data-call-header-placement
          sx={{ display: "inline-flex", whiteSpace: "nowrap" }}
          title={placementLabel(call)}
        >
          <CallBadge label={placementLabel(call)} color="default" />
        </Box>
        <Box
          component="time"
          dateTime={new Date(call.started_at_ms ?? call.created_at_ms).toISOString()}
          data-call-header-age
          title={callTimesTitle(call)}
          sx={{ flexShrink: 0, whiteSpace: "nowrap", fontVariantNumeric: "tabular-nums" }}
        >
          {elapsedLabel(call.created_at_ms, end)} ·{" "}
          {callAgeLabel(call.started_at_ms ?? call.created_at_ms, now)}
        </Box>
      </Box>
    </Box>
  );
}

function DesktopCallConversationHeader({
  call,
  detailsOpen,
  onDetails,
}: {
  call: ManagedCallSummary;
  detailsOpen?: boolean | undefined;
  onDetails?: (() => void) | undefined;
}) {
  const now = useCallClock();
  const end = callActive(call.state) ? now : (call.finished_at_ms ?? call.updated_at_ms);
  const verdict =
    call.verdict || call.finding_count !== undefined ? (
      <VerdictChip verdict={call.verdict ?? null} findings={call.finding_count} desktop />
    ) : null;
  return (
    <Stack
      direction="row"
      alignItems="center"
      spacing={1}
      data-call-conversation-header
      sx={{
        px: 2,
        py: 1,
        borderBottom: 1,
        borderColor: "divider",
        minWidth: 0,
        // Verdict data may arrive on completion, but the header must not resize.
        minHeight: desktopSize(26),
        boxSizing: "content-box",
        flexShrink: 0,
      }}
    >
      <CallLifecycleGlyph call={call} />
      <CallAccountBadge call={call} />
      <ProviderIcon
        provider={call.provider}
        sx={{ fontSize: "1rem", flexShrink: 0 }}
      />
      <MicroBadge
        id="call-elapsed"
        label="Elapsed time"
        count={elapsedLabel(call.created_at_ms, end)}
        icon={<ScheduleOutlined />}
        hint={callTimesTitle(call)}
      />
      <Typography
        variant="caption"
        color="text.secondary"
        noWrap
        sx={{ flex: 1, minWidth: 0 }}
        title={callTimesTitle(call)}
      >
        {providerLabel(call.provider)} {call.provider_version ?? ""} ·{" "}
        {placementLabel(call)} · {startedLabel(call.created_at_ms)}
      </Typography>
      {verdict &&
        (onDetails ? (
          <ButtonBase
            aria-label="Open review result"
            onClick={onDetails}
            sx={{ borderRadius: 999, minWidth: 0, flexShrink: 0 }}
          >
            {verdict}
          </ButtonBase>
        ) : (
          verdict
        ))}
      {onDetails && (
        <Button
          size="small"
          variant={detailsOpen ? "contained" : "outlined"}
          disableElevation
          startIcon={<InfoOutlined fontSize="small" />}
          onClick={onDetails}
          aria-pressed={detailsOpen}
          sx={{
            minHeight: desktopSize(26),
            py: 0.25,
            px: 1,
            textTransform: "none",
            fontSize: "0.75rem",
            lineHeight: 1.2,
            flexShrink: 0,
          }}
        >
          Details
        </Button>
      )}
    </Stack>
  );
}

/** Level 2: the child's own conversation, headed by the call's state; its
 * details are one step further. */
export function CallConversation({
  call,
  desktop,
  detailsOpen,
  onDetails,
}: {
  call: ManagedCallSummary;
  desktop: boolean;
  detailsOpen?: boolean;
  onDetails?: (() => void) | undefined;
}): React.JSX.Element {
  return (
    <Box
      data-call-conversation={call.call_id}
      sx={{
        flex: 1,
        minWidth: 0,
        minHeight: 0,
        display: "flex",
        flexDirection: "column",
      }}
    >
      {desktop && (
        <DesktopCallConversationHeader call={call} detailsOpen={detailsOpen} onDetails={onDetails} />
      )}
      {call.error && (
        <Typography
          role="alert"
          variant="body2"
          color="error"
          sx={{ p: 2, overflowWrap: "anywhere" }}
        >
          {call.error.code}
          {call.error.detail ? `: ${call.error.detail}` : ""}
        </Typography>
      )}
      {callActive(call.state) || call.input_revision !== null ? (
        <CallTranscript
          sessionId={callConversationId(call)}
          provider={call.provider}
          settled={!callActive(call.state)}
          bottomInset={desktop ? "0px" : MOBILE_FOOTER_CLEARANCE}
          desktop={desktop}
        />
      ) : (
        <Typography variant="body2" color="text.secondary" sx={{ p: 2 }}>
          The call ended before its input snapshot was ready. No conversation
          was started for this call.
        </Typography>
      )}
    </Box>
  );
}
