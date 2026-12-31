// The button of a pinned document stands in the bar of the desktop only.
import type { JSX } from "react";
import { useEffect } from "react";
import { laterPart } from "./later";

const part = laterPart(() => import("./src/desktop/tiling/DesktopPinnedDocPill"), () => new Promise(() => undefined));

export function DesktopPinnedDocPill(): JSX.Element | null {
  const here = part.use();
  useEffect(() => { part.want(); }, []);
  return here ? <here.DesktopPinnedDocPill /> : null;
}
