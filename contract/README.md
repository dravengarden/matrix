# First contract slice

This directory is a development tool and a synthetic example. No host or Pack imports it.
The actor report has no release authority. The root workspace and its lockfile stay
unchanged for this slice.

## Reproduce

From the repository root in the pinned development shell, run `just install` and
`bash contract/install.sh` once. The latter installs the TypeSpec compiler and TypeScript
7.1.2 under ignored `contract/node_modules`. Only direct tool versions are fixed in this
experiment. Integrating them into the workspace needs the normal lockfile and Nix update
before adoption.

```sh
bun contract/build.ts contract --check
bun test ./contract/
contract/node_modules/.bin/tsc -p contract/tsconfig.json
bun contract/report.ts
```

Omit `--check` to regenerate. A directory argument selects a directory containing
`contract.tsp`. Compare the returned SHA-256 to the descriptor filename. Generation never
deletes an older descriptor. The report runs the actor compiler and type-aware Oxlint,
prints diagnostics and a summary, and leaves the exit status unchanged for findings.
Zero actors means only the generated example was checked.

The generator check covers the CLI, parser, IR and emitter. It uses strict TypeScript
with declaration checking. Only that tool project omits exact optional property types
because TypeSpec 1.9 declares `UnionVariant.node` with explicit undefined while
`BaseType.node` omits it. The generated sample and actors use the full settings.
The report runner and Bun tests run separately.

## Closed subset

The compiler's parser supplies syntax. No imports, user decorators or JavaScript run.
A file has one simple namespace and a model named `Contract` with one or more required
entries from `state`, `command`, `effects`. Every edge names a declaration in that file.
The example shows the complete vocabulary. Token alphabets enumerate printable ASCII
characters literally. Enums use bare identifiers, constants are strings, and each union
alternative starts with a required `tag` referencing a string constant. Object fields can
be optional. Field order matters, declaration order does not. The IR uses sorted type
names and compact UTF-8 JSON. Input source and descriptor each have a 256 KiB limit.

Decoders take parsed JSON values. Callers must enforce the 1 MiB wire limit before
parsing. Map keys reject all Object prototype names. A decoded signed 64-bit integer is
a bigint. Generated readonly declarations provide compile-time immutability.

This slice has no compatibility comparison, cross-file imports, read-only evolution
markers, encoders, Rust interpreter, Pack changes, production admission or host wiring.
The tests use fixed examples. Differential fuzzing and stored Home validation remain
later T1 work. Lint reports syntax and type violations, and is not a runtime sandbox.
