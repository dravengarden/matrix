import { Compartment, type Extension } from "@codemirror/state";
import {
  Decoration,
  type DecorationSet,
  EditorView,
  type Rect,
  ViewPlugin,
  WidgetType,
} from "@codemirror/view";
import { inlineHintCoordsAt, promptSuggestionVisible } from "./promptSuggestionExtension";

export interface DynamicPlaceholderController {
  /** Extension slot to include once in the memoized CM6 extension list. */
  extension: (initialText: string) => Extension;
  /** Apply or defer a placeholder text change without rebuilding sibling plugins. */
  sync: (view: EditorView | null | undefined, nextText: string) => void;
}

class EmptyPlaceholderWidget extends WidgetType {
  constructor(readonly text: string) {
    super();
  }

  override eq(other: EmptyPlaceholderWidget): boolean {
    return other.text === this.text;
  }

  toDOM(): HTMLElement {
    const wrap = document.createElement("span");
    wrap.className = "cm-placeholder";
    wrap.style.pointerEvents = "none";
    wrap.appendChild(document.createTextNode(this.text));
    wrap.setAttribute("aria-hidden", "true");
    return wrap;
  }

  override coordsAt(dom: HTMLElement): Rect | null {
    return inlineHintCoordsAt(dom);
  }

  override ignoreEvent(): boolean {
    return false;
  }
}

/** Omit the placeholder widget while a prompt suggestion occupies offset 0.
 *  Hiding `.cm-placeholder` via CSS `display: none` leaves a zero-rect
 *  uneditable widget first in `.cm-line`, which makes `coordsAtPos(0)` return
 *  null and causes WebKit to drop the painted Insert caret. */
function emptyPlaceholderExtension(text: string): Extension {
  const widget = text
    ? Decoration.set([
        Decoration.widget({ widget: new EmptyPlaceholderWidget(text), side: 1 }).range(0),
      ])
    : Decoration.none;
  const plugin = ViewPlugin.fromClass(
    class {
      constructor(readonly view: EditorView) {}
      get decorations(): DecorationSet {
        return this.view.state.doc.length > 0 || promptSuggestionVisible(this.view.state)
          ? Decoration.none
          : widget;
      }
    },
    { decorations: (v) => v.decorations },
  );
  return text ? [plugin, EditorView.contentAttributes.of({ "aria-placeholder": text })] : plugin;
}

/**
 * Keeps CM6's placeholder in its own Compartment so dynamic placeholder
 * transitions (e.g. a starting session becoming ready, or agent-context switch)
 * never trigger a full `@uiw/react-codemirror` `StateEffect.reconfigure` that
 * destroys sibling ViewPlugins or aborts an active CJK IME composition.
 */
export function createDynamicPlaceholderController(): DynamicPlaceholderController {
  const compartment = new Compartment();
  let desiredText = "";
  let appliedText = "";
  let activeView: EditorView | null = null;
  let flushScheduled = false;

  const applyIfIdle = (view: EditorView | null | undefined): void => {
    if (!view || view !== activeView || view.composing) return;
    if (appliedText === desiredText) return;
    appliedText = desiredText;
    view.dispatch({
      effects: compartment.reconfigure(emptyPlaceholderExtension(appliedText)),
    });
  };

  const scheduleFlush = (view: EditorView): void => {
    if (flushScheduled) return;
    flushScheduled = true;
    queueMicrotask(() => {
      flushScheduled = false;
      applyIfIdle(view);
    });
  };

  return {
    extension: (initialText: string): Extension => {
      desiredText = initialText;
      appliedText = initialText;
      return [
        compartment.of(emptyPlaceholderExtension(initialText)),
        ViewPlugin.define((view) => {
          activeView = view;
          if (appliedText !== desiredText && !view.composing) {
            scheduleFlush(view);
          }
          return {
            update: (update): void => {
              if (!update.view.composing && appliedText !== desiredText) {
                scheduleFlush(update.view);
              }
            },
            destroy: (): void => {
              if (activeView === view) activeView = null;
            },
          };
        }),
        EditorView.domEventHandlers({
          compositionend: (_event, view) => {
            if (appliedText !== desiredText) scheduleFlush(view);
            return false;
          },
        }),
      ];
    },
    sync: (view: EditorView | null | undefined, nextText: string): void => {
      desiredText = nextText;
      applyIfIdle(view);
    },
  };
}
