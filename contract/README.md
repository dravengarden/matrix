# Contract generator

Run [the shared check](../actors/README.md) with `just check-actors` in
the pinned shell. It verifies the example in this directory and each
actor's committed outputs. Run `bun contract/build.ts DIR` to regenerate
from `DIR/contract.tsp`, or add `--check` to compare without writing.
The printed SHA-256 names the JSON descriptor. Generation never removes an
older descriptor.

The shared tool installer corrects the optional `BaseType.node` declaration
in a checksum-verified private copy of TypeSpec 1.9. Its derived
`UnionVariant.node` explicitly allows undefined. This keeps exact optional
properties and library checking enabled without changing the parser.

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
later T1 work.
