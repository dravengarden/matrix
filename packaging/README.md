# Matrix Machine Packaging Templates

Canonical Matrix Machine service templates and transition notes for existing
Cowboy Machine installations (canonical Controller origin:
`https://matrix.example.com`).

## Nix release names

The Matrix Controller, Web and Machine release outputs are
`.#matrix-controller-release`, `.#matrix-web-release` and
`.#matrix-machine-release`. The corresponding `.#cowboy-*-release`
compatibility names select the exact same immutable derivations. The release
bundles expose `bin/matrix*` beside the existing `bin/cowboy*` executables;
companion lookup, recorded paths and generation identity remain unchanged.

The `matrix-machine-host-release` and
`matrix-machine-writer-host-release` aliases retain the same accepted
worker/executor pin and byte-identity guard as their Cowboy equivalents.
Changes to the shared worker interface require separate worker-pin
acceptance ([runbook](../docs/machine-worker-pin-advance-runbook.md)); the
Matrix aliases do not bypass that boundary.

## Templates

- macOS LaunchAgent: `xyz.stormbird.matrix-machine.plist` (unsuffixed label
  `xyz.stormbird.matrix-machine`; service-scoped installs use
  `xyz.stormbird.matrix-machine.<service-id>` with launcher
  `~/.local/bin/cowboy-machine-launch-<service-id>` or
  `~/.local/bin/matrix-machine-launch-<service-id>`)
- Linux user systemd unit: `matrix-machine.service` (service-scoped installs
  use `cowboy-machine-<service-id>.service` /
  `matrix-machine-<service-id>.service` with the matching per-Service launcher;
  optional transition paths in `ReadWritePaths=` use systemd's `-` prefix so
  missing legacy or new directories do not fail filesystem namespacing)
- Legacy transition templates retained for compatibility during Phase B:
  `xyz.stormbird.cowboy-machine.plist` and `cowboy-machine.service`

## Migrating an existing macOS LaunchAgent (`xyz.stormbird.cowboy-machine` → `xyz.stormbird.matrix-machine`)

Once Wave B-3 lands, `matrix-machine-install --refresh` will own automated
LaunchAgent label migration. Until then, Matrix Manager (`apps/macos-installer`)
already detects and controls both `xyz.stormbird.matrix-machine` and existing
`xyz.stormbird.cowboy-machine` LaunchAgents (including per-Service suffixes) so
upgrades do not lose control of running Machines.

If you migrate an existing user LaunchAgent manually before Wave B-3, preserve
any per-Service suffix (`<service-id>`, e.g. `svc-...`) and its exact launcher
script (`cowboy-machine-launch-<service-id>`) instead of overwriting it with
the unsuffixed template:

1. Inspect the installed LaunchAgent(s) and their `ProgramArguments` launcher:
   ```sh
   ls -1 "$HOME/Library/LaunchAgents"/xyz.stormbird.cowboy-machine*.plist
   ```
   - For a service-scoped install (`xyz.stormbird.cowboy-machine.<service-id>`),
     set `OLD_LABEL="xyz.stormbird.cowboy-machine.<service-id>"`,
     `NEW_LABEL="xyz.stormbird.matrix-machine.<service-id>"`, and
     `LAUNCHER="$HOME/.local/bin/cowboy-machine-launch-<service-id>"`
     (matching the exact `ProgramArguments[0]` from the existing plist).
   - For an unsuffixed legacy install, set
     `OLD_LABEL="xyz.stormbird.cowboy-machine"`,
     `NEW_LABEL="xyz.stormbird.matrix-machine"`, and
     `LAUNCHER="$HOME/.local/bin/cowboy-machine-launch"`.
2. Unload and remove the legacy LaunchAgent plist:
   ```sh
   launchctl bootout "gui/$(id -u)/$OLD_LABEL"
   rm -f "$HOME/Library/LaunchAgents/$OLD_LABEL.plist"
   ```
3. Install the Matrix LaunchAgent plist with both the matching label and
   launcher path preserved, then bootstrap it:
   ```sh
   sed -e "s|xyz\.stormbird\.matrix-machine|$NEW_LABEL|g" \
       -e "s|__HOME__/\.local/bin/cowboy-machine-launch|$LAUNCHER|g" \
       packaging/xyz.stormbird.matrix-machine.plist \
     > "$HOME/Library/LaunchAgents/$NEW_LABEL.plist"
   launchctl bootstrap "gui/$(id -u)" \
     "$HOME/Library/LaunchAgents/$NEW_LABEL.plist"
   ```
4. Verify the running service:
   ```sh
   launchctl print "gui/$(id -u)/$NEW_LABEL"
   ```

Existing state directories under `~/.local/state/cowboy-machine` (including
`~/.local/state/cowboy-machine/services/<service-id>`) remain readable without
re-enrollment; the preserved launcher script continues to point at the enrolled
state directory until refreshed.
