# Catalog views

This unsigned actor previews Portolan changes and projects catalog cards.
It has no persistent state, outgoing work or live route. The Rust references
are in `src/portolan/{compiler,cards}.rs` and the agent API query adapters.

Send one complete, scoped snapshot to `POST /view`, for example

```json
{"nowMs":0,"facts":[{"tag":"cards","rows":[]}]}
```

- `compile` takes file paths and text, current resource revisions and original
  fields and dependencies. Validation returns resource revisions. Preview
  also returns field changes, affected resources and effective revisions.
  Before and after values are JSON text, with `null` for a missing value.
- `cards` takes visible rows and links. Supply detail is optional scoped JSON
  text for the facet digest and token count. Rust supplies the 16-digit hex
  `definition_rev` for machines and services, and a pinned `observation`
  with the full binding count when bindings are visible. Send all route
  members in order, including those whose links will be hidden. The last
  card for each safe ref wins. Results include any generated runtimes in
  ascending UTF-8 ref order, matching the Rust snapshot map.
- `profiles` groups agent bindings by profile using opaque resource references.

Rust must filter and redact inputs before projection, validate nested definitions
and environment settings, check the returned resources and revisions, and own
the final plan digest, authorization, approvals and writes. A preview grants no
permission. Keep each request and answer within 1 MiB. If a complete snapshot
does not fit, treat the view as unavailable. Splitting a dependency graph can
change the result.

With the actor tooling present, run `just check-actors actors/catalog-views`
from the repository root in the pinned shell. The synthetic cases under
`tests/` include offline replay through `/transition`. After changing
`contract.tsp`, regenerate with `bun contract/build.ts actors/catalog-views`
and check the stored descriptor reference.
