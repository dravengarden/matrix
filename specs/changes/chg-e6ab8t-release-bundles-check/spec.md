# Build the two release bundles at the start of the gate

## Background / Goal

The Controller release contains two scripts, the review-signal checker and the
frontend performance report. Each is bundled from a file list written by hand
in `flake.nix`. If a script imports a file that its list misses, the whole gate
passes and only the release build after it fails.

The goal is to find such a gap at the start of the gate.

- Both bundles become Nix derivations of their own. The release copies their
  output instead of bundling the scripts itself.
- A new recipe, `just release-bundles-check`, builds both. The gate runs it
  first among its quick checks, and `release-sources-check` runs it too.

**Why approval is needed.** The edit touches the lines of `flake.nix` that
build the review-signal checker. `req-fs8gmv` protects them.

**What stays the same.** This change weakens no rule. The checker's source, its
file list, the signal registry, the closed reasons, the baseline and the digest
rules are not edited, and no check is removed. The text of `req-fs8gmv` stays as
it is. The bundled code stays the same, except for comments that name source
paths.

## Done Criteria

- `just release-bundles-check` passes, and fails when a list misses an imported
  file.
- `just failure-signals-approval-check` and `just failure-signals-check` pass.
- The gate gets no more than a few seconds longer.
- The approval covers only this edit of `flake.nix` and `justfile`.
