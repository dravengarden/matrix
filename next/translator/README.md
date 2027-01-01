# Document translator

Bilingual reading of documents, with the [Torres](https://github.com/dravengarden/torres)
SDK. Torres runs in Node and the service is Rust, so this small program holds
the SDK and nothing else. The service in `next/crates` stays the only one that
knows people, sessions and consent.

```text
page ── HTTPS ──> service (Rust) ── Unix socket ──> this program ── TLS ──> model provider
                  consent, hashes,                  SDK, key, budget,
                  list of erases                    stored translations
```

## Design

- **Place.** The same host as the service, with its own user and limits. A
  systemd socket that only the service's user can open starts it at the first
  request. So there is no port, no token and no second network path.
- **Key.** Only in `/etc/matrix-next-translator/openai.key` (root, 0600).
  systemd hands it to this unit alone. The service and the page never have it.
- **What leaves the host.** The blocks on and near the screen with the headings
  and neighbours that Torres adds as context, and the wiki. They go to the host
  in `provider` and nowhere else, with `store: false`. The unit cannot reach
  private networks or other ports of this host. Names of people, sessions and
  files stay in the service: here they are hashes.
- **Consent.** Each person turns it on, after a recent sign-in, for one
  destination. The service sends that name with each document. This program
  refuses a text when its provider is another host.
- **Order.** Blocks on the screen first, then those near it, then the rest of a
  document below 27,000 tokens. A longer one is translated only where somebody
  reads. Stored blocks come with the first answer.
- **Checks.** Torres compares code, links and numbers with the original. A
  block that differs is marked as unchecked.
- **Storage and erasure.** One SQLite file of this user. A document deleted for
  good, or its session, is erased here with its text. The service repeats that
  until it gets a 204, for a week also after the first one. Unused
  translations go after 90 to 180 days, and earlier above `max_database_mb`.
- **Budget.** A request starts only when its worst case fits the daily and the
  monthly limit. A request with an unknown end counts in full. The settings
  page shows both sums. `price` must be the provider's, or the limits are wrong.
- **Cancel.** A reader who leaves withdraws what has not been asked yet. An
  answer under way is paid for, so it is stored.
- **Restart.** The page connects again and goes on with what is stored. At a
  stop the program waits for running answers, at most two minutes.
- **Failure.** Everything here can be missing, slow or broken: the page shows
  the original and one line with the reason. A refused key ends all requests
  until a person tries again.
- **Terms.** `wiki.md` has the terms and the style for all documents. Another
  file can be named in the settings. A changed wiki translates blocks anew, and
  that costs again.
- **Owner.** This folder. The SDK is pinned to one commit in
  `package-lock.json`.

## Switch on

The package is not part of a service release, and installed it does nothing.
Build it with `pkgs.callPackage ./next/translator/package.nix { }` and keep it
rooted on the host. As root there, with `$translator` as its path:

1. Copy `lib/sysusers.d/*.conf` and both units from `lib/systemd/system` to
   their places in `/etc`. Run `systemd-sysusers` and `systemctl daemon-reload`.
2. Write `/etc/matrix-next-translator/settings.json` (root, 0600) from
   `share/matrix-next-translator/settings.example.json`, and the key alone into
   `openai.key` beside it.
3. Start it with `systemctl enable --now matrix-next-translator.socket`. Check
   as the service's user, which starts the program and asks no provider:

   ```sh
   setpriv --reuid=matrix-next --regid=matrix-next --clear-groups \
     curl --unix-socket /run/matrix-next-translator.sock http://translator/v1/usage
   journalctl -u matrix-next-translator
   ```

4. Add `settings_translation` to `service.json`, see
   [the service's guide](../install/README.md#translation), and restart the
   service. Then each person turns it on in Settings.

A changed key or file of settings needs `systemctl restart
matrix-next-translator.service`.

The way back is step 4 and then step 3 in reverse. Let open erases end before
that. Removing `/var/lib/matrix-next-translator` removes every translation at
once. Nothing else needs that file, and no backup holds it.

## Work on it

`./check.sh` has the types, the lint and the tests. `fake-openai.ts` stands in
for the provider, so nothing is paid. `guest.nix` starts the package under its
units:

```sh
nix-build -E 'let flake = builtins.getFlake (toString ./.); pkgs = flake.inputs.nixpkgs.legacyPackages.x86_64-linux;
  in import ./next/translator/guest.nix { inherit pkgs; translator = pkgs.callPackage ./next/translator/package.nix { }; }'
```
