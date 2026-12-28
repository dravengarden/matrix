# Verified static files

Omit `--bundle` for an ordinary page. For an old-off release with a static
Worker, use the deployment's two different HTTPS origins. Leave the trailing
slash off both. Build from the same web and adapter revision.

```sh
python3 -B next/install/assemble.py --bundle "$ASSET_ORIGIN" "$web" adapter.js page "$generation" "$off_worker" "$live_page" "$page_before"
python3 next/install/check-pages.py page
```

The service still serves the complete page. The browser requests local URLs,
so relative imports, fonts, styles and cache keys never move. The service
worker requests only paths in the service manifest from the second origin,
without credentials, redirects, query strings or referrer. It discards the
remote headers, checks the complete bytes and retries locally after a bad
response or three seconds. A failed host gets a minute to recover. If no
worker controls the page, the browser uses the local service directly.
An already installed older worker can finish its update from the local
service before the new worker takes control.

The page retains up to 30 previous generations. Pass earlier pages newest
first. Pre-index pages count as one generation each, including their own
carried files. Keep store roots for the last 30 pages.

## Publish before switching the service

Run only on the designated publishing machine with Wrangler on PATH and the
approved profile selected. Use the immutable page directory to be installed.
The live page and earlier pages can also be supplied as additional arguments,
newest first. Use a fresh receipt directory for each release.

```sh
python3 "$repo/next/install/bundle/publish.py" "$ASSET_ORIGIN" "$PAGE_ORIGIN" "$PAGE"
```

The command stages only hashed assets and the header rules, writes
`SHA256SUMS` outside that tree, deploys and checks every public file. A zero
exit is required before installing the service. On an uncertain deploy, keep
the previous service running and repeat with `--verify-only`. To disable,
assemble a higher generation without the switch. Keep the public files for
clients still running the earlier release.

## Offline checks

```sh
python3 -B next/install/bundle/test_publish.py
python3 -B next/install/test_bundle.py
```

For browser tests assemble with `--bundle https://localhost:34871`.
Set PAGE_BEFORE to the previous installed page and PAGE to this test page.
In the pinned shell run

```sh
BUNDLE_TEST=1 ROUNDS=1 bash tests/session-choice/select.sh bundle- offline expired ' update'
```

The second TLS server checks for cookies, credentials, referrers and unexpected
paths. The two speed cases use a shared 100,000 byte/s gzip link with 300 ms
latency for the service and a fast local static server. Times are from
navigation start to the browser's paint entries and to the editor and
selected history both being visible.
