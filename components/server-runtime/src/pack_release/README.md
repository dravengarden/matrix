# Signed view releases

The Linux release host verifies and selects signed stateless views. The
[upgrade overview guide](../../../../actors/upgrade-overview/release.md)
covers the operator commands and the dedicated signer. The offline Pack
gate produces **unsigned** artifacts. Tests use ephemeral keys, synthetic
workers and disposable Homes.

## What the host accepts

For one component the host supplies the public key, target, contract digest,
minimum release number and resource ceiling. The JWS type is
`matrix-view-release-v1+jws`. Its closed payload binds the component, contract
digest, fresh issuance ID, full commit, both review call IDs, positive safe integer release number and lowercase SHA-256 digest of
the exact `actor-pack/v1` file. Changing whitespace changes that digest.
The worker generation is the digest of the module source.
The operator checks the Controller's durable authorization for that exact
issuance, signing key and claims before init or forward switch.

The only grant is `read` for a stateless view. There are no skill or MCP
bindings. Every change must fit the current memory ceiling. A forward
release also cannot increase the active worker's memory grant. A rollback
may restore a larger grant within the ceiling. The view host owns user scoping and answer
validation. View answers may contain finite fractions. Release counters,
state, messages, effects and permits cannot. The sample view returns labels
and uses a single synthetic visibility scope.

## Switching and recovery

The writer holds an exclusive directory lock. It verifies the candidate,
prepares an isolated worker and checks health and a fixed view sample.
It then writes and syncs a temporary file, renames it over the selection,
syncs the directory and publishes the prepared handle. Readers keep their
old handles through completion. The generation changes even on rollback.
An uncertain rename or sync requires reopening before another write.

The selection stores the highest accepted number alongside the latest
signed release, the previously active release and the selected slot. Rollback can select only the previous
release or the separately retained baseline, subject to current policy.
It never lowers the highest accepted number. An older host can open its
baseline read-only.

If a new key, contract or policy prevents restoration, the Home keeps its
lock and selection but serves nothing. Only a forward release admitted by
the new policy above the recorded high number can resume service. A missing
or damaged selection fails normal restart.
The checksum detects damage. As with the rest of the Home, the storage
directory must be trusted against replacement with an older backup.

## Evidence

Run `just check-actors` first. The focused Rust filter is `pack_release::`
in `matrix-server-runtime`. The load test uses real workerd processes.
The crash test uses in-memory views and kills the writer process at each
publication boundary in both directions. It tests process death, not loss
of power. Neither test authorizes deployment. The approved rollout order
for independently signed stateless views is upgrade overview, then Signals.
