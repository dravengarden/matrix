// The original settings page can enter Machines by pointer, shortcut or restored selection.
export function onMachinesEntry(signal: AbortSignal, refresh: () => void): void {
  const section = '[data-settings-section="6"]';
  const selected = section + '[aria-current="page"]';
  let navigation = 0;
  // A restored selection or a keyboard shortcut can open Machines without
  // clicking the section. A subsequent click supersedes that pending check.
  const checkSelection = () => {
    const turn = ++navigation;
    requestAnimationFrame(() => {
      if (turn === navigation && document.querySelector(selected) != null) refresh();
    });
  };
  document.addEventListener("click", event => {
    if (!(event.target instanceof Element)) return;
    if ((event.target.closest('[data-mobile-settings-route="machines"],' + section)) != null) {
      navigation++;
      refresh();
    } else if (event.target.closest("[data-desktop-global-action=settings]") != null) checkSelection();
  }, { signal, capture: true });
  window.addEventListener("keydown", event => {
    if (event.target instanceof Element && event.target.closest("[data-modal-pane]") != null &&
        document.querySelector(section) != null && document.querySelector(selected) == null) checkSelection();
  }, { signal, capture: true });
}
