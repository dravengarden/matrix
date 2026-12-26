# Matrix control plane (prototype)

One Cloudflare Worker with one SQLite Durable Object, `Fleet`. It does two
things: **presence**, which notices that a Home has gone silent, and it passes on the
**alarms of Matrix** about work that its storm guard has stopped. The design is
`specs/changes/chg-zzyvak-cloud-control-plane/spec.md`, section "Prototype". It has never
been deployed. It holds no session, prompt, title, account or credential of a Home.

```text
Home                                       Cloudflare
 timer, each minute                         Worker: size, fields, signature
  └ home/reporter.ts ── signed report ──▶    └ Fleet: time, number, last report, one timer
      ├ asks Matrix /healthz (loopback)           └ outbox ── alarm ──▶ receiver (Hermes)
      └ reads the alarms of Matrix (file)
```

| File                               | Content                                                         |
| ---------------------------------- | --------------------------------------------------------------- |
| `src/gate.ts`, `src/index.ts`      | The only public path: limits, signature, clock                  |
| `src/report.ts`                    | Format of a report                                              |
| `src/presence.ts`                  | States, incidents. No clock and no timer of its own             |
| `src/home-alarm.ts`                | Format of an alarm of Matrix in a report                        |
| `src/home-alarms.ts`               | Which alarms of Matrix are stored already                       |
| `src/outbox.ts`                    | Alarms that are still owed                                      |
| `src/alarm.ts`, `src/receivers.ts` | General alarm interface; adapters: Hermes, and `log` for trials |
| `src/fleet.ts`, `src/timer.ts`     | The Durable Object: storage, clock, timer                       |
| `home/reporter.ts`                 | The program on the host                                         |

## Rules

| State      | When                                                                                          |
| ---------- | --------------------------------------------------------------------------------------------- |
| `expected` | In the settings, but no report yet                                                            |
| `healthy`  | Reports come                                                                                  |
| `late`     | None for 3 minutes. In the log only, no alarm                                                 |
| `silent`   | None for 15 minutes. **P1 `home_silent`**                                                     |
| `back`     | Reports come again after a silence. After 5 good minutes `healthy`, and the alarm is resolved |

- If the Home reports but Matrix fails its health check for 3 minutes: **P1
  `matrix_not_answering`**. It ends after 5 good minutes.
- Only the time of receipt decides. Each incident gives one "opened" and one "resolved",
  however often a Home comes and goes in between.
- A Home that is in the settings but never reports is `silent` too, 15 minutes after the
  object first sees the setting. A wrong key or a unit that never started looks like this.
- Only reports of the Home itself, over the whole 5 minutes, end its silence.
- **Alarms of Matrix** come in the report. Each `(incident, state)` of a Home is told once. It
  is stored together with its place in the outbox. The answer that confirms it leaves only
  after that is durable, and Matrix offers the alarm until then. What is owed is never dropped. So one alarm reaches Hermes at most about 90 seconds after the hold,
  while the cloud is reachable. After a start of the host it is one minute more.
- Only the end that Matrix gives closes the episode, never the absence of an alarm. One
  exception: Matrix forgets a `writer_stuck` when it is started again. It is ended here when
  `writer_works` says that the new process has committed a change and the list was written
  after the one that reported the stall. An undated list cannot prove recovery. `attempts`
  and `failed_turns` have no end: their text says that a person closes the episode.
- No list for 10 minutes while Matrix is healthy: **P2 `alarms_unreadable`**. It ends after 5
  good minutes. "No list" means missing, older than 3 minutes, or that Matrix cannot read its
  ledger. It is never taken for "no alarms". A list with wrong entries is the same alarm;
  its good entries still count. A Home that has never sent a list is not missed.
- Presence comes first. Nothing in the list can make a Home look silent.
- Alarms carry closed words and numbers. They stay stored until the receiver accepts
  them; waits grow from 30 seconds to 10 minutes. "resolved" waits for "opened".
  A resolution that arrives first carries the original opening details. Both notifications
  enter the same transaction in opening order. Only resolved incidents with nothing in the
  outbox are eligible for cleanup after 90 days.
  P1 goes first. Each alarm keeps the receiver of its time: another `receiver` is for new alarms only, so
  what Hermes is owed still goes to Hermes. Leave its URL and token in place until then.
- Hermes sends the beginning of a P1 or P2 incident to the phone and as an email. Its end
  closes the same episode there and sends one push without sound and no email. An episode
  that somebody has closed or muted in Hermes stays as it is, and its end sends nothing.
- Hermes takes 12 beginnings and 12 ends an hour. What is above waits here, with a line
  `alarm_owed` in the log for each attempt, and goes out later.
- **If Cloudflare is down, nobody notices.** Hermes runs there too.

## Contract with the Home

`POST /v1/report`, at most 8 KiB, exactly these fields, and `alarms` if there is a list:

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
- `alarms` is `null` if the reporter could not read them, or:

  ```json
  {
    "complete": true,
    "writer_works": true,
    "written_at_ms": 1767225600000,
    "more": 0,
    "broken": 0,
    "entries": [
      {
        "incident": "5f9c1f0e-0000-4000-8000-000000000002",
        "state": "opened",
        "priority": "P2",
        "kind": "work_held",
        "reason": "lane",
        "work": "waits",
        "target": { "type": "session", "alias": "1" },
        "pending": 14,
        "opened_at": "2025-12-24T18:13:20.000Z",
        "at": "2025-12-24T18:13:20.000Z"
      }
    ]
  }
  ```

  `written_at_ms` is the time on the Home when Matrix wrote the list. Older reporters omit
  it. Retrying with a corrected report clock never changes the time of the list.
  Only words, numbers, times and that UUID pass, first in the reporter and then here. `alias`
  is a row number of the Home. A word that is not known here is told as unknown, an unknown
  `kind` as P2. The most urgent come first; `more` counts those that did not fit.
- Header `x-matrix-signature`: ECDSA P-256 with SHA-256 over
  `matrix.control-plane.report.v1\n/v1/report\n` and the exact body; `r||s`, base64url.
- 200 `{"accepted":true,"state":…,"alarms":{"v":1,"stored":[{"incident":…,"state":…}]}}`.
  `alarms` in the answer says that this Worker takes them. The reporter sends none before it has
  seen that, and stops after a 401 or 413. If the reporter cannot save the first positive
  answer, it sends the list immediately in a second report marked incomplete. Matrix
  keeps offering unconfirmed alarms. 409 with `reason`: `clock` (more than 5 minutes off,
  with `now_ms`) or `replay` (`seq` not higher, with `last_seq`); the reporter corrects
  itself and tries again. 401 for everything that is not signed by the named node.
- 429: more than 10 verified reports of one node, or 60 requests of one address, in a minute
  and Cloudflare location. The reporter only loses that minute. The address limit leaves room
  for 20 Homes behind one address, even if each needs all three attempts in the same minute.
- `seq` may be at most 5 minutes ahead of the clock of the Worker. So no number, however
  wrong, locks a node out for longer.
- **A key is for one control plane only.** The signature does not name the receiver, so a trial
  deployment needs keys of its own.
- A new field goes into the Worker first, then into the reporter.

## Tests

`nix develop -c just control-plane-check` from the repository root. It installs the pinned
packages of this directory, checks types and format, and runs all tests: the rules with a
clock that the test moves, and the whole program in the local Workers runtime (`workerd`)
with the real reporter. No Cloudflare account is used. The full `check-compact` gate runs this recipe.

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

   The secrets file has exactly this one entry. Anything else is refused.

4. A Cloudflare API token in `CLOUDFLARE_API_TOKEN` that can edit Workers of this account and
   the one DNS zone, and nothing else.

Then, in this directory and in the pinned shell:

```sh
bun deploy.ts --settings <file>                                       # shows the digest
bun deploy.ts --settings <file> --apply <digest> --secrets <file>     # the one step
```

The digest covers the built program and the complete configuration, with the settings. The
second command builds once, compares, and sends those files; nothing is built after that.

It creates exactly:

- the Worker `matrix-control-plane`, with three variables and the secret `HERMES_TOKEN`;
- the Durable Object class `Fleet` with SQLite; one object, made by the first report or cron;
- one cron trigger, every 5 minutes;
- the custom domain: one proxied DNS record and its certificate.

Two rate limits and a CPU limit of 50 ms per request are part of the Worker. Whether the CPU
limit also holds for the object is not documented.

The output of wrangler is not shown, because it contains settings. An error gives its exit code
and Cloudflare's error codes. Ctrl-C stops wrangler first, and then all temporary files go.

No `workers.dev` address, no preview addresses, no D1, KV, R2 or queue. Workers Logs
keep changes of state, errors and the cron drain check. They omit requests.

### Roll back to a Worker without Matrix alarms

The original Worker understands only four health reasons. It cannot deliver queued Matrix
alarms or `alarms_unreadable`. Mapping either to a health failure would mislead the owner.
Keep the current Worker, its receiver and the same SQLite object until delivery is complete.

1. On every Home, run `systemctl stop matrix-reporter.timer`. Wait for
   `systemctl show matrix-reporter.service -p ActiveState --value` to show `inactive` or
   `failed` on each. Leave Matrix running. It keeps alarms owed locally.
2. In Workers Logs for `matrix-control-plane`, find a **new** five-minute cron entry after
   the last reporter finished. Require `{"event":"alarm_outbox","drained":true}`.
   A missing entry or `false` blocks rollback, including when a send is awaiting retry.
   Restore the receiver and wait for acceptance. Never clear the outbox. If the pause
   approaches the 15-minute silence threshold, resume the timers and defer rollback.
3. With reports still paused, use the Deploy procedure above from the approved older
   revision, retaining the Fleet binding, object and receiver. Start each timer with
   `systemctl start matrix-reporter.timer` and confirm a healthy report. Also restart
   timers if rollback is abandoned. The older Worker monitors presence only. Restore the
   alarm-capable Worker before expecting new Matrix alarms to leave the Home.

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

`--alarms=<directory>` turns on the alarms of Matrix. The directory has two others in it:

| Directory | Written by        | File        | Content                                             |
| --------- | ----------------- | ----------- | --------------------------------------------------- |
| `owed`    | Matrix only       | `list.json` | What nobody has confirmed. Written every 5 seconds  |
| `stored`  | the reporter only | `list.json` | `taken`, and what the last answer said to be stored |

Matrix gets the same directory as `MATRIX_ALARM_DIRECTORY`. Both must be able to read the
file of the other, and neither to write it. A confirmation never lets work go on. If the
reporter cannot write `stored`, it still reports, and ends with exit code 1.

### Prove it

1. Start the unit by hand. It prints `"state":"healthy"`. Any problem is an exit code
   other than 0 and a line in the journal.
2. Stop the timer for 16 minutes. One message arrives. Start it: after 5 minutes the episode
   closes in Hermes, with one push without sound.

## Cost

**The object sleeps between two events.** All its state is in SQLite, its only timer is the
stored alarm, and nothing stays open after an event. An idle object that can hibernate is not
billed, even in the seconds before it does. Tests keep it so: one lets the runtime put the
object away in each phase, one refuses `setTimeout`, `setInterval` and `accept()` in `src/`.

One Home, 30 days, one report each minute. Timer and cron belong to the fleet, not to each
Home, so a second Home adds only its reports.

| Item                    | Reports | Timer         | Cron   | Sum                                       | Included in the paid plan |
| ----------------------- | ------- | ------------- | ------ | ----------------------------------------- | ------------------------- |
| Worker requests         | 43,200  | —             | 8,640  | 51,840                                    | 10 million                |
| Object requests         | 43,200  | 21,600        | 8,640  | 73,440                                    | 1 million                 |
| Rows written            | 43,200  | 21,600        | 0      | 64,800                                    | 50 million                |
| Rows read               | 302,400 | about 110,000 | 34,560 | about 0.45 million                        | 25 billion                |
| Active time, normal     |         |               |        | about 95 GB-s                             | 400,000 GB-s              |
| Active time, worst case |         |               |        | 94,000 GB-s                               | 400,000 GB-s              |
| Logs                    |         |               |        | under 1 MB: a few lines for each incident | 50 GB                     |

- **Measured** in the local runtime with `rowsRead` and `rowsWritten`, and one row for each
  `setAlarm()`: a report reads 7 rows and writes 1. With a list
  of alarms it reads 8, and one more for each alarm in it; only a new alarm or a change writes
  more. That is at most 43,200 more rows read a month. The requests stay the same. And a look by cron reads 4 and writes 0. A
  test keeps these numbers. The wakes of the timer were counted in a simulation of 30 days;
  the rows that they read are an estimate.
- Active time is a calculation with 128 MB. Normal: 10 ms for each event; a whole signed
  request took 2 ms locally. Worst case: 10 s for each event, as if the time until hibernation
  were billed. No use can exceed 332,000 GB-s, an object that never sleeps for 30 days.
- Without any quota, one Home would cost about $0.08 a month for rows and object requests, and
  $0.016 for Worker requests.

**Timer.** The object does not move its timer with each report. The old one stays, wakes it
once for nothing, and is set again. Silence is noticed at the same moment in both ways.

| 30 days                             | Rows written | Object requests | Price without quota |
| ----------------------------------- | ------------ | --------------- | ------------------- |
| One Home, set with each report      | 86,400       | 51,840          | $0.094              |
| **One Home, leave an earlier one**  | 64,800       | 73,440          | $0.076              |
| Two Homes, set with each report     | 172,800      | 95,040          | $0.187              |
| **Two Homes, leave an earlier one** | 108,000      | 116,640         | $0.125              |

**Hermes down for a day**, for each alarm that is owed: 147 attempts, 148 object requests,
about 300 rows written and 1,500 read. If each attempt waits for the full 15 seconds, and the
time until hibernation counted too, that is 470 GB-s.

**Cron.** Every 5 minutes, because a deployment cannot call the object without a new public
entry. It covers new settings, a Home that never reports, and a lost timer. The silence of a
Home that has reported does not depend on it. Hourly would save 7,920 requests a month, about
$0.004, and could delay the alarm of a Home that never reported by an hour.

**A flood without a valid signature** never reaches the object. A million requests cost **at most
$1.30** above the quota: $0.30 for the requests, and $1.00 if each one used the whole 50 ms of
CPU time. With 1 ms, more than a refusal should need, it is $0.32. The rate limits save only
CPU time; a refused request is billed too. The pages on prices name none for the rate limit
binding. Cloudflare offers a spending limit for the account, but it can stop all its Workers.

Prices of 2026-12-25: [Durable Objects](https://developers.cloudflare.com/durable-objects/platform/pricing/),
[Workers](https://developers.cloudflare.com/workers/platform/pricing/),
[logs](https://developers.cloudflare.com/observability/pricing/).

**Rule for later.** When Homes get a lasting connection, it uses the WebSocket Hibernation
API: `acceptWebSocket()`, and `setWebSocketAutoResponse()` for pings, never `accept()`. The
monitoring agent sleeps too. An alarm or a schedule wakes it, and it never polls.

## Remove

1. Stop and disable the timer on each Home, and delete `/var/lib/matrix-reporter`.
2. `node_modules/.bin/wrangler delete --name matrix-control-plane` in this directory, first
   with `--dry-run`. It is meant to delete the Worker, its secret and the object with its
   data. This has not been tried.
3. Check in the dashboard that the object, the custom domain and its DNS record are gone,
   and delete by hand what is left. Revoke the Hermes token and the Cloudflare token.

Matrix goes on without it: its alarms stay owed and in its log. To remove one Home,
take it out of `nodes` and deploy: an open alarm of it ends, and it is not missed again.
To change a key, replace it there and on the host.
