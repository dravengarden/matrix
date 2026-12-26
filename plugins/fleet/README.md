# Fleet CI/CD Ops

This optional Matrix MCP server Plugin runs `fleet-mcp` over stdio on Linux
x86_64 and macOS arm64. Its startup discovery matches the `tools/list`
response of `fleet-mcp --tools script` at Fleet commit `f563a42`. Refresh it
when the server schema changes.

- `fleet_status` summarizes hosts, queues, degraded services and incidents.
- `fleet_read` reads jobs, hosts, services, incidents and changes: `help` shows
  the API, `code` runs a read-only script and `log` returns the log of a job.
- `fleet_execute` requests an authorized action with a stable operation ID.
- `fleet_receipt` checks the outcome using that same ID.

Build the source package with `nix develop -c just plugin-build fleet`.
A published release also needs a matching signed release descriptor with a
self-contained `fleet-mcp` runtime for each platform. Sessions must explicitly
select the Plugin and tools. Fleet enforces authorization.

For interactive use, open [Fleet](https://fleet.stormbird.xyz) or run the
standalone `fleet` CLI.
