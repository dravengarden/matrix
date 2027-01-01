import { uiSize } from "../../ui/tokens/designTokens";
import { cssTint, tokenVar } from "../../ui/themes/variables";
import {
  AccountTreeOutlined,
  Clear,
  CodeOutlined,
  DataObjectOutlined,
  Search,
} from "@mui/icons-material";
import {
  Alert,
  Box,
  CircularProgress,
  IconButton,
  InputAdornment,
  List,
  ListItemButton,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import { type Theme } from "@mui/material/styles";
import { useEffect, useMemo, useRef, useState } from "react";
import { navigationHaptic } from "../../haptic";
import { Sheet } from "../../Sheet";
import {
  type CodeDocumentSymbol,
  type CodeOutline,
  fetchCodeOutline,
} from "../../review/codeApi";
import {
  activeOutlineRow,
  filterOutline,
  flattenOutline,
  type OutlineSymbolCategory,
  outlineSymbolCategory,
  symbolKindLabel,
} from "../../review/outlineModel";

const VISIBLE_SYMBOL_CAP = 800;

function categoryColor(
  theme: Theme,
  category: OutlineSymbolCategory,
): string {
  if (category === "module") return tokenVar("syntax.keyword");
  if (category === "type") return tokenVar("syntax.type");
  if (category === "function" || category === "method") {
    return theme.palette.success.main;
  }
  if (category === "field") return theme.palette.warning.main;
  if (category === "constant") return tokenVar("syntax.constant");
  if (category === "object") return theme.palette.text.secondary;
  return theme.palette.text.secondary;
}

function SymbolGlyph({
  children,
  fontSize = 13,
}: {
  children: string;
  fontSize?: number;
}): React.JSX.Element {
  return (
    <Box
      component="span"
      sx={{
        fontFamily: "var(--matrix-font-mono)",
        fontSize,
        fontWeight: 750,
        lineHeight: 1,
      }}
    >
      {children}
    </Box>
  );
}

function SymbolCategoryIcon({
  category,
}: {
  category: OutlineSymbolCategory;
}): React.JSX.Element {
  if (category === "module") return <AccountTreeOutlined />;
  if (category === "type") return <DataObjectOutlined />;
  if (category === "function") {
    return <SymbolGlyph fontSize={17}>λ</SymbolGlyph>;
  }
  if (category === "method") return <CodeOutlined />;
  // Field / property / key: a hollow square, not array brackets. Nix attrs
  // like pname are named slots, not lists.
  if (category === "field") {
    return (
      <Box
        aria-hidden
        sx={{
          width: uiSize(10),
          height: uiSize(10),
          borderRadius: "2px",
          border: "1.75px solid currentColor",
        }}
      />
    );
  }
  // Const: hash, not a gem. # reads as a binding, not a brand mark.
  if (category === "constant") return <SymbolGlyph>#</SymbolGlyph>;
  if (category === "object") return <AccountTreeOutlined />;
  // String / number / symbol / var: a type specimen, not curly quotes.
  return <SymbolGlyph>Aa</SymbolGlyph>;
}

function HighlightedSymbolName({
  name,
  query,
}: {
  name: string;
  query: string;
}): React.JSX.Element {
  const terms = query.trim().split(/\s+/u).filter(Boolean);
  if (terms.length === 0) return <>{name}</>;
  const escaped = terms.map((term) =>
    term.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&")
  );
  const pattern = new RegExp(`(${escaped.join("|")})`, "giu");
  const normalized = new Set(terms.map((term) => term.toLocaleLowerCase()));
  return (
    <>
      {name.split(pattern).map((part, index) =>
        normalized.has(part.toLocaleLowerCase())
          ? (
            <Box
              // The same fragment may occur more than once in one symbol.
              key={`${part}:${index}`}
              component="mark"
              sx={{
                color: "inherit",
                bgcolor: cssTint(tokenVar("status.warning.solid"), 0.24),
                borderRadius: 0.5,
                px: 0.125,
              }}
            >
              {part}
            </Box>
          )
          : part
      )}
    </>
  );
}

function OutlineFilterField({
  query,
  onChange,
}: {
  query: string;
  onChange: (value: string) => void;
}): React.JSX.Element {
  return (
    <TextField
      value={query}
      onChange={(event) => onChange(event.target.value)}
      placeholder="Filter symbols"
      size="small"
      fullWidth
      slotProps={{
        input: {
          sx: { fontSize: "max(16px, 1rem)" },
          startAdornment: (
            <InputAdornment position="start">
              <Search fontSize="small" />
            </InputAdornment>
          ),
          endAdornment: query
            ? (
              <InputAdornment position="end">
                <IconButton
                  aria-label="Clear outline filter"
                  onPointerDown={(event) => event.preventDefault()}
                  onClick={() => onChange("")}
                  sx={{ width: 44, height: 44, mr: -1 }}
                >
                  <Clear fontSize="small" />
                </IconButton>
              </InputAdornment>
            )
            : undefined,
        },
      }}
      sx={{
        position: "sticky",
        top: 0,
        zIndex: 2,
        bgcolor: "background.paper",
        borderRadius: 1,
      }}
    />
  );
}

export function ReviewOutline({
  open,
  onClose,
  sessionId,
  path,
  currentLine,
  onSelect,
  owned,
  documentIdentity,
}: {
  open: boolean;
  onClose: () => void;
  sessionId: string;
  path: string;
  currentLine?: number | undefined;
  onSelect: (line: number) => void;
  documentIdentity?: unknown;
  owned?: {
    identity: unknown;
    read: (observer: AbortSignal) => Promise<CodeOutline>;
  } | undefined;
}): React.JSX.Element {
  const [observed, setObserved] = useState<{
    sessionId: string;
    path: string;
    identity: unknown;
    owned: boolean;
    symbols: CodeDocumentSymbol[];
  }>();
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState(false);
  const activeRef = useRef<HTMLDivElement | null>(null);
  const ownedRead = useRef(owned?.read);
  ownedRead.current = owned?.read;
  const usingOwned = owned !== undefined;
  const identity = usingOwned ? owned.identity : documentIdentity;

  useEffect(() => {
    if (!open) return undefined;
    const controller = new AbortController();
    setLoading(true);
    setError(false);
    setObserved(undefined);
    setQuery("");
    const request = usingOwned
      ? ownedRead.current!(controller.signal)
      : fetchCodeOutline(sessionId, path, controller.signal);
    void request
      .then((value) => {
        if (!controller.signal.aborted) {
          setObserved({
            sessionId,
            path,
            identity,
            owned: usingOwned,
            symbols: value.symbols,
          });
        }
      })
      .catch(() => {
        if (!controller.signal.aborted) setError(true);
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });
    return () => controller.abort();
  }, [open, path, sessionId, usingOwned, identity]);

  const rows = useMemo(
    () =>
      observed?.sessionId === sessionId && observed.path === path &&
        observed.identity === identity && observed.owned === usingOwned
        ? flattenOutline(observed.symbols)
        : [],
    [observed, sessionId, path, identity, usingOwned],
  );
  const active = useMemo(
    () => activeOutlineRow(rows, currentLine),
    [currentLine, rows],
  );
  const filtered = useMemo(
    () => filterOutline(rows, query),
    [query, rows],
  );
  const visible = filtered.slice(0, VISIBLE_SYMBOL_CAP);

  useEffect(() => {
    if (!open || loading || query || !activeRef.current) return;
    activeRef.current.scrollIntoView({ block: "nearest" });
  }, [active, loading, open, query]);

  const fileName = path.split("/").at(-1) ?? path;
  return (
    <Sheet
      open={open}
      onClose={onClose}
      title={`Outline · ${fileName}`}
      forceSheet
      cover
      portal
    >
      <Stack spacing={1.25} sx={{ minHeight: "55dvh", pb: 2 }}>
        <OutlineFilterField query={query} onChange={setQuery} />
        {loading
          ? (
            <Stack alignItems="center" justifyContent="center" sx={{ py: 8 }}>
              <CircularProgress size={26} />
            </Stack>
          )
          : error
          ? (
            <Alert severity="info">
              No outline is available for this file yet.
            </Alert>
          )
          : visible.length === 0
          ? (
            <Typography
              color="text.secondary"
              sx={{ py: 6, textAlign: "center" }}
            >
              {query ? "No matching symbols" : "No symbols in this file"}
            </Typography>
          )
          : (
            <>
              <Typography
                variant="caption"
                color="text.secondary"
                sx={{ px: 0.5 }}
              >
                {query
                  ? `${filtered.length} matches`
                  : `${rows.length} symbols · tap to jump`}
              </Typography>
              <List disablePadding>
                {visible.map((row, index) => {
                  const selected = !query && row === active;
                  const category = outlineSymbolCategory(row.symbol.kind);
                  return (
                    <ListItemButton
                      key={`${row.symbol.selectionStart.row}:${row.symbol.selectionStart.column}:${row.symbol.name}:${index}`}
                      ref={selected ? activeRef : undefined}
                      selected={selected}
                      aria-current={selected ? "location" : undefined}
                      onClick={() => {
                        navigationHaptic();
                        onSelect(row.symbol.selectionStart.row + 1);
                        onClose();
                      }}
                      sx={{
                        position: "relative",
                        minHeight: row.depth === 0 ? 48 : 44,
                        py: 0.625,
                        pl: 0.75 + Math.min(row.depth, 4) * 1.75,
                        pr: 1,
                        borderRadius: 1.5,
                        mb: 0.25,
                        mt: row.depth === 0 && index > 0 ? 0.5 : 0,
                        scrollMarginTop: 64,
                        bgcolor: selected
                          ? (_theme) => cssTint(tokenVar("accent.solid"), 0.1)
                          : "transparent",
                        "&.Mui-selected": {
                          bgcolor: cssTint(tokenVar("accent.solid"), 0.1),
                        },
                        "&.Mui-selected:hover": {
                          bgcolor: cssTint(tokenVar("accent.solid"), 0.14),
                        },
                        "&::before": row.depth
                          ? {
                            content: '""',
                            alignSelf: "stretch",
                            borderLeft: 1,
                            borderColor: cssTint(tokenVar("text.secondary"), 0.18),
                            mr: 0.75,
                          }
                          : undefined,
                        "&::after": selected
                          ? {
                            content: '""',
                            position: "absolute",
                            left: 0,
                            top: 7,
                            bottom: 7,
                            width: 3,
                            borderRadius: "0 3px 3px 0",
                            bgcolor: "primary.main",
                          }
                          : undefined,
                      }}
                    >
                      <Box
                        aria-hidden
                        sx={{
                          width: uiSize(26),
                          height: uiSize(26),
                          mr: 1,
                          flexShrink: 0,
                          display: "grid",
                          placeItems: "center",
                          borderRadius: 1,
                          color: (theme) => categoryColor(theme, category),
                          bgcolor: (theme) =>
                            cssTint(categoryColor(theme, category), 0.12),
                          "& svg": { fontSize: "1rem" },
                        }}
                      >
                        <SymbolCategoryIcon category={category} />
                      </Box>
                      <Box sx={{ minWidth: 0, flex: 1 }}>
                        <Typography
                          variant="body2"
                          fontFamily="var(--matrix-font-mono)"
                          noWrap
                          fontWeight={selected ? 700 : 500}
                        >
                          <HighlightedSymbolName
                            name={row.symbol.name}
                            query={query}
                          />
                        </Typography>
                        <Stack
                          direction="row"
                          alignItems="baseline"
                          spacing={0.75}
                        >
                          <Typography
                            variant="caption"
                            fontWeight={700}
                            sx={{
                              color: (theme) => categoryColor(theme, category),
                            }}
                          >
                            {symbolKindLabel(row.symbol.kind)}
                          </Typography>
                          <Typography
                            variant="caption"
                            color="text.secondary"
                          >
                            line {row.symbol.selectionStart.row + 1}
                          </Typography>
                        </Stack>
                      </Box>
                    </ListItemButton>
                  );
                })}
              </List>
              {filtered.length > VISIBLE_SYMBOL_CAP && (
                <Typography
                  variant="caption"
                  color="text.secondary"
                  sx={{ px: 1 }}
                >
                  Refine the filter to search the remaining symbols.
                </Typography>
              )}
            </>
          )}
      </Stack>
    </Sheet>
  );
}
