import { test } from "bun:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup as render } from "react-dom/server";
import type { KvStorage, StorageChange } from "@cowboy/state-store";
import { ToastSurface, toastTone, toastWashOpacity, type ToastVariant } from "./ToastSurface";
import { ToastStack } from "./ToastStack";
import {
  createToastPlacementStore,
  DEFAULT_DESKTOP_TOAST_PLACEMENT,
  DESKTOP_TOAST_PLACEMENTS,
  desktopToastStackStyle,
  TOAST_MAX_WIDTH,
  TOAST_PLACEMENT_KEY,
} from "./toastPlacement";
import { uiSize, uiTokensFor } from "../tokens/designTokens";
import { THEMES, resolvedTheme } from "../themes/registry";
import { composite, compositeColor, contrastRatio, formatColor, parseColor } from "../themes/color";
import { updatePresentation, type UpdatePhase } from "../../desktop/shell/resilienceModel";

const noop = () => {};
const variants = [
  ["error", "status-error", "ErrorOutlineIcon"],
  ["warning", "status-warning", "WarningAmberIcon"],
  ["info", "accent", "InfoOutlinedIcon"],
  ["success", "status-success", "CheckCircleOutlineIcon"],
  ["approval", "accent", "RuleOutlinedIcon"],
  ["action", "accent", "RuleOutlinedIcon"],
] as const;

for (const [variant, palette, icon] of variants) {
  test(`Layer N ${variant} uses the same frosted tinted glass card without a left accent bar`, () => {
    const html = render(h(ToastSurface, { variant, title: "Notice", detail: "Details" }));
    for (const piece of [
      `data-ui-toast="${variant}"`,
      "data-ui-toast-medallion",
      `data-testid="${icon}"`,
      "backdrop-filter:blur(16px) saturate(140%)",
      `border:1px solid var(--cb-${palette}-border)`,
      `background-image:linear-gradient(135deg, color-mix(in oklch, var(--cb-${palette}-solid) 8%, transparent)`,
      "border-radius:8px",
      "box-shadow:var(--cb-shadow-overlay)",
      `min-width:min(${uiSize(260)}, ${TOAST_MAX_WIDTH})`,
      `max-width:${TOAST_MAX_WIDTH}`,
      "Notice",
      "Details",
    ])
      assert.ok(html.includes(piece), `${variant}: missing ${piece}`);
    assert.ok(!html.includes("border-left:3px"), `${variant}: must not render a left accent bar`);
    assert.equal(html.includes('role="alert"'), variant === "error");
  });
}

test("all registered Light/Dark theme washes retain readable text and glyph contrast", () => {
  assert.equal(toastWashOpacity("light"), 0.08);
  assert.equal(toastWashOpacity("dark"), 0.14);
  for (const def of THEMES) {
    const tokens = uiTokensFor(def.appearance, resolvedTheme(def).nested);
    for (const [variant] of variants) {
      const palette = toastTone(variant, tokens);
      const wash = compositeColor(
        palette.solid,
        tokens.surface.elevated,
        toastWashOpacity(def.appearance),
      );
      const label = `${def.id}:${variant}`;
      assert.equal(parseColor(tokens.surface.elevated).a, 1, `${label} opaque base`);
      assert.ok(contrastRatio(tokens.text.primary, wash) >= 4.5, `${label} text`);
      assert.ok(contrastRatio(palette.fg, wash) >= 3, `${label} glyph`);
      if (variant === "error") {
        const pill = formatColor(
          composite(parseColor(palette.bg), parseColor(tokens.surface.elevated)),
        );
        assert.ok(contrastRatio(palette.fg, pill) >= 4.5, `${label} status pill`);
      }
    }
  }
});

for (const variant of ["approval", "action"] as const satisfies readonly ToastVariant[]) {
  test(`${variant} supports persistent rich content, a structured action row and progress`, () => {
    const html = render(
      h(ToastSurface, {
        title: "Decision required",
        variant,
        persistent: true,
        durationMs: 50,
        body: h("dl", null, h("dt", null, "Command"), h("dd", null, "git status")),
        actions: [
          { kind: "primary", label: "Approve", shortcut: "␣A", onClick: noop },
          { kind: "secondary", label: "Details", shortcut: "␣D", onClick: noop },
          { kind: "dismiss", label: "Dismiss", shortcut: "Esc", onClick: noop },
        ],
        progress: 140,
        onDismiss: noop,
      }),
    );
    for (const piece of [
      'data-ui-toast-persistent="true"',
      "data-ui-toast-body",
      "<dt>Command</dt>",
      "git status",
      "data-ui-toast-actions",
      'data-ui-action="primary"',
      'data-ui-action="secondary"',
      'data-ui-action="ghost"',
      'aria-label="Space A"',
      'aria-label="Space D"',
      'aria-label="Esc"',
      'role="progressbar"',
      'aria-valuenow="100"',
    ])
      assert.ok(html.includes(piece), piece);
    assert.equal((html.match(/aria-label="Dismiss"/g) ?? []).length, 1);
  });
}

test("transient notices have an explicit dismissal even beside the primary action", () => {
  const html = render(
    h(ToastSurface, {
      variant: "success",
      title: "Moved to Trash",
      durationMs: 3000,
      onDismiss: noop,
      actions: [{ label: "Undo", kind: "primary", onClick: noop }],
    }),
  );
  assert.ok(!html.includes("data-ui-toast-persistent"));
  assert.ok(html.includes('aria-label="Undo"'));
  assert.ok(html.includes('aria-label="Dismiss"'));
});

test("a plain transient message keeps its dismiss in the compact headline row", () => {
  const html = render(
    h(ToastSurface, {
      variant: "info",
      title: "Copied",
      durationMs: 3000,
      onDismiss: noop,
    }),
  );
  assert.ok(html.includes('aria-label="Dismiss"'));
  assert.ok(!html.includes("data-ui-toast-actions"));
});

test("all toast actions are control-radius chips, including inline and rich dismissals", () => {
  for (const actions of [
    [{ label: "Retry", kind: "primary", onClick: noop }],
    [
      { label: "Undo", kind: "primary", onClick: noop },
      { label: "Undo history", kind: "secondary", onClick: noop },
    ],
  ] as const) {
    const html = render(
      h(ToastSurface, { variant: "warning", title: "Notice", actions, onDismiss: noop }),
    );
    assert.match(html, /border-radius:6px/);
    assert.doesNotMatch(html, /border-radius:999px/);
    assert.match(html, /aria-label="Dismiss"/);
  }
});

test("a foreign key claim dims only the action's cap, while blocked actions always dim it", () => {
  const paint = (shortcutState: "available" | "active" | "inactive", pending = false) =>
    render(
      h(ToastSurface, {
        variant: "success",
        title: "Moved to Trash",
        actions: [
          {
            label: "Undo",
            kind: "primary",
            shortcut: "Ctrl+Z",
            shortcutState,
            pending,
            onClick: noop,
          },
        ],
      }),
    );
  assert.match(paint("available"), /aria-label="Ctrl\+Z" data-shortcut-state="available"/);
  const inactive = paint("inactive");
  assert.match(inactive, /aria-label="Ctrl\+Z" data-shortcut-state="inactive"/);
  assert.doesNotMatch(inactive, /<button[^>]*\sdisabled=""/);
  const pending = paint("active", true);
  assert.match(pending, /aria-label="Ctrl\+Z" data-shortcut-state="inactive"/);
  assert.match(pending, /<button[^>]*\sdisabled=""/);
});

function memoryStorage(): KvStorage {
  const values = new Map<string, string>();
  return {
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => {
      values.set(key, value);
    },
    removeItem: (key) => {
      values.delete(key);
    },
  };
}

test("Desktop placement defaults to bottom-left and persists/reactively publishes every edge", () => {
  const storage = memoryStorage();
  const store = createToastPlacementStore(storage);
  assert.equal(store.get(), DEFAULT_DESKTOP_TOAST_PLACEMENT);
  assert.equal(store.get(), "bottom-left");
  const seen: string[] = [];
  const stop = store.subscribe(() => seen.push(store.get()));
  try {
    for (const { id } of DESKTOP_TOAST_PLACEMENTS.slice(1)) {
      store.set(id);
      assert.equal(storage.getItem(TOAST_PLACEMENT_KEY), id);
      assert.equal(createToastPlacementStore(storage).get(), id);
    }
    store.set("bottom-left");
    assert.deepEqual(seen, ["bottom-right", "top-center", "top-right", "bottom-left"]);
    assert.equal(createToastPlacementStore(storage).get(), "bottom-left");
  } finally {
    stop();
    store.dispose();
  }
});

test("placement follows external storage changes, rejects invalid bytes and works without persistence", () => {
  const storage = memoryStorage();
  storage.setItem(TOAST_PLACEMENT_KEY, "center");
  let publish: ((event: StorageChange) => void) | undefined;
  const store = createToastPlacementStore(storage, {
    subscribe(listener) {
      publish = listener;
      return () => {
        publish = undefined;
      };
    },
  });
  assert.equal(store.get(), "bottom-left");
  const seen: string[] = [];
  const stop = store.subscribe(() => seen.push(store.get()));
  storage.setItem(TOAST_PLACEMENT_KEY, "top-right");
  publish?.({ key: TOAST_PLACEMENT_KEY, storageArea: storage });
  storage.removeItem(TOAST_PLACEMENT_KEY);
  publish?.({ key: TOAST_PLACEMENT_KEY, storageArea: storage });
  assert.deepEqual(seen, ["top-right", "bottom-left"]);
  stop();
  assert.equal(publish, undefined);
  store.dispose();

  const volatile = createToastPlacementStore({
    ...storage,
    setItem: () => {
      throw new Error("storage denied");
    },
  });
  volatile.set("bottom-right");
  assert.equal(volatile.get(), "bottom-right");
  volatile.dispose();
});

test("stack clears both chrome bands, grows away from its anchor and stays below the leader", () => {
  const left = desktopToastStackStyle("bottom-left");
  const right = desktopToastStackStyle("bottom-right");
  const center = desktopToastStackStyle("top-center");
  const topRight = desktopToastStackStyle("top-right");
  assert.equal(left.left, "0px");
  assert.equal(left.padding, "12px");
  assert.equal(left.flexDirection, "column-reverse");
  assert.match(String(left.bottom), /--matrix-desktop-status-clearance/);
  assert.equal(left.pointerEvents, "none");
  assert.equal(left.gap, uiSize(6));
  assert.equal(right.right, "0px");
  assert.equal(right.left, "auto");
  assert.equal(right.alignItems, "flex-end");
  assert.equal(center.left, "50%");
  assert.equal(center.transform, "translateX(-50%)");
  assert.equal(center.bottom, "auto");
  assert.equal(center.flexDirection, "column");
  assert.notEqual(topRight.top, "auto");
  assert.equal(topRight.right, "0px");
  assert.match(String(topRight.maxHeight), /100dvh.*--matrix-desktop-status-clearance/);
  const html = render(
    h(
      ToastStack,
      null,
      h(ToastSurface, { variant: "error", title: "Offline" }),
      h(ToastSurface, { variant: "success", title: "Saved" }),
    ),
  );
  assert.equal((html.match(/data-ui-toast-stack=/g) ?? []).length, 1);
  assert.match(html, /data-ui-toast-placement="bottom-left"/);
  const z = /z-index:(\d+)/.exec(html);
  assert.ok(z && Number(z[1]) < 1302);
});

test("update headlines contain human copy for every phase, never a bundle asset path", () => {
  const version = "/assets/main-CU_zI0Zg.js";
  for (const phase of [
    "downloading",
    "countdown",
    "held",
    "manual",
    "failed",
    "rejected",
    "native",
  ] as const satisfies readonly UpdatePhase[]) {
    const presentation = updatePresentation({ phase, version, reload: noop });
    assert.doesNotMatch(presentation.title, /\/assets\/|\.js/);
    assert.doesNotMatch(presentation.detail, /\/assets\/|\.js/);
    if (phase === "held" || phase === "manual" || phase === "countdown") {
      assert.equal(presentation.title, "New version ready");
    }
  }
});
