# Machine protocol 81 examples

Each TSV line has the sender, one tab and a JSON WebSocket text frame. Compare
JSON values, since object order and whitespace have no protocol meaning.
Enrollment uses two HTTP bodies instead.

- `turn.tsv` records the in-process test in
  `../../crates/machine-wire/tests/recording.rs`. Its Controller and Machine
  are test doubles adapted from Matrix
  `68e580ad7ad79c634f211474a3e522253b27a265`. The fake worker sends events,
  drops acknowledged ones, and replays sequence 6 before sending sequence 7.
  The test constructs frames independently of the codec. No installed program
  or live host supplied these frames.
- The account, installation, refusal and enrollment files are synthetic
  examples. All keys, signatures, packages and credentials are dummy data.

Use `decode_from` at the connection boundary. Plain serde derives describe
the data layout and skip the protocol checks. The decoder retains rejected
text in `Rejected::raw` for private handling. Log only the rule. Signature
verification, command correlation, sequencing across frames and persistence
belong to the link. No credential or package is used by these tests.

Protocol 81 and inner runtime 13 are the selected versions. A Hello may
advertise older minimums. Welcome cannot request a component update.
The codec caps input at 32 MiB, 64 JSON levels and 262,144 values and
rejects duplicate fields even within opaque content. The last two limits
are local resource bounds. Unknown frame types are rejected.

The two event inventories freeze the MachineEvent and RuntimeEvent tags
from 68e580ad7ad79c634f211474a3e522253b27a265. For an unknown event,
`decode_from` keeps the entire original frame, including any private data.
Use `encode` to return it unchanged. A worker's runtime sequence stays
attached for replay. It is independent of transcript numbering.
