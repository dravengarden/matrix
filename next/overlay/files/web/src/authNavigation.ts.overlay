/** An old controller serves the app shell for sign-in. Only the worker
 * controlling this document can confirm the navigation will reach the server. */
export function authNavigationReady(
  workers: ServiceWorkerContainer | undefined,
  timeout = 10000,
): Promise<boolean> {
  if (!workers) return Promise.resolve(true);
  return new Promise((resolve) => {
    let port: MessagePort | undefined;
    const timer = setTimeout(() => finish(false), timeout);
    function finish(ready: boolean) {
      clearTimeout(timer);
      workers?.removeEventListener("controllerchange", probe);
      port?.close();
      resolve(ready);
    }
    function probe() {
      port?.close();
      const controller = workers?.controller;
      if (!controller) return;
      const channel = new MessageChannel();
      port = channel.port1;
      port.onmessage = (event: MessageEvent<unknown>) => {
        if (controller !== workers?.controller || port !== channel.port1) return;
        const data = event.data;
        if (data && typeof data === "object" && "ready" in data && data.ready === true) finish(true);
      };
      try {
        controller.postMessage({ type: "matrix.auth-navigation" }, [channel.port2]);
      } catch {
        // Replacement can race postMessage. Wait for controllerchange.
      }
    }
    workers.addEventListener("controllerchange", probe);
    probe();
    void workers.getRegistration().then((registration) => registration?.update()).catch(() => {});
  });
}
