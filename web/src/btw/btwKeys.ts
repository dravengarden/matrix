export function btwKey(
  event: Pick<KeyboardEvent, "isComposing" | "key" | "metaKey" | "ctrlKey" | "shiftKey" | "altKey">,
  insert: boolean,
) {
  if (event.isComposing || event.altKey || event.shiftKey) return null;
  if (event.metaKey || event.ctrlKey) {
    if (event.key === ".") return "stop";
    if (event.key === "Enter") return "send";
    if (!insert && event.ctrlKey && event.key === "d") return 0.5;
    if (!insert && event.ctrlKey && event.key === "u") return -0.5;
    return null;
  }
  if (event.key === "Escape") return insert ? "normal" : "minimize";
  if (insert) return null;
  switch (event.key) {
    case "i":
      return "insert";
    case "y":
      return "copy";
    case "j":
      return 1;
    case "k":
      return -1;
    default:
      return null;
  }
}
