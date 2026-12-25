import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { useServices } from "../../services";
import { useDesktopLeaderOptional } from "../commands/leaderContext";
import { desktopJumplist } from "../sessionVisits";
import { getAttentionReturn } from "./attentionReturn";
import { createAttentionJumpCoordinator, type DesktopAttentionNavigation } from "./attentionJump";
import {
  ATTENTION_SNOOZE_MS,
  EMPTY_SELECTION,
  partitionAttention,
  pruneAttentionSnoozes,
  snoozeAttention,
  stepAttentionBanner,
  type AttentionSelection,
  type VisibleAttentionPane,
} from "./attentionQueue";
import { attentionSnoozes } from "./attentionSnoozeStore";
import { useAttentionAnswers } from "./useAttentionAnswers";
import { useAttentionSources } from "./useAttentionSources";
import { useSettledState } from "../../settledState";
import { useStageApprovalClaims } from "./useStageApprovalClaims";
import type { AttentionRequest } from "./attentionRequests";

export interface DesktopAttentionOptions {
  /** Only pane slots actually displaying a session, not every open tab or
   * hidden slot. A request can never be routed to its parent's pane. */
  readonly visiblePanes: readonly VisibleAttentionPane[];
  readonly navigation: DesktopAttentionNavigation;
}

function useSnoozeClock() {
  const { clock } = useServices();
  const snoozed = useSyncExternalStore(
    attentionSnoozes.subscribe,
    attentionSnoozes.get,
    attentionSnoozes.get,
  );
  const now = clock.now();
  // Partitioning only compares timestamps against snooze deadlines. A
  // changing wall clock alone must not invalidate every Context consumer.
  let cutoff = 0;
  for (const until of snoozed.values()) if (until <= now) cutoff = Math.max(cutoff, until);
  useEffect(() => {
    attentionSnoozes.update((previous) => pruneAttentionSnoozes(previous, clock.now()));
    const until = Math.min(...snoozed.values());
    if (!Number.isFinite(until)) return;
    const timer = globalThis.setTimeout(
      () => attentionSnoozes.update((previous) => pruneAttentionSnoozes(previous, clock.now())),
      Math.max(0, Math.min(ATTENTION_SNOOZE_MS, until - clock.now())) + 1,
    );
    return () => globalThis.clearTimeout(timer);
  }, [snoozed, clock]);
  return { snoozed, now: cutoff };
}

/** Shared by the singleton banner and all pane docks. A pane never pulls
 * its parent's delegated-input list into its own dock. */
export function useDesktopAttentionController({
  visiblePanes,
  navigation,
}: DesktopAttentionOptions) {
  const services = useServices();
  const visibleIds = useMemo(() => visiblePanes.map((pane) => pane.sessionId), [visiblePanes]);
  const requests = useAttentionSources(visibleIds);
  const claimedIds = useMemo(
    () => [...new Set([...visibleIds, ...requests.map((request) => request.owner.sessionId)])],
    [visibleIds, requests],
  );
  useStageApprovalClaims(claimedIds);
  const [selection, setSelection] = useSettledState<AttentionSelection>(EMPTY_SELECTION);
  const [moreKey, setMoreKey] = useState<string | null>(null);
  const { snoozed, now } = useSnoozeClock();
  // Run Config's exclusive Context surface may temporarily render the exact
  // child questions itself. Suppress their underlying stage copies, but
  // retain them in the global waiting count.
  const [contextClaims, setContextClaims] = useState<ReadonlySet<string>>(new Set());
  const claimContextRequests = useCallback((identities: readonly string[]) => {
    const claim = new Set(identities);
    setContextClaims(claim);
    return () => setContextClaims((previous) => (previous === claim ? new Set() : previous));
  }, []);
  const history = desktopJumplist();
  const armedReturn = useSyncExternalStore(
    history.subscribe,
    () => history.get().autoReturn,
    () => null,
  );
  const visitedRequestKey =
    armedReturn?.destinationSessionId === navigation.location?.sessionId
      ? armedReturn?.requestKey
      : null;
  const partition = useMemo(
    () =>
      partitionAttention(
        requests,
        visiblePanes,
        snoozed,
        selection,
        now,
        contextClaims,
        visitedRequestKey,
      ),
    [requests, visiblePanes, snoozed, selection, now, contextClaims, visitedRequestKey],
  );

  const live = useRef({ navigation, services });
  live.current = { navigation, services };
  const jump = useMemo(
    () =>
      createAttentionJumpCoordinator({
        history: desktopJumplist(),
        navigation: () => live.current.navigation,
        preference: getAttentionReturn,
        notify: (message) => live.current.services.notifications.notify(message),
      }),
    [],
  );
  const answers = useAttentionAnswers({
    requests,
    onConfirmed: jump.answered,
    onAbandoned: (request) => jump.abandoned(request.key),
  });
  useLayoutEffect(() => jump.observeLocation(navigation.location), [jump, navigation.location]);
  useLayoutEffect(() => {
    const waiting = desktopJumplist().get().autoReturn;
    if (
      waiting &&
      !requests.some((request) => request.key === waiting.requestKey) &&
      !answers.hasAttempt(waiting.requestKey)
    )
      jump.abandoned(waiting.requestKey);
  }, [jump, requests, answers]);
  useEffect(() => () => jump.cancel(), [jump]);

  // T1.2's hub is the only leader router. Observe the Answer layer opening,
  // don't install a second keydown listener or take over tab digits.
  const leader = useDesktopLeaderOptional();
  const bannerTarget =
    partition.target?.key === partition.currentBanner?.key ? partition.currentBanner : null;
  const answerLayer = leader?.armed === true && leader.layer === "group:a";
  const entered = useRef(false);
  useLayoutEffect(() => {
    if (answerLayer && !entered.current && bannerTarget) {
      setSelection((previous) => ({ ...previous, peekKey: bannerTarget.key }));
    }
    entered.current = answerLayer;
  }, [answerLayer, bannerTarget]);
  useEffect(() => {
    setSelection((previous) => {
      const present = (key: string | null) =>
        key !== null && partition.banner.some((item) => item.key === key);
      const selectedBannerKey = present(previous.selectedBannerKey)
        ? previous.selectedBannerKey
        : null;
      const peekKey = present(previous.peekKey) ? previous.peekKey : null;
      if (selectedBannerKey === previous.selectedBannerKey && peekKey === previous.peekKey)
        return previous;
      return { selectedBannerKey, peekKey };
    });
  }, [partition.banner]);

  const canOpenInPane = navigation.canOpenInPane === true;
  return useMemo(() => {
    const current = partition.currentBanner;
    const closePeek = () => {
      setSelection((previous) => ({ ...previous, peekKey: null }));
      setMoreKey(null);
    };
    const togglePeek = () => {
      if (!current) return;
      if (partition.peek) closePeek();
      else setSelection({ selectedBannerKey: current.key, peekKey: current.key });
    };
    return {
      requests,
      partition,
      answers,
      moreOpen: current !== null && moreKey === current.key,
      setMoreOpen: (open: boolean) => setMoreKey(open ? (current?.key ?? null) : null),
      togglePeek,
      closePeek,
      cycle: (direction: -1 | 1) => {
        setMoreKey(null);
        setSelection(stepAttentionBanner(partition, direction));
      },
      go: (newPane = false) => {
        if (current) {
          closePeek();
          jump.go(current, newPane);
        }
      },
      snooze: () => {
        if (!current) return;
        attentionSnoozes.update((previous) =>
          snoozeAttention(previous, current.key, services.clock.now()),
        );
        setSelection(EMPTY_SELECTION);
        setMoreKey(null);
      },
      canOpenInPane,
      focusRequest: (request: AttentionRequest) =>
        live.current.navigation.focusRequest?.(request.key, request.owner.sessionId),
      cancelAutoReturn: jump.cancel,
      claimContextRequests,
    };
  }, [requests, partition, answers, moreKey, jump, services, canOpenInPane, claimContextRequests]);
}

export type DesktopAttentionController = ReturnType<typeof useDesktopAttentionController>;
