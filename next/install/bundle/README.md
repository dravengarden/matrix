# Verified static files

Omit `--bundle` for an ordinary page. For an old-off release with a static
Worker, use the deployment's two different HTTPS origins. Leave the trailing
slash off both. Build from the same web and adapter revision.

```sh
python3 -B next/install/assemble.py --bundle "$ASSET_ORIGIN" "$web" adapter.js page "$generation" "$off_worker" "$live_page" "$page_before"
python3 next/install/check-pages.py page
```

The page names the digests of its own files. `bundle-hashes.json` beside it
names those of all kept releases: the service checks every file against it, and
the worker reads it only when a tab of an earlier release asks for a file that
no stored page names. The worker itself carries no digests.

Script and style files are packed once with Brotli at its highest level, into
`packed/` beside the page. The service and the asset host send these bytes to a
browser that reads them. `packed/hashes.json` names their digests: the service
checks them at each read and sends the plain file if one differs. The browser
still checks the unpacked bytes against the page. Later releases take the packed
files of earlier ones over, so only new files cost time. The build and the
publisher unpack every one of them and compare it with the plain file.

The asset host needs its own small script (`host.js`) for this. Cloudflare packs
by itself, but about a quarter larger, and a header rule alone would pack the
packed file a second time. Each file asked for now counts as one Worker request.
To go back to plain static files, publish the same pages with the publisher from
before `host.js`. The page and the service need no change.

The service still serves the complete page. The browser requests local URLs,
so relative imports, fonts, styles and cache keys never move. The service
worker requests only paths in the service manifest from the second origin,
without credentials, redirects, query strings or referrer. It discards the
remote headers, checks the complete bytes and retries locally after a bad
response. After three seconds without a byte from the host (six if it answered
within the last minute) it also asks locally and takes what is whole first. A
failed host gets a minute to recover. If no
worker controls the page, the browser uses the local service directly.
The service binds the page manifest at startup and hashes each asset read
before replying. Only the worker policy allows connections to the static
origin. Entry scripts and preloads carry browser integrity attributes.

## Security checks before release

An independent reviewer from the other model family must include a security
section before activation. Keep delivery off while any security finding
remains open. Latency and recovery never justify skipping verification.

- The service page and its list carry the same SHA-256 digests. Unknown names
  first restore the stored service shell and check cached bytes, then
  consult the service if necessary. Verified releases refuse unknown names.
  A complete service shell without the bundle switch restores ordinary
  local delivery. A marked shell with a missing table is an error.
- Lazy modules, fonts, cache hits and fallback responses pass through the
  same digest check. The recovery loader also supplies the page digest.
- The publisher admits only declared files with matching bytes. Earlier
  pages cannot extend the set. The publishing identity needs no service
  account, machine access or SSH forwarding. Keep host access independent.
- The browser fixture tests changed, exchanged and previous-release
  script bytes separately. It also requests an unknown executable and a
  lazy font with synthetic credentials, a private query and a session URL.
  The second server rejects these details if they arrive.

An already installed older worker can finish its update from the local
service before the new worker takes control.

The page retains up to 30 previous generations. Pass earlier pages newest
first. Pre-index pages count as one generation each, including their own
carried files. Keep store roots for the last 30 pages.

## Publish before switching the service

Run only on the designated publishing machine with Wrangler on PATH and the
approved profile selected. Use the immutable page directory to be installed.
The live page and earlier pages can also be supplied as additional arguments,
newest first, if already included in the assembled manifest. Use a fresh receipt directory for each release.

```sh
python3 "$repo/next/install/bundle/publish.py" "$ASSET_ORIGIN" "$PAGE_ORIGIN" "$PAGE"
```

The publishing profile needs `account:read`, `zone:read`, `workers_scripts:write`
and `workers_routes:write`. The publisher checks the Worker and custom domain
with that profile. Unless the account already has this exact Worker and
binding in the zone, Google and Cloudflare public DNS must both return
NXDOMAIN without answers for A, AAAA and CNAME. An ambiguous result or
foreign binding stops deployment even with `--allow-existing`. Keep the private `.published-assets.json` creation
receipt between releases. Existing names without an exact receipt require
explicit `--allow-existing` after checking ownership. That flag does not
claim the names for subsequent runs. Serialize publishes and changes to
these names because the checks and Wrangler deploy are separate operations.

The command stages only hashed assets, their packed forms and `host.js`, writes
`SHA256SUMS` outside that tree, deploys and checks every public file. A zero
exit is required before installing the service. On an uncertain deploy, keep
the previous service running and repeat with `--verify-only`: it asks for every
file plain and as a browser does, for some as a browser without Brotli, and for
the packed folder, which must stay unknown. To disable,
assemble a higher generation without the switch. Keep the public files for
clients still running the earlier release.

## Offline checks

```sh
python3 -B next/install/bundle/test_publish.py
python3 -B next/install/bundle/test_host.py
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


Run `bash next/install/bundle/bundle-updates.sh "$web"` to test an installed
release with a waiting successor, both offline and after disabling the bundle.
Chromium stops its worker via CDP. WebKit resets the installed bundle's
volatile state in the test server because it lacks a worker stop command.
