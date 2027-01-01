# Web migration evidence

Fetch the reference with `git fetch origin main`. Run
`nix develop -c python3 tests/parity/build.py /path/to/parity` from the repository root.
Use a fresh output directory. The report is its sibling `parity.md`.
The reference build uses an archive of the exact resolved commit. The candidate
uses the current checkout, the production adapter and the offline assembler.
For already built pages, run
`nix develop -c bash tests/parity/check.sh OLD_DIST ASSEMBLED_PAGE OUTPUT_DIRECTORY`.
A local `FILTER` regular expression selects a subset for troubleshooting only.

The legacy fixture supplies the browser device stub, WebSocket inventory,
sync patches and bootstrap envelopes. The candidate receives service records
and worker frames. Both read the same recorded worker conversation and form
requests, extended with synthetic history, queue, call and checkout data.
The session list holds every state, three providers, two Machines, three
accounts, a session without a project and unfolded children. The new service
gets internal IDs (`host-one`, `codex-main`) with display names beside them,
the original page gets only the names. `catalog.mjs` builds the provider
catalog of the original from `plugins/`, never from the adapter. It holds what
a page draws, without the sign-in methods of a provider. A capture fails when
a session row lacks the mark of its own provider or when a person can read an
internal ID, also in a hint, so a gap in both pages cannot pass as equal. A
child on a phone has no mark in the original either and is not covered.
`page.test.ts`, `web/readingParts.test.ts`, `web/signIn.test.ts` and
`web/press.test.ts` hold tests of web/src and its wrappers which the original does not have.
Only local fixture data is used. The test clicks the actual controls. If a
settings destination is held, its capture shows the disabled entry point.
The file case opens the source in the Code navigator. Opening the separate
Artifacts work tab on the reference build can trip a duplicate shortcut error.

A phone is a WebKit touch viewport. The keyboard case reduces available
height after typing. It does not run a physical IME. The slow case delays
requests by 150 ms. The offline case cuts the connection with a session open.
The update case starts a fresh context one shell generation behind with the
same assets and checks promotion on reload. Capture both the arrival frame
and the restored conversation. All 148 pairs use fresh browser contexts with
service workers. The pixel counter includes disabled controls and every other
visible difference. Identical dimensions are required.

## Release check

From the repository root, after fetching main, run
`nix develop -c just -f next/justfile release-gate /absolute/fresh/directory`.
This runs the isolated service gate and then checks the Web inventory, builds
both pages, runs every capture and enforces pixel parity. The ordinary Web
build also runs the inventory check. Use a full Git checkout with the
first-parent history of the migration and the fetched reference.

The report still counts every raw difference. The last numeric column
counts changed pixels that also differ when the central disabled opacity
filter is removed in a second capture. No area of the screen is masked.
Any such pixel, incomplete pair or failed interaction blocks release.
The plain comparison command above remains useful for collecting evidence
while the migration is incomplete.

### Native Mac scroll probe

Use a disposable graphical macOS sandbox with screen recording and event
posting permissions. Open `mac-scroll.html` locally in a clean browser.
Compile with `xcrun swiftc tests/parity/mac-scroll.swift -o /tmp/gesture`.
From the automation process, with the test browser in front, run
`/tmp/gesture Chrome size`, then `/tmp/gesture Chrome top /tmp/control 360 -300`.
Use Safari for the other engine. X is relative to the left of the window.
Y is negative relative to the bottom, so browser chrome above the page drops
out. For Matrix use the hit-tested client coordinates `x, y - innerHeight`.
Give each run a fresh filename prefix. Only use synthetic content.

Try the document, then `?area=inner`, then `?area=contain`, `?area=auto`
and `?area=none` with the outer page locked. Add `&bottom` and send
`bottom` for the other end. Compare `&few` and `&inset=60`. Check the
wheel count, starting distance and settled position. Compare content motion
against the frame and border in the numbered images. A whole page can move
with its inner area, and a compositor can move pixels while scrollTop is
clamped. For a reversed transcript, use `top prep` in place of `top PREFIX`
to detach first, wait for older history to settle, then take the recording.
