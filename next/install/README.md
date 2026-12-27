# Matrix service installation

Assemble the Linux package with `pkgs.callPackage ./next/install { inherit package page session; }`.
Use the checked Rust output for `package`, the same revision's built web
directory for `page`, and the staged session Pack directory for `session`.
Use immutable store inputs. The install output reuses the binaries, includes
the page, session Pack, replay data and Codex manifest, and contains no
operator secrets. Test it with `import ./next/install/guest.nix { inherit pkgs installation; }`.
Here `installation` is the assembled output. The guest uses synthetic data.

## Before first start

1. Pin the installation and its closure. Install the files in
   `lib/sysusers.d` and `lib/systemd/system` through the system manager,
   run systemd-sysusers and reload systemd. Use the dedicated service user.
2. Start from `share/matrix-next/service.example.json`. Fill all placeholders
   privately. Replace the three zero counters with the registration values.
   Check the digests in `share/matrix-next/digests` against the approved
   artifacts and compare the provider with the program installed on the
   Machine. The template deliberately omits account admission. It can serve
   the page and accept enrollment once configured. For work, also supply the
   private account policy and placement described in the service README.
3. Provision root-only `/etc/matrix-next` (0700) with `service.json` and the
   matching issuer export `signin-key.json` (0600). Keep the credential path
   inside the JSON as shipped. Never put these files in the package or store.
4. For a **new installation only**, install the packaged `init.conf` from
   `share/matrix-next` as `/run/systemd/system/matrix-next.service.d/init.conf`.
   Reload systemd and start `matrix-next.service` once. Remove that temporary
   drop-in and reload systemd before normal startup. Stop and investigate any
   failure. Never initialize on restore or discard a witness.
5. Enable and start `matrix-next.service` and `matrix-next-backup.timer`.
   Set Caddy's `PUBLIC_NAME` to the configured HTTPS name and use the supplied
   Caddyfile on the same machine. Both client idle and upstream keepalive
   limits are 60 seconds. Preserve Host and WebSocket upgrades. Keep access
   and error logs containing callback queries or authorization headers off.
   Check the page, `/healthz`, the review block and local backup time.

## Operations

The service copies the ledger at startup and hourly. Every five minutes the
timer checks for a completed copy less than 65 minutes old. If overdue it
requests a backup via SIGUSR1 from the running service. It never starts an
offline service. A blocked ledger skips copies. Confirm completion using
`last_backup_ms`, including after a manual SIGUSR1 before an upgrade.

Only export completed `backups/ledger-without-witness-*.sqlite` files.
Manage encryption, off-site transfer and retention separately. Keep witness,
Machine registry and spent-token records apart from the ledger. Never back
up the sign-in directory. Start with empty sign-in state on restore and
follow the ledger review procedure before allowing sends. A restart or
upgrade uses the normal unit without the initialization drop-in. Recheck
the approved paths and digests before changing the private configuration.
