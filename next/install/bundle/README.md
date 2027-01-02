# Verified page files

Every release puts its page together with `--bundle`. Its files come from the
address of the page alone: from the service, or from the gateway in Guangzhou,
which answers under the same name. Without `--bundle` a page is an ordinary one
that checks nothing. Only tests and development use that.

```sh
python3 -B next/install/assemble.py --bundle "$PAGE_ORIGIN" "$web" adapter.js page "$generation" "$off_worker" "$live_page" "$page_before"
python3 next/install/check-pages.py page
```

`PAGE_ORIGIN` is the page's own HTTPS address without a slash at its end. The
worker starts with a line that names it. The service makes the policy of the
worker from that line: services up to release 43 send a worker without it out
with no policy at all.

The page names the digests of its own files. `bundle-hashes.json` beside it
names those of all kept releases: the service checks every file against it, and
the worker reads it only when a tab of an earlier release asks for a file that
no stored page names. The worker itself carries no digests.

Script and style files are packed once with Brotli at its highest level, into
`packed/` beside the page. `packed/hashes.json` names their digests: the service
checks them at each read and sends the plain file if one differs. In Guangzhou
they lie beside the plain files. The browser still checks the unpacked bytes
against the page. Later releases take the packed files of earlier ones over, so
only new files cost time. The build unpacks every one of them and compares it
with the plain file.

A file is handed to the page only when it is whole and has the right digest.
WebKit waits for ever for a module whose body was cut. If the bytes are wrong,
the worker asks again with `?from=service`: the gateway passes that on, so a
wrong copy there cannot keep the page from opening.

## Security

- The service page and its list carry the same SHA-256 digests. Unknown names
  first restore the stored service shell and check cached bytes, then
  consult the service if necessary. Verified releases refuse unknown names.
  A complete service shell without digests restores ordinary delivery. A
  marked shell with a missing table is an error.
- Lazy modules, fonts, cache hits and the recovery loader pass through the
  same digest check.
- The worker connects to the address of the page and nowhere else.
- Entry scripts and preloads carry browser integrity attributes.

An already installed older worker finishes its update from the service before
the new worker takes control.

The page retains up to 30 previous generations. Pass earlier pages newest
first. Pre-index pages count as one generation each, including their own
carried files. Keep store roots for the last 30 pages.

## Guangzhou

`page.py live` sends the files there before the switch. If that fails, the
release goes on and says so: the gateway asks the service for what it lacks.
`page.py near ID` repeats it.

## The Worker `matrix-app` at Cloudflare

Pages up to release 43 asked it for their files first. Nothing is published
there any more, and a page after them never asks it. Their workers on devices
still do, get a 404 for new files and take them from the service at once. If it
were gone they would do the same, after 3 to 6 seconds of silence at worst, once
a minute. `host.js`, `wrangler.jsonc` and `test_host.py` are its source and go
when it goes. Its publisher is in the history, `publish.py` of `920c66764d`.

It can go when the way back from the live page no longer leads to one that names
it, so from the second page release after this change. Deleting it is the
owner's decision.

## Checks

```sh
python3 -B next/install/test_bundle.py
```

For browser tests set `PAGE_BEFORE` to the page that is installed and `PAGE` to a
page assembled with `--bundle`. In the pinned shell run

```sh
BUNDLE_TEST=1 ROUNDS=1 bash tests/session-choice/select.sh bundle- offline expired ' update'
```

Run `bash next/install/bundle/bundle-updates.sh "$web"` to test an installed
release with a waiting successor, both offline and after disabling the bundle.
Chromium stops its worker via CDP. WebKit resets the installed bundle's
volatile state in the test server because it lacks a worker stop command.
