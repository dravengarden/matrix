// A function the service does not have yet keeps its place, disabled. The
// page's guard stops it and tells the reason (`web/src/service/serviceGuard.ts`).
export const LATER = "Not available in the new Matrix yet";

export function heldButton(name: string, reason: string = LATER): HTMLButtonElement {
  const button = plainButton(name);
  button.dataset["serviceLater"] = reason;
  button.setAttribute("aria-disabled", "true");
  button.setAttribute("aria-description", reason);
  return button;
}
export function plainButton(name: string): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = name;
  button.style.cssText =
    "font:inherit;color:inherit;background:transparent;border:1px solid currentColor;min-height:44px;padding:6px 12px;border-radius:8px";
  return button;
}
