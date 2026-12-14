import { test } from "bun:test";
import assert from "node:assert/strict";
import { relevantLayerMutation } from "../desktopLayerFocusStore";

test("[ci-count] focus observer skips CM6, transcript and CSS variable changes before layer selectors", () => {
  let matches = 0;
  let queries = 0;
  class Target {
    constructor(
      readonly region = "",
      readonly style = "",
    ) {}
    closest(selector: string) {
      return this.region && selector.split(", ").includes(this.region) ? this : null;
    }
    matches() {
      matches++;
      return false;
    }
    querySelector() {
      queries++;
      return null;
    }
    getAttribute() {
      return this.style;
    }
  }
  const original = Object.getOwnPropertyDescriptor(globalThis, "Element");
  try {
    Object.defineProperty(globalThis, "Element", { configurable: true, value: Target });
    const children = (region: string) =>
      relevantLayerMutation({}, [], {
        type: "childList",
        target: new Target(region),
        addedNodes: [new Target()],
        removedNodes: [new Target()],
      });
    for (const region of [".cm-content", "[data-transcript-message-body]"]) {
      assert.equal(children(region), false);
      assert.deepEqual([matches, queries], [0, 0]);
    }
    const style = (value: string) => {
      const target = new Target("", value);
      return relevantLayerMutation({}, [target], {
        type: "attributes",
        attributeName: "style",
        target,
        oldValue: "display: block; --offset: 10px;",
      });
    };
    assert.equal(style("display: block; --offset: 20px; --inset: 3px;"), false);
    assert.deepEqual([matches, queries], [0, 0]);
    assert.equal(children(""), false);
    assert.deepEqual([matches, queries], [2, 2]);
    assert.equal(style("display: none; --offset: 20px;"), true);
  } finally {
    if (original) Object.defineProperty(globalThis, "Element", original);
    else Reflect.deleteProperty(globalThis, "Element");
  }
});
