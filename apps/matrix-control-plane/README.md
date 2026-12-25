# Matrix control plane (prototype)

One Cloudflare Worker with one SQLite Durable Object, `Fleet`. Its only job today is
**presence**: notice that a Home has gone silent, and raise an alarm. The design is
`specs/changes/chg-zzyvak-cloud-control-plane/spec.md`, section "Prototype". It has never
been deployed. It holds no session, prompt, title, account or credential of a Home.

```text
Home                                       Cloudflare
 timer, each minute                         Worker: size, fields, signature
  └ home/reporter.ts ── signed report ──▶    └ Fleet: time, number, last report, one timer
      └ asks Matrix /healthz (loopback)           └ outbox ── alarm ──▶ receiver (Hermes)
```

| File                               | Content                                                         |
| ---------------------------------- | --------------------------------------------------------------- |
| `src/index.ts`                     | The only public path, and the signature check                   |
| `src/report.ts`                    | Format of a report                                              |
| `src/presence.ts`                  | States, incidents. No clock and no timer of its own             |
| `src/outbox.ts`                    | Alarms that are still owed                                      |
| `src/alarm.ts`, `src/receivers.ts` | General alarm interface; adapters: Hermes, and `log` for trials |
| `src/fleet.ts`                     | The Durable Object: storage, clock, timer                       |
| `home/reporter.ts`                 | The program on the host                                         |

## Rules

| State     | When                                                                                          |
| --------- | --------------------------------------------------------------------------------------------- |
| `healthy` | Reports come                                                                                  |
| `late`    | None for 3 minutes. In the log only, no alarm                                                 |
| `silent`  | None for 15 minutes. **P1 `home_silent`**                                                     |
| `back`    | Reports come again after a silence. After 5 good minutes `healthy`, and the alarm is resolved |

- If the Home reports but Matrix fails its health check for 3 minutes: **P1
  `matrix_not_answering`**. It ends after 5 good minutes.
- Only the time of receipt decides. Each incident gives one "opened" and one "resolved",
  however often a Home comes and goes in between.
- A node is missed only after its first report. A new node that never reported is not.
- Alarms carry closed words and numbers. They stay stored until the receiver accepts
  them; waits grow from 30 seconds to 10 minutes. "resolved" waits for "opened".
- **If Cloudflare is down, nobody notices.** Hermes runs there too.

## Contract with the Home

`POST /v1/report`, at most 1024 bytes, exactly these fields:

```json
{
  "v": 1,
  "node": "home-1",
  "seq": 1767225600000,
  "sent_at_ms": 1767225600000,
  "release": "97c47aa",
  "matrix": "ok",
  "health": {
    "uptime_s": 1,
    "load1_milli": 2,
    "mem_free_mib": 3,
    "disk_free_mib": 4
  }
}
```

- `node` is an alias, never a host name. `matrix` is `ok`, `failing` or `unreachable`.
  `release` is a commit or null.
- Header `x-matrix-signature`: ECDSA P-256 with SHA-256 over
  `matrix.control-plane.report.v1\n/v1/report\n` and the exact body; `r||s`, base64url.
- 200 `{"accepted":true,"state":…}`. 409 with `reason`: `clock` (more than 5 minutes off,
  with `now_ms`) or `replay` (`seq` not higher, with `last_seq`); the reporter corrects
  itself and tries again. 401 for everything that is not signed by the named node.
- A new field goes into the Worker first, then into the reporter.

## Tests

`nix develop -c just control-plane-check` from the repository root. It installs the pinned
packages of this directory, checks types and format, and runs all tests: the rules with a
clock that the test moves, and the whole program in the local Workers runtime (`workerd`)
with the real reporter. No Cloudflare account is used. It is not part of
`check-compact` yet.

## Deploy

**The first deployment opens a new path from outside. The owner has to approve it, and
req-ca5302 asks for an approval of the exact digest.**

Before:

1. Hermes needs a token that can **only post events**. Its present ingress token also works
   as operator, so it must not be used here.
2. On each Home, as root. The private key never leaves the host:

   ```sh
   install -d -m 0700 /var/lib/matrix-reporter
   (umask 077; openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 \
     -out /var/lib/matrix-reporter/key.pem)
   # The public key, for the settings:
   openssl pkey -in /var/lib/matrix-reporter/key.pem -pubout -outform DER |
     tail -c 65 | basenc --base64url -w0 | tr -d =
   ```

3. Two files **outside this repository**: the settings, and the secrets with mode 0600.

   ```json
   {"domain":"control.example.com","nodes":{"home-1":"B…"},
    "receiver":"hermes","hermes_url":"https://hermes.example.com/api/events"}
   ```

   ```json
   {"HERMES_TOKEN":"…"}
   ```

4. A Cloudflare API token in `CLOUDFLARE_API_TOKEN` that can edit Workers of this account and
   the one DNS zone, and nothing else.

Then, in this directory and in the pinned shell:

```sh
bun deploy.ts --settings <file>                                       # shows the digest
bun deploy.ts --settings <file> --apply <digest> --secrets <file>     # the one step
```

It creates exactly:

- the Worker `matrix-control-plane`, with three variables and the secret `HERMES_TOKEN`;
- the Durable Object class `Fleet` with SQLite; one object, made by the first report;
- the custom domain: one proxied DNS record and its certificate.

No `workers.dev` address, no preview addresses, no cron, no D1, KV, R2 or queue. Workers Logs
keep changes of state and errors, not requests.

### The Home

The host's configuration owns the unit. It is separate from Matrix and must not depend on
it. Build the program with `bun build home/reporter.ts --target=bun --outfile reporter.js`.

```ini
# matrix-reporter.service
[Service]
Type=oneshot
DynamicUser=yes
LoadCredential=key:/var/lib/matrix-reporter/key.pem
ExecStart=/path/to/bun /path/to/reporter.js --node=home-1 \
  --cloud=https://control.example.com --key-file=%d/key \
  --matrix-health=http://127.0.0.1:3333/healthz --disk=/
TimeoutStartSec=50
ProtectSystem=strict
ProtectHome=yes
NoNewPrivileges=yes

# matrix-reporter.timer
[Timer]
OnBootSec=1min
OnUnitActiveSec=1min
AccuracySec=5s
[Install]
WantedBy=timers.target
```

`--release-file` names a file with the commit of the running release, if the host has one.

### Prove it

1. Start the unit by hand. It prints `"state":"healthy"`. Any problem is an exit code
   other than 0 and a line in the journal.
2. Stop the timer for 16 minutes. One message arrives. Start it: after 5 minutes one more.

## Cost

For each Home, with one report each minute, in 30 days:

| Item                            | One Home      | Two Homes      | Included in the paid plan |
| ------------------------------- | ------------- | -------------- | ------------------------- |
| Worker requests                 | 43,200        | 86,400         | 10 million                |
| Object requests                 | 43,200        | 86,400         | 1 million                 |
| Rows written (report and timer) | about 86,400  | about 173,000  | 50 million                |
| Active time, 128 MB, 10 ms each | about 55 GB-s | about 110 GB-s | 400,000 GB-s              |

So nothing is added to the plan. The 10 ms are a guess. The upper limit is certain: one object
that never sleeps for 31 days uses 343,000 GB-s, which is still inside, if no other object of
the account uses it up. Alone, that would cost at most $4.29. Requests without a valid
signature cost a Worker request, but never reach the object.
Prices: <https://developers.cloudflare.com/durable-objects/platform/pricing/>, 2026-12-25.

## Remove

1. Stop and disable the timer on each Home, and delete `/var/lib/matrix-reporter`.
2. `node_modules/.bin/wrangler delete --name matrix-control-plane` in this directory, first
   with `--dry-run`. It is meant to delete the Worker, its secret and the object with its
   data. This has not been tried.
3. Check in the dashboard that the object, the custom domain and its DNS record are gone,
   and delete by hand what is left. Revoke the Hermes token and the Cloudflare token.

Matrix does not know that any of this exists, so nothing else changes. To remove one Home,
take it out of `nodes` and deploy: an open alarm of it ends, and it is not missed again.
To change a key, replace it there and on the host.
