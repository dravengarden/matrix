import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { BrowserProductTheme } from "../browserProductTheme";
import { ProductAuthGate } from "../auth/ProductAuthGate";
import { SurfaceScope } from "../surface/SurfaceProfile";
import { classifySurface } from "../surface/profile";
import { SettingsShell } from "../SettingsShell";
import { resources } from "../settings/ResourceCards";
import { PlacementSummary } from "./AgentPicker";
import { postCreateSession } from "../sessions/createSessionSubmit";

export async function runResourceChecks() {
  const original = globalThis.fetch;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const state = installFixture();
  const { keys } = state;
  async function wait(check: () => boolean, message: string) {
    for (let i = 0; i < 120; i++) {
      if (check()) return;
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    throw new Error(message + " " + document.body.innerText.slice(0, 600));
  }
  try {
    for (const desktop of [true, false]) {
      const profile = classifySurface({
        finePointer: desktop,
        hover: desktop,
        tabletWidth: desktop,
        touchCapable: !desktop,
        desktopHost: desktop,
      });
      flushSync(() =>
        root.render(
          <BrowserProductTheme>
            <SurfaceScope profile={profile}>
              <ProductAuthGate>
                <SettingsShell
                  key={String(desktop)}
                  open
                  initialTab={desktop ? "integration" : "settings"}
                  initialSection="agent"
                  themeMode="light"
                  onClose={() => {}}
                  onSetThemeMode={() => {}}
                />
              </ProductAuthGate>
            </SurfaceScope>
          </BrowserProductTheme>,
        ),
      );
      const buttons = () =>
        Array.from(
          document.querySelectorAll<HTMLButtonElement>(
            desktop ? "[data-settings-section]" : "[data-mobile-settings-route]",
          ),
        );
      await wait(
        () => resources.every((r) => buttons().some((el) => el.textContent?.includes(r.label))),
        "missing resource destinations " + desktop,
      );
      if (desktop)
        await wait(
          () => document.body.innerText.includes("Fixture skill"),
          "legacy integration link",
        );
      if (
        desktop &&
        !document.querySelector('button[data-settings-shortcut="x"][aria-pressed="true"]')
      )
        throw new Error("Missing resource shortcut");
      state.throttle = desktop ? "detail" : "facet";
      buttons()
        .find((el) => el.textContent?.includes("Automations"))!
        .click();
      await wait(() => document.body.innerText.includes("Fixture automation"), "automation index");
      Array.from(document.querySelectorAll("button"))
        .find((b) => b.textContent?.includes("Fixture automation"))!
        .click();
      if (desktop) await wait(() => document.body.innerText.includes("Retry in"), "detail retry");
      await wait(
        () => document.body.innerText.includes("revision · 4"),
        "read selected definition",
      );
      Array.from(document.querySelectorAll("button"))
        .find((b) => b.textContent === "bindings")!
        .click();
      if (!desktop) await wait(() => document.body.innerText.includes("Retry in"), "facet retry");
      await wait(() => document.body.innerText.includes("observation-4"), "open facet");
      state.throttle = "facet";
      Array.from(document.querySelectorAll("button"))
        .find((b) => b.textContent === "Next bindings")!
        .click();
      await wait(() => document.body.innerText.includes("Retry in"), "next bindings throttled");
      await wait(
        () => document.body.innerText.includes("page-two-4"),
        "retry kept bindings cursor",
      );
      state.revision = 5;
      globalThis.dispatchEvent(new Event("cowboy:agents-updated"));
      await wait(
        () =>
          document.body.innerText.includes("revision · 5") &&
          document.body.innerText.includes("observation-5") &&
          !document.body.innerText.includes("observation-4"),
        "stale detail",
      );
      state.hidden = true;
      globalThis.dispatchEvent(new Event("cowboy:agents-updated"));
      await wait(
        () =>
          !document.body.innerText.includes("revision · 5") &&
          !document.body.innerText.includes("observation-5"),
        "hidden detail",
      );
      state.hidden = false;
      state.revision = 4;
      flushSync(() => root.render(null));
    }
    checkLabels(root, host);
    const submit = () =>
      postCreateSession({
        separate: true,
        idempotencyKey: "one",
        payload: {
          agent_id: "demo",
          agent_revision: 3,
          machine_id: "hawk",
          cwd: "repo",
          runtime_machine_id: "ovh",
          folder_id: "",
          context_sources: [],
          initial_prompt: undefined,
        },
      });
    const error = await submit().then(() => "", String);
    if (!error.includes("Placement changed") || keys.length !== 1)
      throw new Error("conflict replayed");
    state.lost = true;
    if ((await submit()).session_id !== "single" || keys.join() !== "one,one,one")
      throw new Error("operation receipt lost");
  } finally {
    flushSync(() => root.unmount());
    host.remove();
    globalThis.fetch = original;
  }
}

function checkLabels(root: ReturnType<typeof createRoot>, host: HTMLElement) {
  for (const runtime of ["hawk", "ovh"]) {
    flushSync(() =>
      root.render(
        <BrowserProductTheme>
          <PlacementSummary
            placement={{
              machineName: (id) => id,
              agentInstallation: () => undefined,
              preview: { ready: true, machine_id: "hawk", runtime_machine_id: runtime },
            }}
          />
        </BrowserProductTheme>,
      ),
    );
    if (!host.innerText.includes(runtime === "hawk" ? "Colocated" : "Split"))
      throw new Error("Incorrect placement");
  }
}

function installFixture() {
  const keys: string[] = [];

  const state = { revision: 4, throttle: "", hidden: false, lost: false, keys };
  let deadline = 0;
  let throttled = false;
  globalThis.fetch = async (input, init) => {
    const { revision, hidden, lost } = state;
    const path = String(input).split("?")[0];
    if (path === "/api/auth/status")
      return Response.json({
        product_capabilities: ["cards_query_v1", "agent_placement_v1"],
        setup_required: false,
        providers: [],
        registration: { enabled: false, mode: "disabled", accepts_registration: false },
        host_plugins: [],
        me: { account: "Context", role: "owner", user_id: "context-fixture" },
      });
    if (path === "/api/sync/dataset")
      return Response.json({
        schema: "dravengarden.cowboy.product-sync-dataset/v1",
        dataset_id: "dataset-" + "c".repeat(64),
        database_version: 2,
        user_id: "context-fixture",
      });
    if (path === "/api/cards/query") {
      const query = JSON.parse(String(init?.body));
      if (
        (query.describe && !throttled) ||
        (query.ref && state.throttle === (query.facet ? "facet" : "detail"))
      ) {
        state.throttle = "";
        throttled = true;
        deadline = Date.now() + 1000;
        return new Response(null, { status: 429, headers: { "retry-after": "1" } });
      }
      if (Date.now() < deadline) throw new Error("Early discovery retry");
      if (query.ref && hidden) return Response.json({ error: "not_found" });
      if (query.facet)
        return Response.json({
          data: { marker: (query.cursor === "page-two" ? "page-two-" : "observation-") + revision },
          next: query.cursor ? undefined : "page-two",
          rev: String(revision),
          view_rev: "view-" + revision,
        });
      const row = {
        ref: query.ref ?? query.from + ":demo",
        name: "Fixture " + query.from,
        state: "ok",
        rev: String(revision),
        view_rev: "view-" + revision,
        facets: { bindings: { rev: String(revision) } },
        facts: { revision },
      };
      return Response.json(
        query.describe
          ? "agent account machine workspace route skill policy_profile mcp_server automation"
          : query.ref
            ? row
            : { items: [row] },
        { headers: { "matrix-agent-placement": "1" } },
      );
    }
    if (path === "/api/sessions") {
      const headers = new Headers(init?.headers);
      keys.push(headers.get("idempotency-key") ?? "");
      if (!lost) return Response.json({ error: "placement_changed" }, { status: 409 });
      if (headers.get("matrix-receipt-only") !== "1") throw new TypeError("Response lost");
      return Response.json({ session_id: "single" });
    }
    return new Response(null, { status: 404 });
  };
  return state;
}
