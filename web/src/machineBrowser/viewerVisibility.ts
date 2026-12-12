import { type RefObject, useEffect, useRef, useState } from "react";

export type ViewerPurpose = "tab" | "sign_in";

export function canDetachHiddenViewer(open: boolean, purpose: ViewerPurpose = "tab"): boolean {
  return open && purpose === "tab";
}

const HIDDEN_MS = 10 * 60_000;

type Schedule = (run: () => void, delay: number) => () => void;

function schedule(run: () => void, delay: number) {
  const timer = setTimeout(run, delay);
  return () => clearTimeout(timer);
}

/** A single continuous hidden interval may span several changes to either
 * visibility source. Only a viewer this timer detached may be resumed. */
export function viewerVisibility(
  detach: () => boolean,
  resume: () => void,
  later: Schedule = schedule,
) {
  let cancel: (() => void) | undefined;
  let detached = false;
  return {
    update(pageVisible: boolean, frameVisible: boolean) {
      if (pageVisible && frameVisible) {
        cancel?.();
        cancel = undefined;
        if (detached) {
          detached = false;
          resume();
        }
      } else if (!cancel) {
        cancel = later(() => {
          detached = detach();
        }, HIDDEN_MS);
      }
    },
    dispose() {
      cancel?.();
      cancel = undefined;
      detached = false;
    },
  };
}

/** Observe the persistent panel frame, which remains after its viewer
 * unmounts and closes the attachment. Stage tabs can hide that frame
 * without changing document visibility. */
export function useViewerVisibility(
  frame: RefObject<HTMLElement | null>,
  enabled: boolean,
  detach: () => boolean,
  resume: () => void,
) {
  const latest = useRef({ detach, resume });
  latest.current = { detach, resume };
  useEffect(() => {
    if (!enabled) return;
    const visibility = viewerVisibility(
      () => latest.current.detach(),
      () => latest.current.resume(),
    );
    let shown = true;
    const update = () => visibility.update(document.visibilityState === "visible", shown);
    const observer =
      typeof IntersectionObserver === "undefined"
        ? undefined
        : new IntersectionObserver((entries) => {
            shown = entries.at(-1)?.isIntersecting ?? true;
            update();
          });
    if (frame.current) observer?.observe(frame.current);
    document.addEventListener("visibilitychange", update);
    update();
    return () => {
      document.removeEventListener("visibilitychange", update);
      observer?.disconnect();
      visibility.dispose();
    };
  }, [enabled, frame]);
}

export function usePageVisible(): boolean {
  const [visible, setVisible] = useState(() => document.visibilityState === "visible");
  useEffect(() => {
    const update = (): void => setVisible(document.visibilityState === "visible");
    document.addEventListener("visibilitychange", update);
    return () => document.removeEventListener("visibilitychange", update);
  }, []);
  return visible;
}
