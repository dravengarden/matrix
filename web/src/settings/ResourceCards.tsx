import { newServiceOnly } from "../service/serviceFunctions";
import { ChevronRightRounded, LockOutlined, SmartToyOutlined } from "@mui/icons-material";
import { Box, ButtonBase, Tooltip, useMediaQuery } from "@mui/material";
import { createContext, lazy, Suspense, useCallback, useContext, useEffect, useState } from "react";
import { cardQuery, type useCardAccess } from "../useCardAccess";
import { IdentityChoices } from "../IdentityChoices";
import { useAboutPreferences } from "../aboutPreferences";
import { useAgents } from "../agents/useAgents";
const AgentsPage = lazy(() => import("../agents/AgentsPage"));
import {
  SettingsRowLabel,
  SettingsSearchScope,
  settingsRowFocusSx,
  useSettingsRowVisible,
} from "./DesktopSettingsPrimitives";
import { matchingSettingsRows } from "./v4/settingsSearch";
import { resources, resourceRows } from "./resourceSections";
import { ResourceCardDetail, type ResourceCardRow } from "./ResourceCardDetail";
import {
  Action,
  Keycap,
  LoadingMark,
  Notice,
  OpensChevron,
  StatusGlyph,
  Text,
  useUiTokens,
  type GlyphStatus,
} from "../ui/primitives";
import {
  UI_CHIP_LABEL,
  UI_FONT_FAMILY,
  UI_ICON,
  UI_RADIUS,
  UI_TOUCH_TARGET,
  UI_WEIGHT,
  uiSize,
} from "../ui/tokens/designTokens";

export { resources } from "./resourceSections";
export const CardAccess = createContext<ReturnType<typeof useCardAccess>>(undefined);

type Page = { items: ResourceCardRow[]; next?: string };

function formatKindLabel(kind: string): string {
  return kind
    .replaceAll("_", " ")
    .split(" ")
    .map((word, index) => {
      if (word.toLowerCase() === "mcp") return "MCP";
      return index === 0 ? word.charAt(0).toUpperCase() + word.slice(1) : word;
    })
    .join(" ");
}

function classifyResourceState(state: string): {
  kind: "glyph" | "restricted";
  glyph?: GlyphStatus;
  tone: "muted" | "error" | "warning" | "secondary";
} {
  const normalized = state.trim().toLowerCase();
  if (["ok", "ready", "active", "healthy", "enabled", "approved"].includes(normalized)) {
    return { kind: "glyph", glyph: "done", tone: "muted" };
  }
  if (["failed", "error", "unhealthy", "crashed"].includes(normalized)) {
    return { kind: "glyph", glyph: "failed", tone: "error" };
  }
  if (["degraded", "warning", "draining", "interrupted", "stale"].includes(normalized)) {
    return { kind: "glyph", glyph: "interrupted", tone: "warning" };
  }
  if (["running", "busy", "starting"].includes(normalized)) {
    return { kind: "glyph", glyph: "running", tone: "secondary" };
  }
  if (
    ["blocked", "restricted", "ineligible", "disabled", "denied", "revoked"].includes(normalized)
  ) {
    return { kind: "restricted", tone: "muted" };
  }
  return { kind: "glyph", glyph: "waiting", tone: "muted" };
}

function ResourceStateGlyph({ state }: { state: string }) {
  const tokens = useUiTokens();
  const classified = classifyResourceState(state);
  if (classified.kind === "restricted") {
    return (
      <Tooltip title={`Unavailable · ${state}`} placement="bottom" disableInteractive>
        <Box
          component="span"
          role="img"
          aria-label={`Unavailable · ${state}`}
          sx={{
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            width: UI_ICON.sm,
            height: UI_ICON.sm,
            flexShrink: 0,
            color: tokens.text.muted,
          }}
        >
          <LockOutlined sx={{ fontSize: UI_ICON.xs }} />
        </Box>
      </Tooltip>
    );
  }
  return <StatusGlyph status={classified.glyph!} label={state} size="sm" />;
}

function GroupHeader({ title, trailing }: { title: string; trailing?: React.ReactNode }) {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        display: "flex",
        alignItems: "center",
        flexWrap: "wrap",
        gap: uiSize(8),
        px: uiSize(10),
        pt: uiSize(10),
        pb: uiSize(4),
      }}
    >
      <Text role="overline" tone="muted" sx={{ whiteSpace: "nowrap" }}>
        {title}
      </Text>
      <Box sx={{ flex: 1, minWidth: uiSize(24), height: "1px", bgcolor: tokens.border.subtle }} />
      {trailing}
    </Box>
  );
}

function AgentEditor() {
  const tokens = useUiTokens();
  const [open, setOpen] = useState(false);
  const { agents, error } = useAgents(open);
  const visible = useSettingsRowVisible("a");
  return (
    <>
      {visible && (
        <ButtonBase
          disableRipple
          data-settings-shortcut="a"
          data-settings-row=""
          aria-label="Edit or replace Agents"
          onClick={() => setOpen(true)}
          sx={{
            ...settingsRowFocusSx(tokens),
            width: "100%",
            minHeight: uiSize(38),
            px: uiSize(10),
            py: uiSize(6),
            gap: uiSize(10),
            justifyContent: "flex-start",
            textAlign: "left",
            "&:hover": { bgcolor: tokens.surface.hover },
            "&[data-settings-cursor='true']:hover": { bgcolor: tokens.accent.softBg },
          }}
        >
          <SettingsRowLabel
            label="Edit or replace Agents"
            description="Modify Agent definitions, defaults and runtime bindings"
            icon={<SmartToyOutlined />}
          />
          <OpensChevron />
          <Keycap keys="A" size="xs" />
        </ButtonBase>
      )}
      {open && error && (
        <Box sx={{ px: uiSize(10) }}>
          <Notice tone="error" compact>
            {error}
          </Notice>
        </Box>
      )}
      {open && agents && (
        <Suspense
          fallback={
            <Box
              sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(6), px: uiSize(10) }}
            >
              <LoadingMark size="xs" decorative />
              <Text role="caption" tone="muted">
                Opening editor…
              </Text>
            </Box>
          }
        >
          <AgentsPage agents={agents} onClose={() => setOpen(false)} />
        </Suspense>
      )}
    </>
  );
}

export function ResourceCards({ index }: { index: number }) {
  const access = useContext(CardAccess);
  if (newServiceOnly()) return null;
  const destination = resources.find((r) => r.index === index);
  if (!destination || access?.mode !== "ready") return null;
  const kinds = resourceRows(index).filter((row) => access.domains.includes(row.kind));
  return (
    <Box
      sx={{ display: "flex", flexDirection: "column", gap: uiSize(8), minWidth: 0 }}
      key={access.owner + index}
    >
      {index === 6 && <StatusBarChoices />}
      {index === 3 && <AgentEditor />}
      {kinds.length === 0 ? (
        <Box sx={{ px: uiSize(10) }}>
          <Notice tone="neutral" compact>
            No access to these resources.
          </Notice>
        </Box>
      ) : (
        <Explorer kinds={kinds} />
      )}
    </Box>
  );
}

function StatusBarChoices() {
  const layout = useAboutPreferences(true);
  const visible = useSettingsRowVisible("s");
  if (!visible) return null;
  const values = layout.data
    ? { ...layout.data.preferences.values, ...layout.pending?.changes }
    : undefined;
  const identityIds = layout.data
    ? [
        ...new Set(
          layout.data.choices.usage_order.flatMap((item) =>
            item.identity_id ? [item.identity_id] : [],
          ),
        ),
      ]
    : [];
  const shownCount = values
    ? identityIds.filter((id) => !values.usage_top_bar_hidden.includes(id)).length
    : 0;
  return (
    <Box
      component="section"
      aria-label="Status Bar"
      data-settings-shortcut="s"
      sx={{ display: "flex", flexDirection: "column", gap: uiSize(4), minWidth: 0 }}
    >
      <GroupHeader
        title="Status Bar"
        trailing={
          identityIds.length > 0 ? (
            <Text role="micro" tone="muted" tabular>
              {shownCount} of {identityIds.length} shown
            </Text>
          ) : undefined
        }
      />
      <Box sx={{ px: uiSize(10), display: "flex", flexDirection: "column", gap: uiSize(6) }}>
        {layout.error && (
          <Notice
            tone="warning"
            compact
            action={
              <Box sx={{ display: "inline-flex", gap: uiSize(6) }}>
                <Action
                  variant="subtle"
                  disabled={layout.saving}
                  onClick={() => void layout.retry()}
                >
                  Retry
                </Action>
                {layout.pending && (
                  <Action variant="ghost" onClick={layout.discard}>
                    Discard
                  </Action>
                )}
              </Box>
            }
          >
            {layout.error}
          </Notice>
        )}
        {layout.data && values && (
          <IdentityChoices
            choices={layout.data.choices}
            values={values}
            disabled={layout.saving || !!layout.pending}
            onChange={(changes) => void layout.save(changes)}
          />
        )}
      </Box>
    </Box>
  );
}

function Explorer({ kinds }: { kinds: ReturnType<typeof resourceRows> }) {
  const tokens = useUiTokens();
  const coarse = useMediaQuery("(pointer: coarse)");
  const scope = useContext(SettingsSearchScope);
  const matches =
    scope &&
    matchingSettingsRows(scope.section, scope.query, scope.localOwner, undefined, scope.ready);
  const visible = kinds.filter((row) => !matches || matches.includes(row.shortcut));
  const [selected, setKind] = useState(kinds[0]!.kind);
  const kind = visible.find((row) => row.kind === selected)?.kind ?? visible[0]?.kind;
  if (!kind) return null;
  return (
    <Box
      component="section"
      aria-label="Resource directory"
      data-resource-directory
      sx={{ display: "flex", flexDirection: "column", gap: uiSize(4), minWidth: 0 }}
    >
      <GroupHeader
        title="Directory"
        trailing={
          <Box
            role="group"
            aria-label="Resource kind"
            data-settings-segments
            sx={{
              display: "inline-flex",
              flexWrap: "wrap",
              alignItems: "center",
              gap: "2px",
              p: "2px",
              borderRadius: `${UI_RADIUS.control}px`,
              bgcolor: tokens.surface.canvas,
              border: `1px solid ${tokens.border.subtle}`,
            }}
          >
            {visible.map(({ kind: k, shortcut }) => {
              const active = kind === k;
              const label = formatKindLabel(k);
              return (
                <ButtonBase
                  key={k}
                  data-settings-choice
                  data-settings-row=""
                  data-settings-shortcut={shortcut}
                  aria-label={label}
                  aria-pressed={active}
                  onClick={() => setKind(k)}
                  sx={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: uiSize(5),
                    minHeight: coarse ? `${UI_TOUCH_TARGET.frequent}px` : uiSize(22),
                    minWidth: 0,
                    px: coarse ? uiSize(10) : uiSize(7),
                    borderRadius: `${UI_RADIUS.inset}px`,
                    bgcolor: active ? tokens.accent.softBg : "transparent",
                    color: active ? tokens.accent.fg : tokens.text.secondary,
                    boxShadow: active ? `inset 0 0 0 1px ${tokens.accent.softBorder}` : "none",
                    fontFamily: UI_FONT_FAMILY.ui,
                    ...UI_CHIP_LABEL,
                    fontWeight: active ? UI_WEIGHT.strong : UI_WEIGHT.medium,
                    whiteSpace: "nowrap",
                    "&:hover": {
                      color: tokens.text.primary,
                      bgcolor: active ? tokens.accent.softBg : tokens.surface.hover,
                    },
                    "&.Mui-focusVisible": {
                      boxShadow: `inset 0 0 0 1px ${tokens.border.focusItem}`,
                    },
                  }}
                >
                  <span>{label}</span>
                  {!coarse && <Keycap keys={shortcut.toUpperCase()} size="xs" />}
                </ButtonBase>
              );
            })}
          </Box>
        }
      />
      <Box sx={{ px: uiSize(10) }}>
        <ResourceList key={kind} kind={kind} />
      </Box>
    </Box>
  );
}

function ResourceRowTile({
  row,
  selected,
  coarse,
  onSelect,
}: {
  row: ResourceCardRow;
  selected: boolean;
  coarse: boolean;
  onSelect: () => void;
}) {
  const tokens = useUiTokens();
  const classified = classifyResourceState(row.state);
  return (
    <ButtonBase
      disableRipple
      aria-pressed={selected}
      onClick={onSelect}
      sx={{
        ...settingsRowFocusSx(tokens),
        display: "flex",
        alignItems: "center",
        gap: uiSize(7),
        minHeight: coarse ? `${UI_TOUCH_TARGET.frequent}px` : uiSize(34),
        px: uiSize(9),
        py: uiSize(5),
        textAlign: "left",
        justifyContent: "flex-start",
        borderRadius: `${UI_RADIUS.control}px`,
        border: `1px solid ${selected ? tokens.accent.softBorder : tokens.border.subtle}`,
        bgcolor: selected ? tokens.accent.softBg : tokens.surface.panel,
        "&:hover": {
          borderColor: selected ? tokens.accent.softBorder : tokens.border.strong,
          bgcolor: selected ? tokens.accent.softBg : tokens.surface.hover,
        },
      }}
    >
      <ResourceStateGlyph state={row.state} />
      <Text
        role="body"
        weight={selected ? UI_WEIGHT.strong : UI_WEIGHT.medium}
        truncate
        sx={{ flex: 1, minWidth: 0 }}
      >
        {row.name}
      </Text>
      <Text role="micro" tone={classified.tone} sx={{ flexShrink: 0 }}>
        {row.state}
      </Text>
      <ChevronRightRounded
        sx={{
          fontSize: UI_ICON.sm,
          flexShrink: 0,
          color: selected ? tokens.accent.fg : tokens.text.muted,
          transform: selected ? "rotate(90deg)" : "none",
        }}
      />
    </ButtonBase>
  );
}

function ResourceList({ kind }: { kind: string }) {
  const coarse = useMediaQuery("(pointer: coarse)");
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
  if (error) {
    return (
      <Notice
        tone="warning"
        compact
        action={
          <Action
            variant="subtle"
            density={coarse ? "touch" : "compact"}
            onClick={() => {
              move();
              refresh((v) => v + 1);
            }}
          >
            Retry
          </Action>
        }
      >
        {error}
      </Notice>
    );
  }
  if (!data) {
    return (
      <Box role="status" sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(6), py: uiSize(6) }}>
        <LoadingMark size="xs" decorative />
        <Text role="caption" tone="muted">
          Loading…
        </Text>
      </Box>
    );
  }
  if (!data.items.length) {
    return (
      <Text role="caption" tone="muted" sx={{ py: uiSize(6) }}>
        No entries
      </Text>
    );
  }
  return (
    <Box sx={{ display: "flex", flexDirection: "column", gap: uiSize(8), minWidth: 0 }}>
      <Box
        data-resource-grid
        sx={{
          display: "grid",
          gridTemplateColumns: `repeat(auto-fill, minmax(min(100%, ${uiSize(210)}), 1fr))`,
          gap: uiSize(6),
        }}
      >
        {data.items.map((row) => (
          <ResourceRowTile
            key={row.ref}
            row={row}
            selected={selected === row.ref}
            coarse={coarse}
            onSelect={() => select(selected === row.ref ? "" : row.ref)}
          />
        ))}
      </Box>
      {(cursor || data.next) && (
        <Box sx={{ display: "flex", justifyContent: "flex-end", gap: uiSize(6) }}>
          {cursor && (
            <Action variant="subtle" density={coarse ? "touch" : "compact"} onClick={() => move()}>
              First page
            </Action>
          )}
          {data.next && (
            <Action
              variant="subtle"
              density={coarse ? "touch" : "compact"}
              onClick={() => move(data.next)}
            >
              Next page
            </Action>
          )}
        </Box>
      )}
      {selected && (
        <ResourceCardDetail
          key={selected}
          id={selected}
          epoch={epoch}
          denied={denied}
          onClose={() => select("")}
        />
      )}
    </Box>
  );
}
