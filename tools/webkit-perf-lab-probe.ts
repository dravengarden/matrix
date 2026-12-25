/** Page side of webkit-perf-lab. Install before React loads.
 *
 * `arm(event)` records every commit and frame after the next trusted `event`
 * until the page has been quiet for ten frames. With `attribute` set, each
 * commit also names its starts: function components that rendered while their
 * parent did not, with the index of the state or store hook that changed
 * (`Transcript#12`), or `(context)` when only a context value did.
 */
export const commitProbeScript = `
(() => {
  const SETTLED_FRAMES = 10, LIMIT_MS = 1500;
  let run;
  const nameOf = (fiber) => {
    const t = fiber.type;
    return t?.displayName || t?.name || t?.render?.displayName || t?.render?.name || t?.type?.name || "anonymous";
  };
  const changedHook = (next, prev) => {
    let a = next.memoizedState, b = prev.memoizedState;
    for (let i = 0; a && b; a = a.next, b = b.next, i++) {
      if (a.queue && !Object.is(a.memoizedState, b.memoizedState)) return "#" + i;
    }
    return "(context)";
  };
  // A subtree React did not visit keeps its child pointer, so stale fibers of
  // earlier commits are never read.
  const startsOf = (root) => {
    const starts = new Map(), stack = [[root.current, false]];
    while (stack.length) {
      const [fiber, under] = stack.pop(), prev = fiber.alternate;
      if (!prev || fiber.child === prev.child) continue;
      for (let child = fiber.child; child; child = child.sibling) {
        const old = child.alternate;
        const rendered = [0, 11, 15].includes(child.tag) && (child.flags & 1) !== 0;
        if (rendered && old && !under) {
          const name = nameOf(child) + changedHook(child, old);
          starts.set(name, (starts.get(name) ?? 0) + 1);
        }
        stack.push([child, under || rendered]);
      }
    }
    return [...starts].map(([name, n]) => (n > 1 ? n + "x " : "") + name);
  };
  const lab = globalThis.__lab = {
    attribute: false,
    result: undefined,
    arm(event) {
      lab.result = undefined;
      globalThis.addEventListener(event, () => {
        const began = performance.now();
        const current = run = { began, commits: [], frames: [] };
        let quiet = 0, seen = 0;
        const frame = () => {
          current.frames.push(performance.now() - began);
          quiet = current.commits.length === seen ? quiet + 1 : 0;
          seen = current.commits.length;
          if (quiet < SETTLED_FRAMES && performance.now() - began < LIMIT_MS) return requestAnimationFrame(frame);
          run = undefined;
          lab.result = { commits: current.commits, frames: current.frames };
        };
        requestAnimationFrame(frame);
      }, { once: true, capture: true });
    },
  };
  globalThis.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
    supportsFiber: true,
    inject() { return 1; },
    onCommitFiberRoot(_id, root) {
      if (!run) return;
      const commit = { at: performance.now() - run.began, beforeFrame: run.frames.length === 0 };
      run.commits.push(commit);
      if (lab.attribute) commit.starts = startsOf(root);
    },
    onCommitFiberUnmount() {},
  };
})()
`;
