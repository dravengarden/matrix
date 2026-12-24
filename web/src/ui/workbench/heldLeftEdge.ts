const DOCK_SIDE_ROOM = 8;

/**
 * The row is centered, so an item that joins it on its own would slide every
 * control sideways by half its width. Hold the left edge instead and grow to
 * the right while there is room; a new pane width or a new hold centers it.
 *
 * The first observation, delivered before paint, supplies the centered width.
 * Reading it here would lay out a whole transcript that the same commit
 * mounted, before that commit's other effects have finished changing it.
 */
export function holdLeftEdge(row: HTMLElement, pane: HTMLElement): () => void {
  row.style.translate = "";
  let centered = 0;
  let available = 0;
  const observer = new ResizeObserver(() => {
    const width = row.offsetWidth;
    if (pane.clientWidth !== available || centered === 0) {
      available = pane.clientWidth;
      centered = width;
    }
    const room = Math.max(0, (available - width) / 2 - DOCK_SIDE_ROOM);
    const shift = Math.max(-room, Math.min(room, (width - centered) / 2));
    // A transform keeps this outside layout, so the observer cannot loop.
    row.style.translate = shift === 0 ? "" : `${String(shift)}px 0`;
  });
  observer.observe(row);
  observer.observe(pane);
  return () => observer.disconnect();
}
