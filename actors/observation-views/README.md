# Agent API observation pages

Run `nix develop -c just check-actors actors/observation-views`. This is a
disconnected read-only Pack. Rust keeps the user and account checks, data
access, field validation, limits and final response budget. Nothing here
refreshes a provider or makes a quota decision.

Send one scoped fact to `/view`. Use `select` for automatic root description
and text windows or `page` for a structural page. Supply compact serde_json
text in `data`. The same page rule handles the approved cached observations
in `read`. A `list` page needs only the allowed bindings, observation
headers, section presence and refresh facts. A missing section is null.
Use the first binding per account in the original order.

The selection returns its data as one serialized JSON value. Retain its
bytes through assembly to preserve numeric keys, large integers and nested
order. Rust must validate the answer and all raw values before use. Keep
the Rust path for unsupported arguments, depth above 128, out-of-contract
numbers, or a turn or response over 1 MiB. A refused worker cannot grant
access or expand scope.

The Rust test `agent_read_oracle_observation` calls the existing selection,
paging and cached usage readers. The worker test compares all 53 complete
answers or error strings with the same synthetic records in
`tests/oracle.json`, including exact 32 KiB boundaries.
