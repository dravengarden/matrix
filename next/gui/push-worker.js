/** @type {MatrixWorker} */
const pushWorker = /** @type {typeof self & MatrixWorker} */ (self);
// Prepend in both builds. Leave original notification payloads to the existing worker.
/** @param {unknown} value @returns {value is Record<string,unknown>} */
function noticeData(value) { return value !== null && typeof value === "object"; }
/** @param {unknown} id @returns {id is string} */
const newNotice = (id) => typeof id === "string" && /^n-[A-Za-z0-9_-]{1,126}$/.test(id);
// The number on the app icon while no page is open. An open page corrects it.
async function countNewNotices() {
  if (!("setAppBadge" in pushWorker.navigator)) return;
  const shown = await pushWorker.registration.getNotifications();
  const waiting = shown.filter(({ data }) => noticeData(data) && newNotice(data["sessionId"]) && data["waits"] === true);
  await pushWorker.navigator.setAppBadge(waiting.length);
}
pushWorker.addEventListener("push", (event) => {
  /** @type {unknown} */
  let notice;
  try {
    notice = event.data?.json();
  } catch {
    return;
  }
  const labels = new Map([
    // The service does not tell a question from an approval.
    ["approval", "Your answer is needed"],
    ["question", "Your answer is needed"],
    ["finished", "Turn finished"],
    ["failed", "Turn failed"],
    ["limit", "Session waiting on provider quota"],
  ]);
  if (!noticeData(notice) || typeof notice["kind"]!=="string") return;
  const title = labels.get(notice["kind"]);
  const sessionId = notice["session"];
  if (title === undefined || !newNotice(sessionId)) return;
  event.stopImmediatePropagation();
  const waits = notice["kind"] === "approval" || notice["kind"] === "question";
  event.waitUntil(
    pushWorker.registration
      .showNotification(title, {
        icon: "/matrix-app-icon-192-v1.png",
        // One notice per session: the end of a turn replaces its question.
        // A limit replaces neither.
        tag: "matrix-" + sessionId + (notice["kind"] === "limit" ? "-limit" : ""),
        ...{ renotify: true },
        data: { sessionId, waits },
      })
      .then(() => countNewNotices().catch(() => undefined)),
  );
});
pushWorker.addEventListener("notificationclick", (event) => {
  /** @type {unknown} */
  const data=event.notification.data;
  const sessionId = noticeData(data)?data["sessionId"]:undefined;
  if (!newNotice(sessionId)) return;
  event.stopImmediatePropagation();
  event.notification.close();
  const target = new URL("/?session=" + sessionId, pushWorker.location.origin).href;
  event.waitUntil(
    (async () => {
      const windows = await pushWorker.clients.matchAll({ type: "window", includeUncontrolled: true });
      for (const client of windows) {
        // A page that this worker does not control cannot be sent anywhere.
        const moved = await client.navigate(target).catch(() => null);
        if (moved != null) return moved.focus();
      }
      return pushWorker.clients.openWindow(target);
    })(),
  );
});
