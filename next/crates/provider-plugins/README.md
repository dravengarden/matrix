# Provider directories

This library runs no programs. Each registry belongs to one authenticated
Machine. The host keeps the durable record of choices, attempts and pins.
Rebuild from that record before admitting turns or retirement.

## Installation

1. Stage a private immutable directory containing `manifest.json`,
   `program.json` and `release.json`. The last file is the unchanged
   protocol 81 `DesiredPlugin` JSON with the signed release, package, publisher
   key and optional host bundle. The checked-in directories contain metadata
   only, derived from plugin and provider manifests at
   `68e580ad7ad79c634f211474a3e522253b27a265`.
2. Load a separate host-owned JSON grant with `Policy::load`. Its fields are
   `id`, `publisher`, `public_key` (normalized OpenSSH Ed25519 public key),
   `rights` (string array), `manifest_sha256`, `program_sha256` and
   `release_sha256`. Digests cover exact file bytes, including final newlines,
   as `sha256:` followed by 64 lowercase hex digits. The host selects the
   reviewed grant independently. Never derive authority from the staged files.
   A change to any file needs a new matching grant. Call `Policy::check` before
   passing any bytes to the Machine. Only program wrappers with empty settings
   and no actors are supported here. Actor directories belong to the Pack host.
3. Before first startup use `Package::preload` on a dedicated, offline,
   private state directory. Supply the target and a local directory of runtime
   files named by hex digest. No download or key replacement takes place.
   A failed preload blocks startup. Keep staging inputs outside the state tree.
4. Supply `Package::desired` to the installation protocol. The Machine verifies
   signatures, platform and contents. Only after its checks and a fresh matching
   active inventory may `Registry::install` select the generation. For rollback,
   repeat with the previous grant, package and fresh observation. Keep the
   previous files while any session still refers to them.

## Turns and login

Use a committed unique attempt for `begin`. For `Hibernate`, confirm the old
worker stopped, call `detached`, then select again before starting a worker
with the saved conversation ID. `Ready` supplies the version and digest.
The account authority still has to admit every start and write. Call
`finished` only for a resolved attempt. Never replay a possible send.
`retire` drops only an unused local registration. The host retains history.

The supplied manifests request native login only. `login` prepares a named
profile request. Its frame is local until the shared wire includes native
login and profile lookup. A pending response requires confirmation and
admission. There is no automatic fallback. Service custody requires an
additional explicit `service_login` right and separate storage approval.
For that path the host supplies a signer, a pinned recipient and the expected
authentication fingerprint. `Pending::seal` consumes one correlated candidate.
The host owns encrypted storage, the final connection check, application and
confirmation. No live transport, login, signer or credentials are included.
