# Incremental signed provider staging

Run provider_pieces.preload on the destination as the Machine user, under
the normal release lock. Keep existing operations, grants, leases, probes
and Machine installation receipts. This step only fills the public artifact
cache. It does not install a plugin, select a generation or process a login.

* Pass the canonical private state directory and the verified, pinned
  next-machine-copy executable. Use a Grant from the independent host
  approval for this Machine, account, provider, exact release digest,
  publisher, public key and platform. Never derive trust from the download.
  Supply the actual placement and the small release JSON, package and host
  bundle bytes. Reconfirm the placement and grant before any activation.
* Only the current schema-four agent provider format with a host bundle
  is accepted. The helper checks the signed release identity and SSH
  signature before requesting any runtime bytes. It uses the repository
  PluginRelease proof and its canonical sorted JSON identity.
* retained(digest) returns a path to an existing public archive or raw
  runtime from a pinned local generation, or None. fetch(digest) transfers
  the missing object into private scratch and returns its path. Both must
  use the approved inventory, never a supplied URL. Do not copy extracted
  program directories, settings, account state or credentials.
* The returned map counts fetched runtime bytes by digest. The Machine's
  cache command checks and publishes the bytes under its normal cache lock.
  A cut can leave verified pieces. Repeat preload with the same grant.
  Treat damage as a failed stage. Keep the active generation and let the
  normal Machine installer handle any repair.

Keep the prior signed package and runtime pinned until no worker references
them. A return uses the same preload and existing authorized installer with
the prior release, current login and compatibility checks. Reject an
incompatible return. Never change an active link directly or replay an
uncertain installation. This helper neither opens provider admission nor
changes the service's plugin operation policy.

A folder copy never consumes the import cache. Using the Machine installer
requires an approved install operation, the writer-capable installer and
explicit plugin operation admission. That broadens the set of remote
operations the Machine can accept, including removal steps. Do not turn on
browser mode to obtain the flag. A narrower alternative is to assemble the
authorized folder from verified pieces locally and run the existing whole
folder, signature and generation checks before selecting it.
