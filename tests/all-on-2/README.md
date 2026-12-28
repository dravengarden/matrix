# Original-page rehearsal

Use only in the disposable installed guest from tests/all-on. The guest stages this
directory in /etc/kit alongside census.cjs, the synthetic signed demo extension
and the stopped historical database fixture. The original GUI and service
adapter are assembled with next/install. No UI source change or live account
is needed. All installation secrets and generated test identities stay out of Git.

The guest runner injects Playwright, the page, its TLS observation log, and a
synthetic peer with read-only evidence helpers. The runner opens the synthetic
account and provisions two browser identities. Its make helper uses the
original Create dialog and Start button. Its at helper opens a session URL.
It controls process cuts outside the page. Each case starts with a clean guest.

- controls.cjs exercises two devices, interruption, provider accounting,
  hold, folder, files, native fork and Settings.
- work.cjs covers the composer, tasks, queue controls and review navigation.
- library.cjs covers message actions, documents, extensions, review and routes.
- person.cjs requires the separate guest-only fake issuer build. The edge
  redirects the local authorization response directly to the test callback.
  The production build never includes that issuer.
- scale.cjs uses service calls only to seed an offline historical fixture and
  to measure the separate read baselines. The visible checks use the page.
  The stopped seed gives each row a distinct searchable title.

Each browser writes controls.json in its private output directory. The driver
continues past individual failures to record the other controls. A completed
guest does not imply acceptance. Read every results entry, its observed
commands, screenshots, provider counts, HTTP errors and console. Buttons in
a hidden drawer can remain in the DOM. Do not infer an action from their
presence. A click without a verified effect is only a click.

For the paired console regression, run from the repository root in the pinned
shell with both distributions built from the same frontend sources.

```sh
nix develop -c bun tests/all-on-2/reload.mjs "$OLD_DIST" "$ASSEMBLED_PAGE"
```

This reuses the parity recordings. It taps the phone composer and reloads
the page in light and dark WebKit contexts. It records the inherited audio
and viewport messages and fails on the bundle-probe access-control error.

For the Replace regression stage replace.cjs in the same kit. The fake
Codex peer delays the reply to slow-source for 15 seconds. The test requires
a named profile and checks the running state both before and after the click.
After the peer finishes it enters two ordinary prompts through the composer
without reopening the session. Only the new session may receive them.

- worker-progress.cjs probes the installed worker with the scripted Codex
  app-server. For plan, hold a turn open after turn/plan/updated with Read
  fixture completed and Check result in progress. Call the probe live and
  after reload. For stopChild use a fresh phone session with one running
  From Codex task. Pass the HTTP edge paths and an interrupts reader. Record
  every turn/interrupt before replying, with s (session), actual and thread
  from the request, expected and owner from the active turn and thread.
  Keep collecting after turn end so a second interrupt cannot be missed.

For terminal.cjs use the guest-only fake issuer and the TLS test edge with WebSocket
forwarding. Enable only in that guest by setting the service terminal list to the
fixture Machine and passing MATRIX_TERMINAL=1 to its resident. Wire test-approval
to the offline issuer as for person.cjs. Both layouts check a stale cookie, a fresh
confirmation, a refused second connection, PTY isolation, Interrupt, End, reload
and the unit's cgroup. Desktop signs out during a background job. Phone cuts the
service during one and checks that restart requires fresh confirmation.
