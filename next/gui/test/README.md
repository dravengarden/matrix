# Two-service GUI browser checks

Run from the repository root in the pinned development shell with the locked
`next` dependencies installed. Supply absolute paths. SERVICE must be the
service executable built with `test-fixture`. DIST contains index.html,
device-proof.js, assets and sw.js. Use a fresh output directory.

```sh
DIST=/path/to/assembled-page SERVICE=/path/to/service RESULTS=/path/to/results \
  OLD_WORKER=/path/to/previous/sw.js nix develop -c bash next/gui/test/run.sh
```

Pass individual cases such as `webkit-phone` or `chromium-desktop` to select
a subset. Both browsers run at both sizes by default, serially. OLD_WORKER
serves the previous controller until the synthetic sign-out. Omit it to
start under the assembled worker. The fake sign-in route returns a marker
page. No identity provider or user account is involved.

For preparation with a pre-assembly shell only, set ADAPTER to an absolute
path to the browser IIFE. This injects the adapter and skips the outage
label checks. The sign-in and draft assertions remain mandatory. CONTRACT
can point to the matching generated TypeScript contract during integration.

The runner uses a private temporary copy of the GUI probe server with
loopback HTTPS, synthetic access and loss controls, a scripted old side
and worker, and the new service's in-memory fixture. It records incoming
submits before any deduplication. Repeated IDs therefore mean repeated
requests. They cannot establish repeated execution. The first new prompt
is accepted before a 502 replaces its response. Each outage includes a
reload, cached history, use of the other side and a check on return.
Keep the immediate reload after the old receipt to expose timing issues.

Screenshots, command logs and failure accessibility snapshots go to RESULTS.
This fixture cannot certify the proxy, joined ledger, actual watch stream,
real old server or a physical phone. Final guest acceptance requires those
assembled inputs and a separate record of which servers ran.

## Used-device guest baseline

Prepare separate persistent Playwright profiles for each browser and viewport
on the same isolated guest origin that will serve the upgrade. Start with the
present release's complete static directory, including its original worker.
Serving the joined web build without the adapter is only a routing control.

1. Use a synthetic person and open the old session. Verify an active controller,
   the release's worker cache, one stored sync dataset and no adapter.
2. Disconnect the old API and socket while retaining static files. Queue a
   unique prompt and type a different draft in the composer. Check that the
   server saw neither, then close the persistent context.
3. Copy the closed directory. Reopen the copy with the old side still away.
   Check the dataset, original worker, composer text and pending prompt in
   IndexedDB. Keep the closed baseline private. A storage-state export alone
   omits the controlling worker and its cache.
4. Use a fresh copy per upgrade attempt. Preserve the origin, person and
   dataset. After switching to the joined page, verify the actual adapter
   and worker generation, both live rows, the draft, and one old queue entry
   for the waiting prompt under its original ID. Compare with a clean profile.
   A cached screen alone cannot prove the connection recovered.
