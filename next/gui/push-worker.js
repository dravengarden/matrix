// Prepend in both builds. Leave original notification payloads to the existing worker.
self.addEventListener("push", (event) => {
  let notice;
  try {
    notice = event.data?.json();
  } catch {
    return;
  }
  const labels = new Map([
    ["approval", "Approval requested"],
    ["question", "Question waiting"],
    ["finished", "Turn finished"],
    ["failed", "Turn failed"],
  ]);
  const title = labels.get(notice?.kind);
  const sessionId = notice?.session;
  if (!title || typeof sessionId !== "string" || !/^n-[A-Za-z0-9_-]{1,126}$/.test(sessionId))
    return;
  event.stopImmediatePropagation();
  event.waitUntil(self.registration.showNotification(title, { data: { sessionId } }));
});
