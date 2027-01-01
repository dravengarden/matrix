import { type ComponentType, type ReactNode, useEffect, useState } from "react";

// A Suspense fallback may hold an already downloaded reader for another
// 300 ms. Share the import, but publish arrival directly to mounted readers.
export function whenReady<P extends object>(
  load: () => Promise<ComponentType<P>>,
  fallback: (props: P) => ReactNode,
) {
  let pending: Promise<ComponentType<P>> | undefined;
  let loaded: ComponentType<P> | undefined;
  function start() {
    return pending ??= load().then(page => loaded = page);
  }
  function Reader(props: P) {
    const [Page, setPage] = useState(() => loaded);
    useEffect(() => {
      if (Page) return;
      let current = true;
      void start().then(
        page => { if (current) setPage(() => page); },
        error => { if (current) setPage(() => { throw error; }); },
      );
      return () => { current = false; };
    }, [Page]);
    return Page ? <Page {...props} /> : fallback(props);
  }
  return Object.assign(Reader, { start });
}
