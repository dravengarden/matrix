import { CloseRounded } from "@mui/icons-material";
import { Box, useMediaQuery } from "@mui/material";
import { useCallback, useEffect, useState } from "react";
import { CardDenied, cardQuery, cardRetryDelay } from "../useCardAccess";
import { Action, LoadingMark, Notice, StatusBadge, Text, useUiTokens } from "../ui/primitives";
import { UI_FONT_FAMILY, UI_RADIUS, UI_TYPE, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";

export type ResourceCardRow = {
  ref: string;
  name: string;
  state: string;
  rev: string;
  view_rev?: string;
  facts?: Record<string, string | number | boolean>;
  links?: string[];
  facets?: Record<string, { rev?: string }>;
};

function DetailBody({
  card,
  facet,
  cursor,
  detail,
  coarse,
  onSelectFacet,
  onResetPage,
  onNextPage,
  onClose,
}: {
  card: ResourceCardRow;
  facet: string;
  cursor: string | undefined;
  detail: { key: string; data: unknown; next?: string | undefined } | undefined;
  coarse: boolean;
  onSelectFacet: (next: string) => void;
  onResetPage: () => void;
  onNextPage: (next: string) => void;
  onClose: () => void;
}) {
  const tokens = useUiTokens();
  const facets = Object.keys(card.facets ?? {});
  const factEntries = Object.entries(card.facts ?? {});
  return (
    <Box
      data-resource-detail
      sx={{
        display: "flex",
        flexDirection: "column",
        gap: uiSize(10),
        p: uiSize(12),
        borderRadius: `${UI_RADIUS.control}px`,
        border: `1px solid ${tokens.border.subtle}`,
        bgcolor: tokens.surface.subtle,
        overflowWrap: "anywhere",
      }}
    >
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: uiSize(8),
        }}
      >
        <Box sx={{ display: "flex", alignItems: "center", gap: uiSize(8), minWidth: 0 }}>
          <Text role="caption" weight={UI_WEIGHT.strong} truncate>
            {card.name}
          </Text>
          <StatusBadge tone="neutral" label={`rev ${card.rev}`} />
        </Box>
        <Action
          variant="ghost"
          iconOnly
          ariaLabel={`Close ${card.name} details`}
          icon={<CloseRounded />}
          onClick={onClose}
        />
      </Box>
      {factEntries.length > 0 && (
        <Box
          sx={{
            display: "grid",
            gridTemplateColumns: `repeat(auto-fill, minmax(min(100%, ${uiSize(196)}), 1fr))`,
            gap: uiSize(6),
          }}
        >
          {factEntries.map(([k, v]) => (
            <Box
              key={k}
              sx={{
                px: uiSize(8),
                py: uiSize(5),
                borderRadius: `${UI_RADIUS.inset}px`,
                bgcolor: tokens.surface.panel,
                border: `1px solid ${tokens.border.subtle}`,
              }}
            >
              <Text role="micro" tone="muted">
                {k.replaceAll("_", " ")} ·{" "}
              </Text>
              <Text role="mono" sx={{ fontSize: UI_TYPE.sm }}>
                {String(v)}
              </Text>
            </Box>
          ))}
        </Box>
      )}
      {card.links && card.links.length > 0 && (
        <Box sx={{ display: "flex", flexWrap: "wrap", gap: uiSize(6) }}>
          {card.links.map((link) => (
            <Text
              key={link}
              role="mono"
              tone="secondary"
              sx={{
                fontSize: UI_TYPE.xs,
                px: uiSize(6),
                py: uiSize(2),
                borderRadius: `${UI_RADIUS.inset}px`,
                bgcolor: tokens.surface.panel,
                border: `1px solid ${tokens.border.subtle}`,
              }}
            >
              {link}
            </Text>
          ))}
        </Box>
      )}
      {facets.length > 0 && (
        <Box sx={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: uiSize(6) }}>
          {facets.map((k) => (
            <Action
              key={k}
              variant="subtle"
              density={coarse ? "touch" : "compact"}
              active={facet === k}
              onClick={() => onSelectFacet(facet === k ? "" : k)}
            >
              {k.replaceAll("_", " ")}
            </Action>
          ))}
          {cursor && (
            <Action variant="ghost" density={coarse ? "touch" : "compact"} onClick={onResetPage}>
              First bindings
            </Action>
          )}
          {detail?.next && (
            <Action
              variant="subtle"
              density={coarse ? "touch" : "compact"}
              onClick={() => onNextPage(detail.next!)}
            >
              Next bindings
            </Action>
          )}
        </Box>
      )}
      {facet && detail?.key === facet && <DetailFacetPayload facet={facet} data={detail.data} />}
    </Box>
  );
}

function DetailFacetPayload({ facet, data }: { facet: string; data: unknown }) {
  const tokens = useUiTokens();
  if ((facet === "usage" || facet === "quota_pools") && data && typeof data === "object") {
    return (
      <Box
        sx={{
          display: "grid",
          gridTemplateColumns: `repeat(auto-fill, minmax(min(100%, ${uiSize(210)}), 1fr))`,
          gap: uiSize(6),
        }}
      >
        {Object.entries(data).map(([key, value]) => (
          <Box
            key={key}
            sx={{
              px: uiSize(8),
              py: uiSize(5),
              borderRadius: `${UI_RADIUS.inset}px`,
              bgcolor: tokens.surface.panel,
              border: `1px solid ${tokens.border.subtle}`,
            }}
          >
            <Text role="micro" tone="muted">
              {key === "ids" ? "Quota Pools" : key} ·{" "}
            </Text>
            <Text role="mono" sx={{ fontSize: UI_TYPE.sm }}>
              {Array.isArray(value) ? value.join(", ") || "None" : String(value)}
            </Text>
          </Box>
        ))}
      </Box>
    );
  }
  return (
    <Box
      component="pre"
      sx={{
        m: 0,
        p: uiSize(8),
        borderRadius: `${UI_RADIUS.inset}px`,
        border: `1px solid ${tokens.border.subtle}`,
        bgcolor: tokens.surface.canvas,
        color: tokens.text.secondary,
        fontFamily: UI_FONT_FAMILY.mono,
        fontSize: UI_TYPE.sm,
        whiteSpace: "pre-wrap",
        maxHeight: uiSize(260),
        overflow: "auto",
      }}
    >
      {JSON.stringify(data, null, 2)}
    </Box>
  );
}

export function ResourceCardDetail({
  id,
  epoch,
  denied,
  onClose,
}: {
  id: string;
  epoch: number;
  denied: () => void;
  onClose: () => void;
}) {
  const tokens = useUiTokens();
  const coarse = useMediaQuery("(pointer: coarse)");
  const [attempt, retry] = useState(0);
  const [facet, setFacet] = useState("");
  const [position, page] = useState<{
    cursor: string;
    facet: string;
    revision: string;
    view: string;
  }>();
  const cursor = position?.cursor;
  const [current, set] = useState<{ row: ResourceCardRow; epoch: number; attempt: number }>();
  const [detail, show] = useState<{ key: string; data: unknown; next?: string | undefined }>();
  const [error, fail] = useState("");
  useEffect(() => {
    const c = new AbortController();
    show(undefined);
    void cardQuery<ResourceCardRow>({ ref: id }, c.signal)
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
  if (error) {
    return (
      <Notice
        tone="warning"
        compact
        action={
          <Action
            variant="subtle"
            density={coarse ? "touch" : "compact"}
            disabled={cardRetryDelay() > 0}
            onClick={refresh}
          >
            Retry
          </Action>
        }
      >
        {error}
      </Notice>
    );
  }
  if (!card) {
    return (
      <Box
        role="status"
        sx={{
          display: "inline-flex",
          alignItems: "center",
          gap: uiSize(6),
          px: uiSize(10),
          py: uiSize(8),
          borderRadius: `${UI_RADIUS.control}px`,
          border: `1px solid ${tokens.border.subtle}`,
          bgcolor: tokens.surface.subtle,
        }}
      >
        <LoadingMark size="xs" decorative />
        <Text role="caption" tone="muted">
          Loading details…
        </Text>
      </Box>
    );
  }
  return (
    <DetailBody
      card={card}
      facet={facet}
      cursor={cursor}
      detail={detail}
      coarse={coarse}
      onSelectFacet={(next) => {
        page(undefined);
        setFacet(next);
      }}
      onResetPage={() => page(undefined)}
      onNextPage={(next) => {
        const revision = card.facets?.[facet]?.rev;
        if (revision && card.view_rev) page({ cursor: next, facet, revision, view: card.view_rev });
      }}
      onClose={onClose}
    />
  );
}
