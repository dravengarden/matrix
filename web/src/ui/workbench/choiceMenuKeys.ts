import { useContext, useEffect, useRef } from "react";
import type React from "react";
import { focusLayerStore } from "../primitives/KeyScope";
import type { ChoiceMenuAction, ChoiceMenuOption } from "./ChoiceMenu";
import {
  InputPickerKeymapContext,
  inputPickerMotionDelta,
  optionHalfPageSize,
} from "./InputPickerChrome";

/** How long the first `g` of `gg` waits for the second (Vim `timeoutlen`). */
const G_TIMEOUT_MS = 1000;

/** Keys that only modify the next press (`⇧` before `G`): they are not a press of their own. */
const MODIFIER_ONLY_KEYS: ReadonlySet<string> = new Set([
  "Shift",
  "Control",
  "Alt",
  "Meta",
  "CapsLock",
  "AltGraph",
  "Fn",
  "OS",
]);

/** What one key does in an open `ChoiceMenu`. */
export type ChoiceMenuIntent =
  | { readonly kind: "choose"; readonly index: number }
  | { readonly kind: "close" }
  | { readonly kind: "move"; readonly to: "next" | "prev" | "first" | "last" }
  | { readonly kind: "pending-g" }
  | { readonly kind: "none" };

/**
 * The menu's key grammar (FOCUS.md list grammar plus row keys). A key an
 * option or action shows on its row runs that row first — `H` Recovery
 * history beats `h` close — so the key on a row is always the key that runs it.
 */
export function choiceMenuIntent(
  key: string,
  ctx: {
    readonly optionKeys: readonly (string | undefined)[];
    readonly actionKeys: readonly string[];
    readonly cursor: number;
    readonly gArmed: boolean;
  },
): ChoiceMenuIntent {
  const lower = key.length === 1 ? key.toLowerCase() : key;
  const mnemonics = ctx.optionKeys.some((k) => k);
  const optionIndex = mnemonics ? ctx.optionKeys.findIndex((k) => k?.toLowerCase() === lower) : -1;
  if (optionIndex >= 0) return { kind: "choose", index: optionIndex };
  const actionIndex = ctx.actionKeys.findIndex((k) => k.toLowerCase() === lower);
  if (actionIndex >= 0) return { kind: "choose", index: ctx.optionKeys.length + actionIndex };
  if (!mnemonics && /^[1-9]$/.test(key) && Number(key) <= ctx.optionKeys.length)
    return { kind: "choose", index: Number(key) - 1 };
  if (key === "Escape" || key === "h") return { kind: "close" };
  if (key === "j" || key === "ArrowDown") return { kind: "move", to: "next" };
  if (key === "k" || key === "ArrowUp") return { kind: "move", to: "prev" };
  if (key === "G" || key === "End") return { kind: "move", to: "last" };
  if (key === "Home") return { kind: "move", to: "first" };
  if (key === "g") return ctx.gArmed ? { kind: "move", to: "first" } : { kind: "pending-g" };
  if (key === "Enter" || key === "l") return { kind: "choose", index: ctx.cursor };
  return { kind: "none" };
}

/** The list-grammar letters the menu claims: those no row owns as its key. */
export function choiceMenuGrammarClaims(
  options: readonly { readonly key?: string | undefined }[],
  actions: readonly { readonly key: string }[],
): string[] {
  const owned = new Set(
    [...options.map((o) => o.key ?? ""), ...actions.map((a) => a.key)]
      .filter((k) => k.length > 0)
      .map((k) => k.toLowerCase()),
  );
  return ["h", "l", "j", "k"].filter((k) => !owned.has(k));
}

/**
 * While open, the menu owns every bare key (R2-04): nothing leaks to the page
 * behind it (Space must not arm the leader, `x` must not trash a row). Moves
 * repeat; picks and closing never fire twice from a held key; a lone `g`
 * expires after `G_TIMEOUT_MS` and on close.
 */
export function useChoiceMenuKeys<T extends string>({
  layerId,
  cursor,
  setCursor,
  options,
  actions,
  onChange,
  onOpenChange,
  onAction,
}: {
  layerId: string;
  cursor: number;
  setCursor: React.Dispatch<React.SetStateAction<number>>;
  options: readonly ChoiceMenuOption<T>[];
  actions: readonly ChoiceMenuAction[];
  onChange: (next: T) => void;
  onOpenChange: (open: boolean) => void;
  onAction?: ((id: string) => void) | undefined;
}): void {
  /** Time of a pending first `g` of `gg`; `null` when none is pending. */
  const pendingG = useRef<number | null>(null);
  const keymap = useContext(InputPickerKeymapContext);
  useEffect(() => {
    const last = Math.max(0, options.length + actions.length - 1);
    const choose = (index: number): void => {
      const option = options[index];
      const action = actions[index - options.length];
      if (option?.held) return;
      if (option) onChange(option.id);
      else if (action) onAction?.(action.id);
      else return;
      onOpenChange(false);
    };
    const onKeyDown = (event: KeyboardEvent): void => {
      if (focusLayerStore.top()?.id !== layerId || event.defaultPrevented) return;
      const key = keymap ? keymap.shortcutKey(event) : event.isComposing ? null : event.key;
      if (key === null) {
        pendingG.current = null;
        return;
      }
      const motion = keymap?.inputPickerMotionKey(event);
      if (motion) {
        event.preventDefault();
        event.stopImmediatePropagation();
        pendingG.current = null;
        // A visible row mnemonic still wins for bare H/L. The Control
        // aliases always move/select/close regardless of that mnemonic.
        if (motion === "h" || motion === "l") {
          if (!event.repeat) {
            if (motion === "h") onOpenChange(false);
            else choose(cursor);
          }
        } else {
          const row = document.querySelector<HTMLElement>(
            `[data-desktop-focus-layer="${CSS.escape(layerId)}"] [data-choice-menu-cursor]`,
          );
          const halfPage = row?.parentElement ? optionHalfPageSize(row.parentElement, row) : 8;
          const delta = inputPickerMotionDelta(motion, halfPage);
          setCursor((c) => Math.max(0, Math.min(last, c + delta)));
        }
        return;
      }
      if (event.metaKey || event.ctrlKey || event.altKey) return;
      // Tab keeps moving focus; every other bare key belongs to the open menu.
      if (key === "Tab" || (key === "Escape" && event.shiftKey)) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      // A bare modifier (⇧ on the way to `G`) neither acts nor breaks a
      // pending `g`; a held `g` auto-repeating is not `gg` (D-01).
      if (MODIFIER_ONLY_KEYS.has(key)) return;
      if (event.repeat && key === "g") return;
      const now = event.timeStamp || Date.now();
      const gArmed = pendingG.current !== null && now - pendingG.current <= G_TIMEOUT_MS;
      pendingG.current = null;
      const intent = choiceMenuIntent(key, {
        optionKeys: options.map((o) => o.key),
        actionKeys: actions.map((a) => a.key),
        cursor,
        gArmed,
      });
      if (intent.kind === "pending-g") pendingG.current = now;
      else if (intent.kind === "move") {
        setCursor((c) =>
          intent.to === "next"
            ? Math.min(last, c + 1)
            : intent.to === "prev"
              ? Math.max(0, c - 1)
              : intent.to === "first"
                ? 0
                : last,
        );
      } else if (event.repeat) return;
      else if (intent.kind === "choose") choose(intent.index);
      else if (intent.kind === "close") onOpenChange(false);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [layerId, cursor, setCursor, options, actions, onChange, onOpenChange, onAction, keymap]);
}
