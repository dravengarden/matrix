export const settings = [
  "appearance",
  "editor",
  "notifications",
  "agent",
  "providers",
  "machines",
  "info",
  "observability",
  "upgrades",
  "account",
  "integration",
  "automations",
];
const screens = [
  "conversation",
  "markdown",
  "approval",
  "question",
  "long",
  "running",
  "error",
  "notices",
  "sessions",
  "children",
  "session-menu",
  "create",
  "composer",
  "file",
  "review",
  "settings",
  ...settings.slice(0, 10).map((s) => "settings-" + s),
  "slow",
  "update",
  "offline",
];
export const scenarios = (phone) => [
      ...screens,
      ...(phone
        ? ["reading", "integration", "usage", "automations", "evals", "experiments"]
        : ["integration", "automations"]
      ).map((k) => "settings-" + k),
  ];
// A scenario can draw several independent pictures. Keep the controls needed
// to reach each state but save only the requested frames.
export function frames(screen, phone) {
  if (screen === "composer") return ["composer-closed", "composer-open", "composer-keyboard"];
  if (screen === "running") return [screen, phone ? "queue-open" : "queue-closed"];
  if (screen === "update") return ["update-arrival", screen];
  return [screen];
}
export function selected(filter, phone, theme, frame) {
  return filter.test([phone ? "phone" : "desktop", theme, frame].join("-"));
}
