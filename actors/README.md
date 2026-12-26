# Checking actor TypeScript

Run `nix develop -c just check-actors` from the repository root. The recipe
installs pinned tools into ignored `actors/node_modules` on the first run,
then checks layout, compiles without emitting, runs typed Oxlint and runs
the Bun tests and supervisor replay. The first install needs the registry
or a populated Bun cache. The Web workspace keeps its own dependencies.

`actors/tsconfig.json` and `actors/oxlint.json` cover both new actor directories
and the v1 SDK and Packs in `contracts/actor-sdk-v1`. The link at
`contracts/tsconfig.json` lets the type-aware linter discover the same project
from v1 files. Put new TypeScript under `actors/<component>/` with an
`actor.toml`. A suppression needs `owner=NAME until=YYYY-MM-DD` on its line
and expires at the start of that UTC day.

Reducers return refusals. The v1 entry points still translate invalid calls
into the errors expected by existing callers. Their typed host request
describes the v1 caller's obligation. It does not validate arbitrary JSON.
New component workers decode untrusted input with their generated contracts.
The recipe does not sign or activate a Pack.
