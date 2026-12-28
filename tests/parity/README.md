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
Only local fixture data is used. The test clicks the actual controls. If a
settings destination is held, its capture shows the disabled entry point.
The file case opens the source in the Code navigator. Opening the separate
Artifacts work tab on the reference build can trip a duplicate shortcut error.

A phone is a WebKit touch viewport. The keyboard case reduces available
height after typing. It does not run a physical IME. The slow case delays
requests by 150 ms. The offline case cuts the connection with a session open.
The update case starts a fresh context one shell generation behind with the
same assets and checks promotion on reload. Every case uses a fresh browser context with
service workers. The pixel counter includes disabled controls and every other
visible difference. Identical dimensions are required.
