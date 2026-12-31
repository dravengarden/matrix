# Configuration framework

The declarative schema of the Service and Device files with everything around it:
bounds, reload class, diagnostics, `matrix config`, history and reload while
running. [docs/configuration.md](../../docs/configuration.md) is the manual.

It has a workspace and a lock of its own for the reason given in
[session-rules](../session-rules/README.md): a dependency would change the root
manifest and lock and ask for new workers. The old programs compile `src/` by
path as `crate::matrix_config` and reach it through `crate::config`. So paths
inside start with `super::`, never `crate::`, and versions in this lock are the
ones of the root lock. `just config-crate-check` builds and tests it alone.
The Machine of the new system is such an old program and reads the same file.
`src/main.rs` is the same `matrix config` without the old program around it.

What needs other modules of the old crate stays in `src/config/`: sockets and
databases of the transition, the signed Device report, experiment documents.
`compat::prefer_matrix_path` is also in `components/wire/src/service_identity.rs`,
which may not depend on this crate.
