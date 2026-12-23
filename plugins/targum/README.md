# Targum document translator

Declares [Targum](https://github.com/dravengarden/targum) as a Matrix
`document_translator` Plugin. The package names the `targum_http_v1` protocol
and the target languages. It holds no endpoint, credential or executable.

The Controller forwards a reader's documents to the service only when this
exact release is selected in the host activation policy **and** the Controller
has a connection to the service. No connection ships yet: how Matrix proves
its identity to the service awaits the owner's decision. Until then the reader
translates over the built-in route, as without the Plugin.

See [Document translation](../../specs/domains/doc-translation.md).

Build from the repository's pinned shell:

```sh
nix develop -c just plugin-build targum
```
