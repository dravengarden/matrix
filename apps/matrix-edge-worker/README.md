# Matrix Edge Worker

Phase 1b fallback for req-ca5303 and req-ca5304. The Worker holds no
credentials, persistent state or authentication authority. Home verifies
browser proofs on every request and upgrade. Peers carry pinned Node mTLS
inside WSS. The edge marker and client-supplied headers prove no identity.

- `GET /edge/healthz` lists enabled Homes without probing them.
- `/homes/workshop/` and `/homes/attic/` strip the routing prefix and forward
  HTTPS and WebSocket requests to the matching dedicated tunnel. The optional
  `HOME_ORIGINS` JSON object can restrict the default pair to a nonempty
  subset, e.g. `{"workshop":"https://workshop-edge.example.com"}`. Any mismatched
  entry disables routing and returns 503.
- Other public GET and HEAD paths use the optional `ASSETS` binding or a
  minimal offline page. Configure assets with Worker-first routing and SPA
  fallback so every response passes through the header policy.

Keep the Worker route off both tunnel hostnames. Reject traversal at ingress
before URL normalization. The Worker can only check bytes still present in
`Request.url`. Each connector must enforce exact host matching, exclude
internal routes and use dedicated listeners without loopback exemptions.

Run from the repository root with the workspace dependencies installed.

```sh
nix develop -c bun test apps/matrix-edge-worker/
nix develop -c bun x --no-install biome check apps/matrix-edge-worker
nix develop -c bun x --no-install tsc -p apps/matrix-edge-worker/tsconfig.json
nix develop -c just namespace-check
```

Tests use a local transport double. They do not establish a live WSS tunnel.
Deployment can change browser code and traffic routing. Under req-ca5302 it
requires explicit, consumed Cardea approval for the exact artifact digest.
A cached map or successful local test cannot authorize deployment.
