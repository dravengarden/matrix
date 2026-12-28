# Combined rehearsal

These scenarios belong to the disposable installed-program guest. They use
the guest's Playwright driver, synthetic browser grants, fake provider logs
and control socket. The driver and release paths stay in the private test
kit. Do not point this at a deployed system.

Merge `choice.json` into the guest configuration once, after the driver
creates the disposable identities, local paths, push key, provider packages
and project named `demo` on Machine `fixture`. Keep this file unchanged
across both restarts. It is a set of test offers, never installation defaults.

- Run `day.cjs` with each layout as the primary device. The driver supplies
  the page, the other browser engine, and the authenticated guest API.
  Create and the first send use the visible controls. Remaining actions use
  a mix of the page adapter, settings controls and direct service requests.
  Only reads retry on checkout contention. The fake provider log is the
  delivery evidence. A timeout or an unknown outcome fails the step.
- Before forking, narrow calls to Codex, cap calls per turn at four and
  disable memory tools and recall. Read the saved policy on the source,
  fork and replacement. The selection review still needs an allowed call.
- Inspect `steps.json` and `observations.json` even on failure. The latter
  records browser errors, HTTP refusals, provider counts, request durations
  in milliseconds and service memory in KiB. Keep transport interruptions
  from the two deliberate cuts separate from application failures.
- The packaged run checks refusal of a stale sign-out. The additional
  fake-issuer run supplies `approve` to exercise fresh sign-in, sign-out
  everywhere and both browsers' subsequent loss of access.
- Run `scale.cjs` in a new guest. Its offline control stops the Machine.
  The scale control stops the service before `scale.py` inserts 400 synthetic
  events per empty session. Restart before measuring. Search scans all
  transcript pages on the client. First load ends at visible transcript text.
  Other measurements have five samples in `scale.json`.

Run the count checks from the repository root with
`nix develop -c bun test ./tests/all-on/census.test.js`.
