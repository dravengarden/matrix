/** Pure state of the Machine browser panel: the last Controller read, the
 * action in flight, whether the viewer is mounted and the remote copies
 * held for the open panel. The hook feeds it events; the sheet renders it. */
import { NO_CLIPS, type RemoteClips, addClip, settleOffer } from "./remoteClips";
import {
  type BrowserRead,
  type BrowserResult,
  type BrowserState,
  type BrowserStateEvent,
  type BrowserTarget,
  MachineBrowserError,
  browserReasonText,
  namesInstance,
} from "./api";

export type BrowserAction = "open" | "navigate" | "hibernate" | "snapshot" | "reset";

export interface BrowserModel {
  read?: BrowserRead | undefined;
  /** The first read answered (successfully or not). */
  loaded: boolean;
  error: string;
  /** Why the open whose failure `error` shows was refused (the Machine's
   * reason), kept apart from the latest observation: the next state read
   * replaces `read.state`, the refusal stands until the banner goes. */
  refusal?: string | undefined;
  notice: string;
  busy?: BrowserAction | undefined;
  /** The viewer mounts while this is set; `generation` remounts it. It
   * attaches to exactly `target`, never to another browser of the account.
   * `since` is the lifecycle epoch it was established in. */
  viewer?:
    | {
        takeover: boolean;
        generation: number;
        target: BrowserTarget;
        since?: number;
        /** The attachment the stream's first state named: this device's. */
        attachmentId?: string;
      }
    | undefined;
  /** The viewer's connection dropped (a backgrounded app, a network
   * change, an attach refused because the shown state was stale) and the
   * panel reconnects by itself (`resumeStep`). `fresh` is set by a read
   * applied after the drop or the last automatic step: each step needs a
   * new observation. */
  resume?: BrowserResume | undefined;
  /** Text the remote browser copied (`remoteClips.ts`): kept across
   * reconnects and hibernation for this panel, never across accounts. */
  clips?: RemoteClips | undefined;
  /** When the instance was first seen `starting`, bounding the fast poll. */
  startingSince?: number | undefined;
  /** An open answered `starting` for this instance; attach to it once it
   * runs. */
  awaitingOpen?: BrowserTarget | undefined;
  /** Advances on every lifecycle transition (an applied command result, a
   * viewer mounted or ended, an awaited open settled); a read issued before
   * the current epoch describes an earlier lifecycle and is discarded. */
  epoch?: number;
  /** The browser identity the latest current read named, observed before
   * any staleness filtering: a move from a share's browser to the card's
   * own (whose incarnation may be lower) must re-bind the panel, not be
   * dropped as an older instance. */
  observedIdentity?: string | undefined;
  /** Advances on every failure shown (a failed command or read, a refused
   * answer), even one repeating the text already shown: what waits for a
   * command's outcome compares this, never the error text. */
  failures?: number;
}

export interface BrowserResume {
  /** The browser the dropped viewer showed. */
  target: BrowserTarget;
  /** This device's attachment on it, when the stream named one. */
  attachmentId?: string | undefined;
  /** When the first drop of this chain happened. */
  since: number;
  /** Automatic steps taken so far (`RESUME_ATTEMPTS` bounds them). */
  attempts: number;
  fresh: boolean;
}

/** Reconnecting by itself stops this long after the drop: a browser that
 * hibernated meanwhile is reopened only within it. */
export const RESUME_WINDOW_MS = 10 * 60_000;
/** Automatic steps per drop; the owner retries after that. */
export const RESUME_ATTEMPTS = 3;

export const RESUME_NOTICE = "The connection to the browser dropped. Reconnecting…";
export const RESUME_FAILED =
  "Could not reconnect to the browser by itself. Open it again to continue.";
export const RESUME_OTHER_DEVICE = "Another device is viewing this browser now.";

export type BrowserEvent =
  | {
      type: "read";
      read: BrowserRead;
      now: number;
      /** The lifecycle epoch the read was issued in (`readTicket`). */
      issued?: number | undefined;
    }
  | { type: "read_failed"; message: string; issued?: number | undefined }
  | { type: "busy"; action: BrowserAction }
  | {
      type: "result";
      action: BrowserAction;
      result: BrowserResult;
      now: number;
    }
  | { type: "failed"; action: BrowserAction; message: string }
  | {
      type: "attach";
      takeover: boolean;
      /** The browser the owner confirmed; nothing attaches once the panel
       * shows another one. */
      target?: BrowserTarget | undefined;
    }
  | { type: "detach" }
  | { type: "resume_hidden"; target: BrowserTarget; now: number }
  | { type: "stream_state"; state: BrowserStateEvent }
  | {
      type: "viewer_ended";
      message: string;
      /** The connection dropped (not an auth, security or state end): the
       * panel reconnects by itself. */
      resumable?: boolean | undefined;
      now?: number | undefined;
    }
  /** Reconnecting by itself stopped; `message` says why. */
  | { type: "resume_end"; message: string }
  | { type: "remote_clipboard"; text: string; now: number }
  /** The copy prompt for this clip was answered. */
  | { type: "clip_settled"; id: number }
  /** The owner cleared the held clips. */
  | { type: "clips_clear" }
  | { type: "notice"; message: string }
  /** An intermediate answer (a restart's hibernate or confirmation read)
   * named this browser identity: the panel re-binds. */
  | { type: "identity"; identity: string }
  | { type: "dismiss" };

export const INITIAL_BROWSER_MODEL: BrowserModel = { loaded: false, error: "", notice: "" };

/** The Machine and instance a read or result shows, when it names one. */
export function targetOf(
  read: { machine_id: string | null; state: BrowserStateEvent | null } | undefined,
): BrowserTarget | undefined {
  const state = read?.state;
  if (!read?.machine_id || !state || !namesInstance(state)) return undefined;
  const { account_id, instance_id, incarnation } = state.instance;
  return { machine_id: read.machine_id, instance: { account_id, instance_id, incarnation } };
}

export function sameTarget(left: BrowserTarget, right: BrowserTarget | undefined): boolean {
  return (
    right !== undefined &&
    left.machine_id === right.machine_id &&
    left.instance.instance_id === right.instance.instance_id &&
    left.instance.incarnation === right.instance.incarnation
  );
}

/** The Machine and instance every instance command names: the mounted
 * viewer's while one is mounted, else the browser the panel shows. */
export function shownTarget(model: BrowserModel): BrowserTarget | undefined {
  return model.viewer?.target ?? targetOf(model.read);
}

/** Whether a read describes something other than the mounted viewer's
 * browser and must not replace it: another Machine's answer (a poll that
 * finished after an open mounted the viewer elsewhere), an older
 * incarnation on the viewer's Machine, or an answer naming no instance
 * that was issued before the viewer's instance was established (it may
 * describe the browser a restart stopped). A newer instance there, or a
 * later answer that no instance runs, describes the viewer's browser
 * ending. */
export function staleForViewer(model: BrowserModel, read: BrowserRead, issued?: number): boolean {
  const viewer = model.viewer;
  if (!viewer) return false;
  if (read.machine_id !== viewer.target.machine_id) return true;
  const state = read.state;
  if (state === null || !namesInstance(state)) {
    return issued !== undefined && issued < (viewer.since ?? 0);
  }
  return state.instance.incarnation < viewer.target.instance.incarnation;
}

/** Whether a read was issued in an earlier lifecycle epoch than the panel's. */
export function issuedBefore(model: BrowserModel, issued: number | undefined): boolean {
  return issued !== undefined && issued < (model.epoch ?? 0);
}

/** The Machine the panel's reads stay on: the browser it is attached to or
 * waiting for, else the one it shows while that is still live. Once that
 * browser is gone, reads report the account's preferred browser again. */
export function pinnedMachine(model: BrowserModel): string | undefined {
  if (model.viewer) return model.viewer.target.machine_id;
  if (model.awaitingOpen) return model.awaitingOpen.machine_id;
  // A reconnect asks the Machine of the browser it lost, never another.
  if (model.resume) return model.resume.target.machine_id;
  const state = model.read?.state?.state;
  return state && state !== "hibernated" ? (model.read?.machine_id ?? undefined) : undefined;
}

/** Tags one state read with its generation and the Machine it is pinned to.
 * Its answer applies only while it is still the newest read and the panel
 * is still pinned there: a poll for another Machine that finishes after an
 * open mounted the viewer is obsolete. */
export function readTicket(
  generations: { current: number },
  model: () => BrowserModel,
): { pinned: string | undefined; epoch: number; current: () => boolean } {
  const generation = ++generations.current;
  const issued = model();
  const pinned = pinnedMachine(issued);
  const epoch = issued.epoch ?? 0;
  return {
    pinned,
    epoch,
    current: () =>
      generation === generations.current &&
      pinned === pinnedMachine(model()) &&
      epoch === (model().epoch ?? 0),
  };
}

/** Whether a Machine's answer confirms that exactly `target` stopped:
 * hibernated on its Machine for that instance and incarnation, or that
 * Machine's answer that no instance runs. */
export function stoppedFor(
  target: BrowserTarget,
  answer: { machine_id: string | null; state: BrowserStateEvent | null },
): boolean {
  const state = answer.state;
  if (answer.machine_id !== target.machine_id || state?.state !== "hibernated") return false;
  if (!namesInstance(state)) return true;
  return (
    state.instance.instance_id === target.instance.instance_id &&
    state.instance.incarnation === target.instance.incarnation
  );
}

export const RESTART_CONFIRM_INTERVAL_MS = 1_000;
export const RESTART_CONFIRM_ATTEMPTS = 30;

function pause(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal.aborted) {
      reject(signal.reason);
      return;
    }
    const abort = (): void => {
      clearTimeout(timer);
      reject(signal.reason);
    };
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", abort);
      resolve();
    }, ms);
    signal.addEventListener("abort", abort, { once: true });
  });
}

/** Wait until `target` verifiably stopped on its Machine before a restart
 * reopens there: the hibernate's own answer, else reads pinned to that
 * Machine (bounded). A newer instance there, or no confirmation in time,
 * refuses the restart. */
export async function confirmStopped(
  target: BrowserTarget,
  hibernated: BrowserResult,
  read: (signal: AbortSignal) => Promise<BrowserRead>,
  signal: AbortSignal,
  wait: (ms: number, signal: AbortSignal) => Promise<void> = pause,
): Promise<void> {
  let answer: { machine_id: string | null; state: BrowserStateEvent | null } = hibernated;
  for (let attempt = 0; ; attempt++) {
    if (stoppedFor(target, answer)) return;
    const state = answer.state;
    if (
      answer.machine_id === target.machine_id &&
      state !== null &&
      namesInstance(state) &&
      state.instance.incarnation > target.instance.incarnation
    ) {
      throw new MachineBrowserError("browser_instance_changed", 409);
    }
    if (attempt >= RESTART_CONFIRM_ATTEMPTS) {
      throw new MachineBrowserError("browser_restart_unconfirmed", 409);
    }
    await wait(RESTART_CONFIRM_INTERVAL_MS, signal);
    answer = await read(signal);
  }
}

/** The Machine and profile revision a reset applies to, taken together from
 * the state shown (or, without one, the placement shown): revisions are per
 * Machine and must never be checked against another Machine's profile. */
export function resetTarget(
  read: BrowserRead | undefined,
  /** The Service supports shared profiles: a reset needs a read that named
   * the browser identity (a synthesized one, from an open or hibernate
   * answer after a failed read, does not). */
  identityRequired = false,
): { machine_id: string; revision: number; identity?: string } | undefined {
  if (identityRequired && !read?.browser_identity) return undefined;
  // The browser identity (own, or a share at a membership revision) is
  // captured with the target: a reset never deletes a profile the card
  // moved to or away from after the owner confirmed.
  const identity = read?.browser_identity === undefined ? {} : { identity: read.browser_identity };
  if (read?.machine_id && read.state?.profile_revision !== undefined) {
    return { machine_id: read.machine_id, revision: read.state.profile_revision, ...identity };
  }
  const placement = read?.machine_id
    ? read.placements.find((candidate) => candidate.machine_id === read.machine_id)
    : read?.placements[0];
  return placement
    ? { machine_id: placement.machine_id, revision: placement.profile_revision, ...identity }
    : undefined;
}

export const POLL_IDLE_MS = 5_000;
export const POLL_STARTING_MS = 2_000;
/** After this long in `starting`, polling returns to the idle period. */
export const STARTING_FAST_POLL_MS = 180_000;

export function browserRunning(state: BrowserState | null | undefined): boolean {
  return state === "detached" || state === "attached";
}

/** A display exists only for a running instance that was not replaced. */
export function viewerEnds(state: BrowserStateEvent): boolean {
  return !browserRunning(state.state) || state.reason === "superseded";
}

/** Whether an open was refused although the Machine answered with a live
 * instance: a reason on a running browser's state (`busy`, `failed`, ...)
 * means the open did not take effect. Such an answer never mounts the
 * viewer. */
export function openRefused(state: BrowserStateEvent): boolean {
  return state.state !== "hibernated" && state.reason !== undefined;
}

/** How the panel enters a browser it was asked to show at once: it opens
 * a stopped browser and attaches to a detached one. An attached display is
 * never entered without the owner's takeover. */
export function autoEntry(state: BrowserState | null | undefined): "open" | "attach" | undefined {
  if (!state || state === "hibernated") return "open";
  if (state === "detached") return "attach";
  return undefined;
}

export type ResumeStep =
  /** The browser still runs undisplayed: attach (never a takeover). */
  | "attach"
  /** The display is still held by this device's dropped attachment. */
  | "reclaim"
  /** It hibernated meanwhile: reopen it on the same Machine. */
  | "open"
  /** Starting or stopping, or no new observation yet. */
  | "wait"
  /** Another device holds the display: never taken over by itself. */
  | "other_device"
  /** The browser was stopped on purpose: never reopened by itself. */
  | "stopped"
  /** Outside the window or out of attempts. */
  | "give_up";

/** Whether a reconnect reopens a browser that hibernated with `reason`:
 * only when this viewer's absence explains the stop (its grace ran out
 * while the stream was down) or the Machine names no reason. A stop made on
 * purpose (the owner's, the runtime cap, the Machine taking the browser
 * back for other work, a failure or a confinement finding) is never undone
 * by itself: reopening it would defeat the cap and fight the reclaim. */
export function reopensByItself(reason: string | undefined): boolean {
  return reason === undefined || reason === "grace";
}

/** What the panel does next to reconnect after a dropped viewer, or
 * `undefined` when it is not reconnecting. It only ever attaches to a
 * browser nobody views, reclaims the display from this device's own
 * dropped attachment, or reopens the browser of the same Machine that
 * hibernated for being left (`reopensByItself`); another device's display
 * is left alone. */
export function resumeStep(model: BrowserModel, now: number): ResumeStep | undefined {
  const resume = model.resume;
  if (!resume) return undefined;
  if (now - resume.since > RESUME_WINDOW_MS || resume.attempts >= RESUME_ATTEMPTS) {
    return "give_up";
  }
  if (!resume.fresh || model.viewer || model.busy || model.awaitingOpen) return "wait";
  if (model.read?.admission) return "give_up";
  const machine = resume.target.machine_id;
  const read = model.read;
  const state = read?.state;
  // Reopening needs that Machine's own word that the browser hibernated;
  // no answer, or another Machine's, is not it (`resumeObserved` counts it).
  if (read?.machine_id !== machine || !state) return "wait";
  if (state.state === "hibernated") return reopensByItself(state.reason) ? "open" : "stopped";
  if (state.state === "detached") return "attach";
  if (state.state === "attached") {
    return resume.attachmentId !== undefined && state.attachment_id === resume.attachmentId
      ? "reclaim"
      : "other_device";
  }
  return "wait";
}

/** What a finished snapshot or reset means for the owner: the success text,
 * or the failure the Machine reported (HTTP 200 carries both). */
export function operationOutcome(
  action: "snapshot" | "reset",
  state: BrowserStateEvent,
): { notice: string } | { error: string } {
  if (action === "snapshot") {
    if (!state.reason) return { notice: "Snapshot published." };
    return {
      error: `The snapshot was not published. ${browserReasonText(state.reason) ?? ""}`.trim(),
    };
  }
  if (state.state === "hibernated" && state.reason === "owner_request") {
    return { notice: "The profile was reset." };
  }
  if (state.reason === "superseded") {
    return { notice: "The profile changed elsewhere; nothing was reset." };
  }
  return {
    error: `The profile was not reset. ${browserReasonText(state.reason) ?? "The Machine did not confirm the reset."}`,
  };
}

export const CHANGED_BEFORE_CONFIRM =
  "The browser shown changed before you confirmed; nothing was done.";

const EMPTY_READ: BrowserRead = { machine_id: null, state: null, placements: [], admission: null };

function nextGeneration(model: BrowserModel): number {
  return (model.viewer?.generation ?? 0) + 1;
}

function endNotice(state: BrowserStateEvent): string {
  return (
    browserReasonText(state.reason) ??
    (state.state === "stopping" ? "The browser is stopping." : "The browser was hibernated.")
  );
}

/** Merge a fresh observation, keeping the fast-poll clock and the viewer
 * consistent with what the Machine now reports. */
function withRead(model: BrowserModel, read: BrowserRead, now: number): BrowserModel {
  const state = read.state;
  const starting = state?.state === "starting";
  const next: BrowserModel = {
    ...model,
    read,
    loaded: true,
    startingSince: starting ? (model.startingSince ?? now) : undefined,
  };
  // The viewer ends with its instance: stopped, superseded, or replaced by
  // a newer instance on its Machine (`staleForViewer` drops older ones).
  const replaced =
    model.viewer !== undefined &&
    state !== null &&
    namesInstance(state) &&
    !sameTarget(model.viewer.target, targetOf(read));
  if (model.viewer && state && (viewerEnds(state) || replaced)) {
    return {
      ...next,
      viewer: undefined,
      notice: endNotice(state),
    };
  }
  // Reads stay on the awaited Machine (`pinnedMachine`); another Machine's
  // answer means the awaited browser is gone, never a browser to attach.
  const awaiting = model.awaitingOpen;
  if (awaiting && state && (!starting || read.machine_id !== awaiting.machine_id)) {
    if (!sameTarget(awaiting, targetOf(read))) {
      return {
        ...next,
        awaitingOpen: undefined,
        error: "The browser on this Machine changed before it finished starting.",
      };
    }
    if (state.state === "detached") {
      return {
        ...next,
        awaitingOpen: undefined,
        viewer: { takeover: false, generation: nextGeneration(model), target: awaiting },
      };
    }
    return {
      ...next,
      awaitingOpen: undefined,
      error:
        state.state === "attached"
          ? ""
          : (browserReasonText(state.reason) ?? "The browser did not start."),
    };
  }
  return next;
}

/** The read a lifecycle answer leaves: its Machine and state merged into
 * the shown read. An answer naming another browser identity than that read
 * drops the read's identity and share, so Reset waits for a state read
 * that names (and matches) the identity again. */
export function resultRead(read: BrowserRead | undefined, result: BrowserResult): BrowserRead {
  const merged: BrowserRead = {
    ...(read ?? EMPTY_READ),
    machine_id: result.machine_id,
    state: result.state,
  };
  if (result.browser_identity === undefined || result.browser_identity === read?.browser_identity) {
    return merged;
  }
  const { browser_identity: _identity, share: _share, ...rest } = merged;
  return rest;
}

/** A lifecycle answer's identity is observed like a read's: another one
 * re-binds the panel. */
function observeResultIdentity(model: BrowserModel, result: BrowserResult): BrowserModel {
  return result.browser_identity === undefined
    ? model
    : { ...model, observedIdentity: result.browser_identity };
}

/** Every lifecycle transition advances the epoch; a viewer established by
 * it records that epoch. */
export function reduceBrowser(model: BrowserModel, event: BrowserEvent): BrowserModel {
  const next = countFailure(model, event, reduceEvent(model, event));
  const transition =
    event.type === "result" ||
    event.type === "resume_hidden" ||
    next.viewer !== model.viewer ||
    next.awaitingOpen !== model.awaitingOpen;
  if (!transition) return next;
  const epoch = (model.epoch ?? 0) + 1;
  const viewer =
    next.viewer && next.viewer !== model.viewer ? { ...next.viewer, since: epoch } : next.viewer;
  return { ...next, epoch, viewer };
}

function countFailure(model: BrowserModel, event: BrowserEvent, next: BrowserModel): BrowserModel {
  const failed =
    next.error !== "" &&
    (next.error !== model.error || event.type === "failed" || event.type === "read_failed");
  return failed ? { ...next, failures: (model.failures ?? 0) + 1 } : next;
}

/** A read applied while reconnecting is the new observation the next step
 * needs. One that says nothing about the lost browser's Machine (no state,
 * or another Machine's answer) uses up an attempt instead of permitting a
 * step, so a Machine that does not answer ends the reconnect rather than
 * being reopened on blindly or polled for the whole window. */
function resumeObserved(resume: BrowserResume, read: BrowserRead): BrowserResume {
  const known = read.machine_id === resume.target.machine_id && read.state !== null;
  return { ...resume, fresh: true, attempts: known ? resume.attempts : resume.attempts + 1 };
}

/** An automatic step was taken: it needs a new observation before the
 * next one. */
function stepTaken(resume: BrowserResume | undefined): BrowserResume | undefined {
  return resume && { ...resume, fresh: false, attempts: resume.attempts + 1 };
}

/** A viewer ended. A dropped connection starts (or continues) a reconnect
 * for the browser it showed; any other end is final. */
function viewerEnded(
  model: BrowserModel,
  event: Extract<BrowserEvent, { type: "viewer_ended" }>,
): BrowserModel {
  const ended = { ...model, viewer: undefined };
  const viewer = model.viewer;
  if (!viewer || !event.resumable) {
    return { ...ended, resume: undefined, notice: event.message };
  }
  const prior = model.resume;
  const resume: BrowserResume = {
    target: viewer.target,
    attachmentId: viewer.attachmentId ?? prior?.attachmentId,
    since: prior?.since ?? event.now ?? Date.now(),
    attempts: prior?.attempts ?? 0,
    fresh: false,
  };
  if (resume.attempts >= RESUME_ATTEMPTS) {
    return { ...ended, resume: undefined, notice: RESUME_FAILED };
  }
  return { ...ended, resume, notice: RESUME_NOTICE };
}

function reduceEvent(model: BrowserModel, event: BrowserEvent): BrowserModel {
  switch (event.type) {
    case "read": {
      if (issuedBefore(model, event.issued)) return model;
      const observed =
        event.read.browser_identity === undefined
          ? model
          : { ...model, observedIdentity: event.read.browser_identity };
      if (staleForViewer(observed, event.read, event.issued)) return { ...observed, loaded: true };
      const read = withRead(observed, event.read, event.now);
      return read.resume ? { ...read, resume: resumeObserved(read.resume, event.read) } : read;
    }
    case "read_failed":
      if (issuedBefore(model, event.issued)) return model;
      return { ...model, loaded: true, error: event.message };
    case "busy":
      // Only an open continues a reconnect; any other command is the
      // owner's and ends it.
      return {
        ...model,
        busy: event.action,
        error: "",
        refusal: undefined,
        notice: "",
        resume: event.action === "open" ? stepTaken(model.resume) : undefined,
      };
    case "result": {
      const read = resultRead(model.read, event.result);
      const observed = observeResultIdentity(model, event.result);
      const next = withRead({ ...observed, busy: undefined }, read, event.now);
      const state = event.result.state;
      // The viewer attaches to exactly the instance this answer names.
      const target = targetOf(read);
      if (event.action === "open") {
        if (openRefused(state)) {
          return {
            ...next,
            awaitingOpen: undefined,
            resume: undefined,
            refusal: state.reason,
            error: `The browser was not opened. ${browserReasonText(state.reason) ?? ""}`.trim(),
          };
        }
        if (state.state === "detached" && target) {
          return {
            ...next,
            viewer: { takeover: false, generation: nextGeneration(model), target },
          };
        }
        if (state.state === "starting" && target) return { ...next, awaitingOpen: target };
        if (state.state === "hibernated") {
          return {
            ...next,
            resume: undefined,
            refusal: state.reason,
            error: browserReasonText(state.reason) ?? "The browser did not start.",
          };
        }
      }
      if (event.action === "navigate" && state.reason) {
        return {
          ...next,
          error: `The page was not opened. ${browserReasonText(state.reason) ?? ""}`.trim(),
        };
      }
      if (event.action === "snapshot" || event.action === "reset") {
        return { ...next, ...operationOutcome(event.action, state) };
      }
      return next;
    }
    case "failed":
      return {
        ...model,
        busy: undefined,
        awaitingOpen: undefined,
        resume: undefined,
        refusal: undefined,
        error: event.message,
      };
    case "attach": {
      // Attach to the browser the panel shows, by Machine and instance.
      const target = targetOf(model.read);
      if (!target) return model;
      if (event.target && !sameTarget(event.target, target)) {
        return { ...model, error: CHANGED_BEFORE_CONFIRM };
      }
      return {
        ...model,
        viewer: { takeover: event.takeover, generation: nextGeneration(model), target },
        resume: stepTaken(model.resume),
        error: "",
        refusal: undefined,
        notice: "",
      };
    }
    case "resume_hidden":
      // The old attachment was deliberately closed. Never reclaim a display
      // and never act on a poll issued while the panel was hidden.
      if (model.viewer || model.busy || model.awaitingOpen) return model;
      return {
        ...model,
        resume: { target: event.target, since: event.now, attempts: 0, fresh: false },
      };
    case "detach":
      return { ...model, viewer: undefined, resume: undefined };
    case "stream_state": {
      // The stream reports the instance it is attached to, on its Machine.
      const read: BrowserRead = {
        ...(model.read ?? EMPTY_READ),
        machine_id: model.viewer?.target.machine_id ?? model.read?.machine_id ?? null,
        state: event.state,
      };
      const next = withRead(model, read, event.state.observed_at_ms);
      // The stream's attached state names this device's attachment: the
      // display is back, so a reconnect is over.
      const own = event.state.state === "attached" ? event.state.attachment_id : undefined;
      if (!next.viewer || own === undefined) return next;
      return {
        ...next,
        viewer: next.viewer.attachmentId ? next.viewer : { ...next.viewer, attachmentId: own },
        resume: undefined,
        notice: next.resume ? "" : next.notice,
      };
    }
    case "viewer_ended":
      return viewerEnded(model, event);
    case "resume_end":
      return { ...model, resume: undefined, notice: event.message };
    case "remote_clipboard": {
      const clips = model.clips ?? NO_CLIPS;
      const next = addClip(clips, event.text, event.now);
      return next === clips ? model : { ...model, clips: next };
    }
    case "clip_settled":
      return model.clips ? { ...model, clips: settleOffer(model.clips, event.id) } : model;
    case "clips_clear":
      return model.clips ? { ...model, clips: undefined } : model;
    case "notice":
      return { ...model, notice: event.message };
    case "dismiss":
      return { ...model, error: "", refusal: undefined, notice: "" };
    case "identity":
      return { ...model, observedIdentity: event.identity };
    default:
      return model;
  }
}

/** How often the panel re-reads the state, or `undefined` while a stream is
 * attached and reports state itself. */
export function pollPeriod(model: BrowserModel, now: number): number | undefined {
  if (model.viewer) return undefined;
  if (model.resume) return POLL_STARTING_MS;
  const starting = model.read?.state?.state === "starting";
  if (
    (starting || model.awaitingOpen) &&
    model.startingSince !== undefined &&
    now - model.startingSince < STARTING_FAST_POLL_MS
  ) {
    return POLL_STARTING_MS;
  }
  return POLL_IDLE_MS;
}

/** The panel's model together with the one account it describes. */
export interface AccountBrowserModel {
  account: string;
  model: BrowserModel;
}

/** `bind` switches the panel to an account and starts it from nothing;
 * `event` carries the account whose request or viewer produced it. */
export type AccountBrowserAction =
  | { kind: "bind"; account: string }
  | { kind: "event"; account: string; event: BrowserEvent };

/** One panel never mixes accounts: binding another account drops the
 * previous account's read, viewer target and remote clips, and an event
 * from another account (a request still in flight, a closing viewer) is
 * discarded instead of applied to this one. */
export function reduceAccountBrowser(
  state: AccountBrowserModel,
  action: AccountBrowserAction,
): AccountBrowserModel {
  if (action.kind === "bind") {
    return action.account === state.account
      ? state
      : { account: action.account, model: INITIAL_BROWSER_MODEL };
  }
  if (action.account !== state.account) return state;
  const model = reduceBrowser(state.model, action.event);
  return model === state.model ? state : { account: state.account, model };
}

/** The model shown for `account`: nothing until the panel is bound to it. */
export function modelFor(state: AccountBrowserModel, account: string): BrowserModel {
  return state.account === account ? state.model : INITIAL_BROWSER_MODEL;
}
