export function el<T extends HTMLElement = HTMLElement>(id: string): T {
  const node = document.querySelector<T>("#" + id);
  if (node === null) throw new Error("Missing " + id);
  return node;
}
export function line(tag: string, text: string, style = ""): HTMLElement {
  const node = document.createElement(tag);
  node.textContent = text;
  node.className = style;
  return node;
}
export function button(
  text: string,
  action: () => void,
  style = "",
): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = style;
  b.textContent = text;
  b.onclick = action;
  return b;
}
