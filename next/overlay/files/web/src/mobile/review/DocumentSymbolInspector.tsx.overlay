import { uiSize } from "../../ui/tokens/designTokens";
import { cssTint, tokenVar } from "../../ui/themes/variables";
import { ScrollEdges } from "@cowboy/app-shell";
import { KeyboardArrowDown, KeyboardArrowUp } from "@mui/icons-material";
import {
  Box,
  Button,
  ButtonBase,
  Chip,
  CircularProgress,
  Popover,
  Stack,
  Typography,
} from "@mui/material";

import { navigationHaptic } from "../../haptic";
import { HintTooltip } from "../../HintTooltip";
import { Markdown } from "../../Markdown";
import type { CodeHover, CodeLocation, CodeNavigationKind } from "../../review/codeApi";
import type { useOwnedReviewBuffer } from "../../review/useOwnedReviewBuffer";
import { Sheet } from "../../Sheet";
import type { CodeInspectCandidate } from "./CodeViewer";
import type { SymbolNavigationAvailability, SymbolPoint } from "./DocumentView";
import { ReviewNavigation } from "./ReviewNavigation";
import { presentHoverBlock } from "./symbolPresentation";

function DesktopCandidateSwitcher({
  inspectCandidates,
  inspectTarget,
  inspectPoint,
}: {
  inspectCandidates: CodeInspectCandidate[];
  inspectTarget: SymbolPoint | undefined;
  inspectPoint: (point: SymbolPoint, candidates?: CodeInspectCandidate[], autoFallback?: boolean) => void;
}): React.JSX.Element | null {
  const candidateChip = (
    candidate: CodeInspectCandidate,
  ): React.JSX.Element => {
    const selected = candidate.row === inspectTarget?.row &&
      candidate.column === inspectTarget.column;
    return (
      <Chip
        key={`${candidate.row}:${candidate.column}:${candidate.label}`}
        label={candidate.label}
        size="small"
        color={selected ? "primary" : "default"}
        variant={selected ? "filled" : "outlined"}
        clickable={!selected}
        onPointerDown={(event) => event.stopPropagation()}
        onClick={selected ? undefined : () => {
          navigationHaptic();
          inspectPoint(candidate, inspectCandidates, false);
        }}
        sx={{
          flex: "0 0 auto",
          height: 32,
          borderRadius: 1.75,
          fontFamily: "var(--matrix-font-mono)",
          fontWeight: selected ? 700 : 500,
        }}
      />
    );
  };
  const candidateSwitcher = inspectCandidates.length > 1
    ? (
      <Stack
        component="span"
        data-symbol-candidate-switcher
        direction="row"
        useFlexGap
        gap={0.5}
        onPointerDown={(event) => event.stopPropagation()}
        sx={{
          flex: "1 1 0",
          minWidth: 0,
          maxWidth: "100%",
          overflowX: "auto",
          // An overflow-x scrollport clips exactly at its content box. Leave
          // a small block-axis gutter so high-DPI WebKit does not shave the
          // lower subpixel of outlined chip borders while horizontally
          // scrolling long symbol names.
          py: "2px",
          overscrollBehaviorX: "contain",
          touchAction: "pan-x",
          WebkitOverflowScrolling: "touch",
          scrollbarWidth: "none",
          "&::-webkit-scrollbar": { display: "none" },
        }}
      >
        {inspectCandidates.map(candidateChip)}
      </Stack>
    )
    : null;

  return candidateSwitcher;
}

function MobileCandidateGrid({
  selectedCandidate,
  inspectCandidates,
  inspectPoint,
}: {
  selectedCandidate: CodeInspectCandidate | undefined;
  inspectCandidates: CodeInspectCandidate[];
  inspectPoint: (point: SymbolPoint, candidates?: CodeInspectCandidate[], autoFallback?: boolean) => void;
}): React.JSX.Element {
  const inspectCandidatesExpanded = true;

  return (
    <>
        {inspectCandidatesExpanded && (
          <Box
            data-mobile-symbol-grid
            sx={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(7rem, 1fr))",
              gap: 0.75,
              mt: 1,
              maxHeight: "min(32dvh, 224px)",
              overflowY: "auto",
              overscrollBehaviorY: "contain",
              touchAction: "pan-y",
              WebkitOverflowScrolling: "touch",
            }}
          >
            {inspectCandidates.map((candidate) => {
              const selected = candidate === selectedCandidate;
              return (
                <HintTooltip
                  key={`${candidate.row}:${candidate.column}:${candidate.label}`}
                  title={candidate.label}
                >
                  <ButtonBase
                    data-mobile-symbol-choice
                    data-selected={selected ? "true" : undefined}
                    aria-pressed={selected}
                    onClick={selected ? undefined : () => {
                      navigationHaptic();
                      inspectPoint(candidate, inspectCandidates, false);
                    }}
                    sx={(_theme) => ({
                      minWidth: 0,
                      minHeight: 44,
                      px: 1.25,
                      justifyContent: "flex-start",
                      border: 1,
                      borderColor: selected ? "primary.main" : "divider",
                      borderRadius: 1.5,
                      color: selected ? "primary.main" : "text.primary",
                      bgcolor: selected
                        ? cssTint(tokenVar("accent.solid"), 0.12)
                        : "background.paper",
                    })}
                  >
                    <Typography
                      noWrap
                      sx={{
                        minWidth: 0,
                        fontFamily: "var(--matrix-font-mono)",
                        fontSize: "0.8125rem",
                        fontWeight: selected ? 700 : 550,
                      }}
                    >
                      {candidate.label}
                    </Typography>
                  </ButtonBase>
                </HintTooltip>
              );
            })}
          <ScrollEdges /></Box>
        )}
    </>
  );
}

function MobileCandidateSelector({
  inspectCandidates,
  inspectTarget,
  inspectCandidatesExpanded,
  setInspectCandidatesExpanded,
  inspectPoint,
}: {
  inspectCandidates: CodeInspectCandidate[];
  inspectTarget: SymbolPoint | undefined;
  inspectCandidatesExpanded: boolean;
  setInspectCandidatesExpanded: React.Dispatch<React.SetStateAction<boolean>>;
  inspectPoint: (point: SymbolPoint, candidates?: CodeInspectCandidate[], autoFallback?: boolean) => void;
}): React.JSX.Element | null {
  const selectedCandidate =
    inspectCandidates.find((candidate) =>
      candidate.row === inspectTarget?.row &&
      candidate.column === inspectTarget.column
    ) ?? inspectCandidates[0];
  const alternativeCandidates = selectedCandidate
    ? inspectCandidates.filter((candidate) => candidate !== selectedCandidate)
    : inspectCandidates;
  const mobileCandidateSelector = inspectCandidates.length > 1
    ? (
      <Box
        data-mobile-symbol-candidates
        sx={{
          mb: 1.5,
          pb: 1.5,
          borderBottom: 1,
          borderColor: "divider",
        }}
      >
        <ButtonBase
          data-mobile-symbol-current
          aria-expanded={inspectCandidatesExpanded}
          aria-label={inspectCandidatesExpanded
            ? "Collapse symbol list"
            : `Show ${alternativeCandidates.length} other symbols`}
          onClick={() => {
            navigationHaptic();
            setInspectCandidatesExpanded((expanded) => !expanded);
          }}
          sx={(_theme) => ({
            width: "100%",
            minHeight: 48,
            px: 1.25,
            py: 0.75,
            gap: 1,
            justifyContent: "flex-start",
            borderRadius: 1.75,
            textAlign: "left",
            bgcolor: cssTint(tokenVar("accent.solid"), 0.08),
          })}
        >
          <Box
            aria-hidden="true"
            sx={{
              width: uiSize(8),
              height: uiSize(8),
              flex: "0 0 auto",
              borderRadius: "50%",
              bgcolor: "primary.main",
            }}
          />
          <Box sx={{ flex: 1, minWidth: 0 }}>
            <Typography
              variant="caption"
              color="text.secondary"
              sx={{ display: "block", lineHeight: 1.1 }}
            >
              Current symbol
            </Typography>
            <HintTooltip title={selectedCandidate?.label}>
              <Typography
                noWrap
                sx={{
                  mt: 0.25,
                  color: "primary.main",
                  fontFamily: "var(--matrix-font-mono)",
                  fontSize: "0.875rem",
                  fontWeight: 700,
                }}
              >
                {selectedCandidate?.label}
              </Typography>
            </HintTooltip>
          </Box>
          <Typography
            variant="caption"
            color="primary.main"
            sx={{ flex: "0 0 auto", fontWeight: 700 }}
          >
            +{alternativeCandidates.length}
          </Typography>
          {inspectCandidatesExpanded
            ? <KeyboardArrowUp sx={{ fontSize: "1.25rem" }} />
            : <KeyboardArrowDown sx={{ fontSize: "1.25rem" }} />}
        </ButtonBase>
        {inspectCandidatesExpanded && (
          <MobileCandidateGrid
            selectedCandidate={selectedCandidate}
            inspectCandidates={inspectCandidates}
            inspectPoint={inspectPoint}
          />
        )}
      </Box>
    )
    : null;

  return mobileCandidateSelector;
}

function SymbolHoverBlockView({
  rawBlock,
}: {
  rawBlock: CodeHover["contents"][number];
}): React.JSX.Element {

          const block = presentHoverBlock(rawBlock);
          return block.markdown
            ? (
              <Box
                                sx={{
                  minWidth: 0,
                  fontSize: "0.9375rem",
                  lineHeight: 1.65,
                  "& > :first-child": { mt: 0 },
                  "& > :last-child": { mb: 0 },
                  "& p": { my: 1.25 },
                  "& h1, & h2, & h3, & h4": {
                    mt: 2.5,
                    mb: 1,
                    fontSize: "1rem",
                    lineHeight: 1.35,
                    letterSpacing: "-0.01em",
                  },
                  "& img": {
                    maxHeight: 28,
                    width: "auto",
                    borderRadius: 1,
                  },
                  "& pre": {
                    border: 1,
                    borderColor: "divider",
                    borderRadius: 1,
                    boxShadow: "inset 0 1px 0 color-mix(in oklch, var(--cb-text-primary) 4%, transparent)",
                  },
                  "& .matrix-copy-btn": {
                    borderRadius: 1,
                  },
                  "& hr": {
                    border: 0,
                    borderTop: 1,
                    borderColor: "divider",
                    my: 1.5,
                  },
                }}
              >
                <Markdown text={block.text} touchWrap />
              </Box>
            )
            : (
              <Box
                component="pre"
                sx={{
                  m: 0,
                  p: 1.5,
                  overflowX: "auto",
                  borderRadius: 1,
                  bgcolor: "action.hover",
                  fontFamily: "var(--matrix-font-mono)",
                  whiteSpace: "pre-wrap",
                }}
              >
                {block.text}
              </Box>
            );

}

function SymbolHoverContent({
  hover,
  hoverOpen,
  hoverLoading,
  hoverError,
  usingOwned,
  owned,
  inspectTarget,
  inspectCandidates,
  navigation,
  navigationAvailability,
  inspectPoint,
  navigate,
  onNavigate,
  onClose,
}: {
  hover: CodeHover | undefined;
  hoverOpen: boolean;
  hoverLoading: boolean;
  hoverError: boolean;
  usingOwned: boolean;
  owned: ReturnType<typeof useOwnedReviewBuffer>;
  inspectTarget: SymbolPoint | undefined;
  inspectCandidates: CodeInspectCandidate[];
  navigation: CodeLocation[];
  navigationAvailability: SymbolNavigationAvailability;
  inspectPoint: (point: SymbolPoint, candidates?: CodeInspectCandidate[], autoFallback?: boolean) => void;
  navigate: (kind: CodeNavigationKind) => void;
  onNavigate: (location: CodeLocation, origin: SymbolPoint) => void;
  onClose: () => void;
}): React.JSX.Element {
  const setHoverOpen = (open: boolean): void => { if (!open) onClose(); };
  const navigationButton = (
    kind: CodeNavigationKind,
    label: string,
  ): React.JSX.Element => {
    const availability = navigationAvailability[kind];
    return (
      <Button
        size="small"
        disabled={availability !== "available"}
        data-navigation-kind={kind}
        data-navigation-status={availability}
        aria-label={availability === "available"
          ? label
          : availability === "checking"
          ? `${label} checking`
          : `${label} unavailable`}
        onClick={() => navigate(kind)}
      >
        {label}
      </Button>
    );
  };
  const symbolContent = (
    <Stack spacing={1.5} sx={{ pb: 2 }}>
      {hoverLoading
        ? (
          <Stack alignItems="center" sx={{ py: 4 }}>
            <CircularProgress size={24} />
          </Stack>
        )
        : hoverError
        ? (
          <Stack spacing={1.5} alignItems="flex-start" sx={{ py: 2 }}>
            <Typography color="text.secondary">
              Symbol information is temporarily unavailable.
            </Typography>
            <Button
              size="small"
              variant="outlined"
              onClick={() => {
                if (inspectTarget) {
                  inspectPoint(inspectTarget, inspectCandidates, false);
                }
              }}
            >
              Retry
            </Button>
          </Stack>
        )
        : hover?.contents.length
        ? hover.contents.map((rawBlock, index) => (
          <SymbolHoverBlockView key={index} rawBlock={rawBlock} />
        ))
        : (
          <Typography color="text.secondary" sx={{ py: 3 }}>
            No symbol information is available at this location.
          </Typography>
        )}
      {usingOwned && hoverOpen && inspectTarget && owned.identity && (
        <ReviewNavigation
          key={`${inspectTarget.row}:${inspectTarget.column}`}
          intelligence={owned}
          point={inspectTarget}
        />
      )}
      {!usingOwned && !hoverLoading && !hoverError && (
        <Stack direction="row" useFlexGap flexWrap="wrap" gap={1}>
          {navigationButton("definition", "Definition")}
          {navigationButton("declaration", "Declaration")}
          {navigationButton("typeDefinition", "Type")}
          {navigationButton("implementation", "Implementations")}
          {navigationButton("references", "References")}
        </Stack>
      )}
      {navigation.map((location) => (
        <Button
          key={`${location.path}:${location.start.row}:${location.start.column}`}
          variant="outlined"
          sx={{ justifyContent: "flex-start", textTransform: "none" }}
          onClick={() => {
            setHoverOpen(false);
            if (inspectTarget) onNavigate(location, inspectTarget);
          }}
        >
          {location.path}:{location.start.row + 1}
        </Button>
      ))}
    </Stack>
  );
  return symbolContent;
}

function DesktopSymbolPopover({
  hoverOpen,
  inspectAnchor,
  targetPath,
  candidateSwitcher,
  symbolContent,
  onClose,
}: {
  hoverOpen: boolean;
  inspectAnchor: { top: number; left: number } | undefined;
  targetPath: string;
  candidateSwitcher: React.JSX.Element | null;
  symbolContent: React.JSX.Element;
  onClose: () => void;
}): React.JSX.Element {
  const target = { path: targetPath };
  const setHoverOpen = (open: boolean): void => { if (!open) onClose(); };
  return (
            <Popover
              open={hoverOpen}
              onClose={() => setHoverOpen(false)}
              anchorReference="anchorPosition"
              anchorPosition={inspectAnchor ?? { top: 0, left: 0 }}
              transformOrigin={{ vertical: "top", horizontal: "left" }}
              slotProps={{
                paper: {
                  sx: {
                    width: "min(680px, calc(100vw - 40px))",
                    maxHeight: "min(78vh, 760px)",
                    p: 0,
                    overflow: "hidden",
                    borderRadius: 2,
                    bgcolor: "background.paper",
                    backgroundImage: "none",
                    border: 1,
                    borderColor: "divider",
                    boxShadow: 12,
                  },
                },
              }}
            >
              <Box
                sx={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 2,
                  px: 2.5,
                  py: 1.75,
                  borderBottom: 1,
                  borderColor: "divider",
                  bgcolor: "background.paper",
                }}
              >
                <Box sx={{ minWidth: 0 }}>
                  <Typography variant="subtitle1" fontWeight={750}>
                    Symbol
                  </Typography>
                  <Typography
                    variant="caption"
                    color="text.secondary"
                    sx={{
                      display: "block",
                      mt: 0.25,
                      fontFamily: "var(--matrix-font-mono)",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {target.path}
                  </Typography>
                </Box>
                {candidateSwitcher}
              </Box>
              <Box
                sx={{
                  px: 2.5,
                  pt: 2,
                  overflowY: "auto",
                  maxHeight: "calc(min(78vh, 760px) - 74px)",
                }}
              >
                {symbolContent}
              <ScrollEdges /></Box>
            </Popover>
  );
}

export function DocumentSymbolInspector({
  isMobile,
  targetPath,
  hover,
  hoverOpen,
  hoverLoading,
  hoverError,
  usingOwned,
  owned,
  inspectTarget,
  inspectCandidates,
  inspectCandidatesExpanded,
  setInspectCandidatesExpanded,
  inspectAnchor,
  navigation,
  navigationAvailability,
  inspectPoint,
  navigate,
  onNavigate,
  onClose,
}: {
  isMobile: boolean;
  targetPath: string;
  hover: CodeHover | undefined;
  hoverOpen: boolean;
  hoverLoading: boolean;
  hoverError: boolean;
  usingOwned: boolean;
  owned: ReturnType<typeof useOwnedReviewBuffer>;
  inspectTarget: SymbolPoint | undefined;
  inspectCandidates: CodeInspectCandidate[];
  inspectCandidatesExpanded: boolean;
  setInspectCandidatesExpanded: React.Dispatch<React.SetStateAction<boolean>>;
  inspectAnchor: { top: number; left: number } | undefined;
  navigation: CodeLocation[];
  navigationAvailability: SymbolNavigationAvailability;
  inspectPoint: (point: SymbolPoint, candidates?: CodeInspectCandidate[], autoFallback?: boolean) => void;
  navigate: (kind: CodeNavigationKind) => void;
  onNavigate: (location: CodeLocation, origin: SymbolPoint) => void;
  onClose: () => void;
}): React.JSX.Element {
  const symbolContent = (
    <SymbolHoverContent
      hover={hover}
      hoverOpen={hoverOpen}
      hoverLoading={hoverLoading}
      hoverError={hoverError}
      usingOwned={usingOwned}
      owned={owned}
      inspectTarget={inspectTarget}
      inspectCandidates={inspectCandidates}
      navigation={navigation}
      navigationAvailability={navigationAvailability}
      inspectPoint={inspectPoint}
      navigate={navigate}
      onNavigate={onNavigate}
      onClose={onClose}
    />
  );
  const mobileCandidateSelector = (
    <MobileCandidateSelector
      inspectCandidates={inspectCandidates}
      inspectTarget={inspectTarget}
      inspectCandidatesExpanded={inspectCandidatesExpanded}
      setInspectCandidatesExpanded={setInspectCandidatesExpanded}
      inspectPoint={inspectPoint}
    />
  );
  const candidateSwitcher = (
    <DesktopCandidateSwitcher
      inspectCandidates={inspectCandidates}
      inspectTarget={inspectTarget}
      inspectPoint={inspectPoint}
    />
  );
  const surface = { kind: isMobile ? "mobile" : "desktop" };
  const setHoverOpen = (open: boolean): void => { if (!open) onClose(); };
  return (
    <>
        {surface.kind === "mobile"
          ? (
            <Sheet
              open={hoverOpen}
              onClose={() => setHoverOpen(false)}
              title={inspectCandidates.length > 1
                ? `Symbols · ${inspectCandidates.length}`
                : "Symbol"}
              forceSheet
              mobileDismiss="footer"
              portal
            >
              {mobileCandidateSelector}
              {symbolContent}
            </Sheet>
          )
          : (
            <DesktopSymbolPopover
              hoverOpen={hoverOpen}
              inspectAnchor={inspectAnchor}
              targetPath={targetPath}
              candidateSwitcher={candidateSwitcher}
              symbolContent={symbolContent}
              onClose={onClose}
            />
          )}
    </>
  );
}
