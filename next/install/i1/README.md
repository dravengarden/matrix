# One-origin guest

This directory contains a test fixture only. The install output does not
include or activate its Caddy configuration. The installation writer owns
the eventual host rules.

Run `python3 next/install/i1/paths.py "$old_checkout" > "$scratch/routes.json"`
against the old source revision under review. Pass that JSON file as a
Nix path to `import ./next/install/i1/guest.nix { inherit pkgs installation legacyPaths; }`.
This NixOS test uses a checked installation and its synthetic sign-in
fixture. The route scan collects literal registrations, agent control
paths and public Machine constants. Each pattern gets a request through
Caddy with an example identifier. It is a source check against collisions,
not execution of the old server. Revisit the scan if route construction changes.
To exercise a candidate before packaging, pass `service` as an
absolute Nix store executable with the candidate's runtime tools. The
guest initializes a disposable ledger with the supplied installation and
then runs the candidate on it. The test creates its own certificate,
credentials and temporary keys. It needs no issuer or provider.

One TLS listener preserves the incoming Host, Origin and query. The old
stand-in serves the GUI paths and echoes a WebSocket message on `/ws`.
The new listener first records exactly which cookies arrived and sends
a watch notice while withholding the second until the client reads the
first. The real service then occupies the same port under systemd. The
test exercises an authenticated list, signed-out requests, an unavailable
issuer, a refused callback, a foreign origin and clearing the session.
It also stops each side independently. Requests for a missing side must
fail there, without fallback.

Keep both new cookies on the new side only. Preserve duplicate names so
sign-in can reject ambiguity. Route `/v1/*` and exactly `/auth/sign-in`,
`/auth/callback` and `/auth/sign-out` to the service. The two scoped
paths are `/accounts/{scope}/v1/commands` and `/accounts/{scope}/v1/account`.
The scope follows the service rule of 1–48
ASCII letters, digits, underscores or hyphens. No other account paths
move. For negative controls, omit either scoped route, direct all traffic
to the old stand-in or remove the Cookie filters in a disposable copy.

A browser with the installed service worker, issuer registration for an
additional origin, live session translation and a real watch producer
belong to the joined tests. This guest does not prove those properties.
