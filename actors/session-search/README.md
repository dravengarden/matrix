# Session list and text search

Offline comparison only. Rust owns authorization, redaction, revisions and the
bounded scan. Supply only visible session rows or ordered string leaves from
that scan. Keep the Rust path for unsupported inputs or either body over 1 MiB.

Run `just check-actors actors/session-search`. The worker compares complete
page and error bytes against tests/oracle.json. The Rust test
`agent_read_oracle_search` regenerates those cases with an in-memory Hub.
