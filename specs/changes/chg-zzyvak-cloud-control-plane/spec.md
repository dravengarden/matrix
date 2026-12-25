# Cloud control plane for equal Homes

## Context

Status: **proposed**. Only a [prototype for presence](#prototype) exists, not deployed.
Work on the stages starts after the legacy Hub is gone (chg-n24pzc, Stage 11). Points marked **decided** were confirmed by the owner on
2026-12-25. All others are open until this change has been reviewed.

Today one Controller, a "Home", has all state, and Machines run the workers. Each
process reads its own TOML file. There will be more Homes. Then nobody should have
to edit files on each host, and a client has to find the right Home.

**Decided:**

1. The cloud manages the configuration of all of Matrix: every Home and every
   Machine. It is the only source of it, and the nodes synchronise from it.
2. There is no main node. Homes are equal, and each keeps its own sessions.
3. The cloud records which Home has which session. It runs no session.
4. If a Home is down, its sessions wait until it is back. No other Home takes over
   by itself. A Home that looks dead may still run behind a network fault. Then a
   prompt could be sent twice and an account be used in two places.
5. A Claude account belongs to one fixed Home and is never lent automatically.
   Nothing here may raise the risk of a ban: no extra prompts, probes, bursts of
   restarts or concurrency.
6. After the move to actors one host is still the only Home. The global version
   comes after that.

**Before sessions move to the ledger (`SESSIONS`, the next format).** Nothing in the
ledger has to change for this design. Three facts to keep in mind:

- **The `home_id` of the one Home is checked and final.** It is the `owner_scope` of
  actors and of `seen_ops`, and a Home refuses to start with another one
  (`home-epoch.json`). It is unique, and is never given to another Home.
- Actor names stay local (`session:<id>`). The global address is the pair (Home,
  name). chg-n24pzc says "Actor IDs carry the Home". That sentence is wrong and is
  corrected; the code stays.
- A session ID has 40 random bits and is checked in one Home only. So every record
  outside a Home uses the pair (Home, session ID), and an import refuses an ID that
  the Home already knows. A move between Homes later needs a new table, "who has it
  now", with a format number of its own.

**What exists and can be used:**

- The configuration schema with bounds, defaults and reload class
  (`src/config/schema.rs`), and an atomic writer that validates and keeps history
  (`src/config.rs::install`).
- A registry of all settings with an authority class: neutral, bounded, sovereign
  (`src/portolan/registry.rs`, req-v2c010).
- The check of the owner's passkey against keys pinned on the host
  (`components/server-auth/src/netmap/verify.rs`, req-ca5301).
- An edge Worker that forwards to Homes (`apps/matrix-edge-worker`). It knows
  exactly two of them, written into its code.

Cardea does not publish the signed netmap yet; only the receiving side in Matrix
exists. That is work in Cardea and is needed for stage G1.

## Options & Trade-offs

| Question | Decision | Rejected, and why |
| --- | --- | --- |
| Platform | One Cloudflare Worker and SQLite Durable Objects (DO) | **A Home as control plane**: it would be a main node. **Raft between Homes**: with two of them, neither may go on when the link breaks |
| D1 beside the DOs | No | Two stores need a hand-over between them for each change. One owner has little data. A revision, its rollout state and its audit row belong in one transaction. D1 can be added later as a copy for reports |
| Number of DOs | One `Fleet` object, and one `Account` object for each account | **All in one**: a restore of the configuration to an earlier time would also turn back who may use an account |
| Who decides on a session | The ledger of its Home. The cloud has an index that can be built again | **The cloud decides**: then no session starts while the cloud is away |
| Claude account | Fixed assignment without an end time | **A lease of ten minutes**: a running turn does not stop because a lease ends. Each cloud outage would stop Claude, and the restart after it is a burst |
| Path to Machines | Through the link to their Home, signed by the cloud | **Own connection of each Machine**: a second outgoing connection from the host that runs Claude, and more moving parts |
| Trust in the cloud's signature | Enough only inside limits that the owner signed | **Enough for everything**: who can deploy the Worker has its key, and so all nodes |
| Applying on the node | Write the known TOML file with the existing writer | **A new store in the node**: an older release could not read it |

## Decision & Invariants

### Parts

```text
 phone / desktop --- directory, app shell ---> Worker --- Fleet DO
      |                                          |          config, nodes,
      |                                          |          directory, audit
      +--- sessions, by LAN, overlay or edge     +------ Account DO, one per account
      v                                                     ^
   Home A                    Home B  --- one WebSocket -----+
      |                         |        from each Home
   its Machines             its Machines
```

| Part | Holds | Never holds |
| --- | --- | --- |
| `Fleet` object | Configuration, limits, rollouts, nodes and presence, session directory, audit | Prompts, transcripts, titles, credentials |
| `Account` object | Account key, its Home, highest generation, state | Email, plan, usage, tokens |
| Home | Its sessions, transcripts, prompts and credentials, and the last configuration | Authority over another Home |
| Cardea | Identity of nodes, clients and the owner | Matrix configuration |

A Machine serves **exactly one Home** at first. Reclaim of memory, spacing of starts
and account checks sit in the Controller today. Two Controllers on one Machine would
each count alone. This rule goes only after those checks are in the Machine.

### 1. Configuration

#### Classes

The classes of the registry decide who may change a value.

| Class | Who can change it | What the node checks |
| --- | --- | --- |
| **Neutral** | Owner, or an agent for the owner | Signature of the cloud, schema |
| **Bounded** | The same, inside the owner's **limits** | Also: value is inside the limits |
| **Sovereign, cloud** | Only the owner, by a new limits document with a passkey | Also: the owner's passkey signature |
| **Floor** | Only the host's administrator, in a root-owned file | The cloud can make it stricter, never looser |

The **limits** are one document for the whole fleet, with a counter. For each key and
node it says which values are allowed. The owner signs its digest with a passkey. The
node checks that itself, against the keys pinned in its root-owned machine floor, as
it does for the netmap. It never accepts a lower counter. So:

`effective value = cloud value, if inside the limits and inside the floor`

A value outside is refused; it is never cut to fit.

**What is stricter** is declared for each key in the schema and decides what needs the
owner. For a rate it is fewer, for an interval longer. For **every list** it is decided
by the entries, never by their number:

- A list that allows: the new one is a subset of the old one.
- A list that excludes or disables: the new one still has every old entry.
- Patterns are compared as text. Whoever replaces one by another has to show that it is
  stricter, and the node does not try to prove it.

Whatever cannot be proven stricter counts as wider.

**Two changes need the owner although they are stricter:** one that leaves no usable
Provider (`plugins.disabled`), and one that leaves no Machine that accepts sessions
(`capacity.draining`). The owner signs that one change with the passkey. The Home checks
this too, for itself and for its Machines before it passes a bundle on, since a single
Machine cannot see the others. So the cloud alone cannot close Matrix.

**Settings that reach Claude are sovereign**, whatever the registry says today: all of
`usage.*`, `accounts.native_claude_*`, `accounts.hold_after_restore`,
`plugins.repin_*`, `plugins.auto_update_*`, `sessions.*reclaim*`,
`sessions.supervisor_enabled`, `automations.*` for starts and runs, and
`capacity.max_sessions` of a Machine that runs Claude. They decide how often workers
start and how often the Provider is asked. For these keys the limits have **no range**:
the owner signs the exact value for each node. A shorter idle time and a longer one can
both cause restarts, so inside a range the cloud could still choose the worse end.

#### Inventory

From the schema: 78 Service and 45 Device settings. "Cloud" means the cloud has the
value and the node keeps a copy.

| Service group | Keys | Goes to | Class |
| --- | --- | --- | --- |
| `capabilities.*` | 8 | Cloud | Bounded |
| `projects`, `notifications` | 2 | Cloud | Neutral |
| `telemetry`, `evals` | 4 | Cloud | Bounded |
| `diagnostics` | 3 | Cloud, except `signal_source_catalog`: a path on the host, **local** | Neutral |
| `memory.home_machines`, `browsers.default_machine` | 2 | Cloud | Bounded |
| `browsers.standalone`, `accounts.machine_browser` | 2 | Cloud | Sovereign |
| `usage.*` | 4 | Cloud | Sovereign |
| Other `accounts.*` | 8 | Cloud | Sovereign. The deprecated `antigravity_admission` is not imported |
| `plugins.*` | 9 | Cloud | Bounded; `repin_*` and `auto_update_*` sovereign; `disabled` can gain entries, except the last usable Provider; losing one is wider |
| `sessions.*` | 9 | Cloud | Reclaim and supervisor sovereign; the two cache lists bounded |
| `providers.antigravity` | 1 | Cloud | Bounded |
| `automations.*` | 14 | Cloud | Sizes, retention and counts of revisions bounded; the others sovereign |
| `experiments.*` | 7 | Cloud | Sovereign, as "operator only" today |
| `doc_translation.*` | 3 | Cloud | Bounded |
| `delegation.*` | 2 | Not moved. Deprecated; removed first | — |

| Device group | Keys | Goes to | Class |
| --- | --- | --- | --- |
| `auth.pinned_custody_allowed` | 1 | **Local floor.** Who can deliver a credential must not allow its storage. Removing an entry deletes data for good, so the cloud cannot do that either | Floor |
| `browser.ipv4_only`, `browser.ipv4_per_unit` | 2 | **Local floor**, they depend on the host's sandbox profile | Floor |
| Other `browser.*` | 16 | Cloud | Bounded |
| `execution.user_mcp`, `user_mcp_allowlist` | 2 | Cloud | Sovereign: they start programs |
| `execution.mcp_idle_stop_sec` | 1 | Cloud | Bounded |
| `capacity.*` | 2 | Cloud | Bounded; `max_sessions` sovereign where Claude runs; `draining` of the last open Machine needs the owner |
| `code`, `disk`, `retention`, `connection`, `diagnostics` | 7 | Cloud | Bounded |
| `file_buffers.*` | 6 | Cloud | Bounded; an `excluded` list that lost any old entry is sovereign |
| `automations.*` | 8 | Cloud | Bounded |

Outside the two files:

| Today | Examples | Goes to |
| --- | --- | --- |
| Start-up address and identity | `--data-dir`, `--state-dir`, `--machine-id`, `--service-id`, `--controller-url`, `--bind`, `--public-origin`, sockets, `--home-admission-config`, new: address and keys of the cloud | **Local.** Needed before the first contact |
| Secrets and paths to them | Database URL, tokens, enrollment token, intake token file, vaults, signing keys | **Local, always.** The cloud never sees the value. It shows "present" or "missing" |
| Sign-in and trust | `--auth-config`, `--core-security-config`, `--cardea-oidc-config`, artifact public key, plugin host policy, owner passkey pins | **Local floor.** A cloud that could change its own trust would have no limit (req-kymd01) |
| Rollback floors | Reader floors for ledger and environments, writer policy | **Local.** Written by the activator |
| Provider placement | `--provider-runtime-machine`, `--placement-policy`, `--colocated-machine`, `--allow-colocated-trusted-unattended`, egress and isolation files | **Local floor.** The cloud can remove a choice, never add one. The Claude pin is here |
| Preference in placement | `--provider-preferred-runtime-machine`, `--execution-runtime-machine`, project placement | Cloud, bounded, chosen from what the floor allows |
| Behaviour set as a flag | `--code-cache-bytes`, `--code-navigation-admission`, retention and size of telemetry, `--intake-provider`, `--intake-machine` | Cloud, bounded. They first become schema fields; the flag stays for one release |
| Files and programs on the host | Workspaces and storage roots, web root, plugin catalog, components manifest, `--vela-*`, execution environment | **Local.** They name paths that the host's configuration creates |
| NixOS units | cgroup limits, users, mounts, firewall, sudo | **Local.** The cloud gets no way to change a host |
| Settings in the main Store | Machine maintenance switches | Cloud, as values of that node |
| | Roles, registration, administrators, session limits of people | Each Home's auth file, until G6 |
| Preferences, agents, skills, routes, automations, overlays | Registry rows of bucket B, req-v2c010 to req-v2c012 | Cloud in stage G6. Their texts are prompts, so they are **sealed** to the Homes: the cloud has the ciphertext and its digest |
| Settings of one session | Tools, budget, model options | **Home.** Part of the session, not configuration of a node |

For everything that stays local each node reports name, class and "set" or "not set",
without paths or secrets. So the cloud's view of a node is complete, and shows what it
does not control. A test fails if a flag, field or file has no line in the registry.

#### Data and revisions

- There are three layers: fleet, role (`home`, `machine`, `runtime-only`) and node. The
  narrower one wins, key by key; a list replaces the whole list.
- A change creates one new **revision** of the whole set. Revisions are never edited. A
  rollback is a new revision with old content.
- A node gets a **bundle**: its node ID, a number that only grows for that node, the
  revision, the values that concern it with their layer, the limits document with the
  owner's signature, and the cloud's Ed25519 signature over the canonical JSON
  (RFC 8785).
- A bundle for another node, with a number that is not higher, or with an unknown
  signature is refused.
- The node stores the highest bundle number and the **newest limits document** on their
  own, outside the backup, as the revocation floors are. Valid newer limits are stored
  even if the bundle around them is refused.
- A node pins two public keys of the cloud, the current and the next, so the key can be
  changed without a visit to each host.

#### Synchronising

1. A Home holds one WebSocket to `Fleet`. The cloud sends only a hint, "revision 41
   exists". The Home then pulls its bundle and those of its Machines, and passes each
   on. The Machine checks the signature itself, so the Home cannot change it.
2. A hint can be lost, so nothing depends on it. The Home compares number and digest of
   its own bundle and those of its Machines with the cloud at each start, **at each
   reconnect**, and **once an hour while the socket is open**. Without a socket it asks
   every 15 minutes. Each time has a random delay.
3. The node checks signature, number, schema, order of related values, limits and
   floor. One wrong value refuses the whole bundle.
4. It stores the bundle, marks it "on trial" and writes the values of class `live` to the
   TOML file with the existing writer. The process sees them as it sees a hand edit
   today. Values of class `restart` stay **pending** beside the file. If the live values
   are not valid without them, the whole bundle is pending.
5. It reports number, digest and state: applied, pending until a start, or refused with
   the key and reason. The cloud shows a node as done only when nothing is pending.

**A configuration change never restarts anything.** The cloud has no command for restart,
stop, prompt or sign-in. Pending values wait for the next release or maintenance.

**Start with pending values.** The process stores the mark "start on trial" first, then
starts with them. Only after a good trial are they written to the file, which becomes
the new **last good start-up configuration**. So the file always holds values that a
real start has passed. If the process starts again while the mark is set, it uses the
file and refuses the pending values. If it runs but the trial fails, the file stays as
it was and the node reports it. The owner decides when to restart.

**Automatic return.** A trial lasts 10 minutes, on the clock that counts since boot. It
ends well if the process still runs, answers, can write its ledger, and has again each
Machine that it had before. Otherwise the node goes back to the last good values,
remembers the bad number and reports it. No check sends anything to a Provider.

**A return never gives back a permission.** Each old value is checked against the newest
limits and the floor, as a new one is. For a value that fails:

- If the newest limits name one exact value, the node takes that one.
- Otherwise only the function of that key closes. It accepts no new work, a running turn
  ends normally, and the node reports it. Everything else goes on.

**Starts after a crash.** A return may not cause a wave of worker starts. This is how the
code behaves today (`claude_pace.rs`): the clock between two starts is in memory, but a
new process counts its own start as the last one. So the waiting sessions of a named
Claude account start at least 15 seconds apart over any number of crashes, and a loop
shorter than that starts none. What a crash does lose is the list of sessions that had
their turn. So a slower loop has no upper count: it can go on with up to one start every
15 seconds, as long as sessions wait. Before stage G1d each Home therefore stores its
last process starts. After two unplanned ones within 10 minutes, waiting Claude sessions
and automations start only once the process has run for 10 minutes, and new sessions of
agents, calls and automations wait with them. A prompt that a person or an agent sends to
a running worker still goes. One that needs a worker start waits and shows why, also when
a person sends it. The only exception is a new session that a signed-in person opens by
hand: it starts, with the normal admission of its account.

**Staged rollout.** One chosen node gets a revision first. After its good report and 30
minutes, the others follow one at a time. **A pending value is not a good report:** the
rollout waits until that node has really started with it and passed the trial. The first
bad report stops the rollout and returns the changed nodes. The node that runs Claude is
always the last. While only one Home exists there is no smaller step for `home` values.
There the comparison before the change and the automatic return are the protection.

#### Special cases

| Case | Behaviour |
| --- | --- |
| First start, cloud reachable | Node proves its identity, gets its bundle, then opens |
| First start, no contact | Starts with the file it has, or the built-in defaults. It is shown as "never synchronised". Anthropic accounts stay closed |
| Days without the cloud | The last good bundle has no end time. The node goes on. Later it applies only the newest revision, not each one between |
| Wrong clock | No decision on configuration uses the time of day, only numbers. A clock so wrong that TLS fails is the same as "no contact" |
| Older release after a rollback | The **complete** file is checked with the rollback release's own `matrix config check`, and written only if it passes. So a new key, a wider bound or a new choice of a known key is held back and reported until that release is no longer the target |
| Cloud restored to an earlier time | `Fleet` first only reads. It compares number, digest, content and rollout state with every node, and takes a newer revision back from the nodes. If the newest content of a fleet, role or node layer cannot be recovered, or a node has not answered, **writes to that layer stay frozen** until the owner decides. Only then does it continue, above the highest number |
| Cloud taken over | It can move values inside the signed limits, hold back changes and show wrong states. It cannot widen a limit, change a value that reaches Claude, close the last Provider or Machine, move a Claude account, read a transcript or start a turn. The way out: change the authority switch on each node to `file`, and change the key |
| Urgent and the cloud is away | `matrix config override` on the host, as administrator. It lasts at most 24 hours, stays inside the floor and the newest limits, and is reported at the next contact |

#### Editing

- **Owner:** the settings page of any client, or `matrix config` with the target fleet,
  role or node. The page shows the old value, the new value and the nodes concerned. A
  change that needs new limits asks for the passkey in Cardea.
- **Agent:** the known MCP actions `configuration.schema`, `configuration.get` and
  `configuration.service_set`, with an added target. The Home adds the session and the
  operation ID and passes it on. An agent can apply neutral values and bounded values
  inside the limits. Anything else becomes a proposal that waits for the owner. All
  refusals of req-cf3w93 stay.
- Every change names the revision it was made on. If another one came first, it is
  refused and shown again; it is never merged silently.
- **Audit:** who (person, agent, session), when, from which revision, old and new value,
  approval, and the report of each node. Rows are kept for a year. One Home fetches a
  signed export each day, so the history does not depend on one company.

#### From the files to the cloud

There is no fixed day. A switch in the local start-up file, `config_authority`, is
`file` or `cloud` for each node.

1. **Report.** The node sends its effective values and where each came from. Nothing
   depends on it.
2. **Import.** The cloud makes them the values of that node. The owner looks at them
   and signs the first limits. They are drawn around the values of today; those that
   reach Claude are exactly the values of today.
3. **Compare.** The cloud sends bundles. The node calculates what it would write and
   compares, for at least one release. Any difference stops the move.
4. **Switch.** The file is now written by the node. Its content is the same, so nothing
   changes for the running process. A hand edit is reported and replaced.
5. **Tidy up.** Equal values move from the nodes up to role and fleet. The effective
   values must stay the same, and the cloud checks it.

The way back is `config_authority = file`. The last file is complete and in the known
format, so an older release starts with it.

### 2. Sessions and accounts

#### Session directory

`Fleet` has one row for each session: Home, session ID, creation time, and later the
Home it moved to. No title, project, account or activity.

- The Home's ledger decides. The Home reports created and deleted sessions in batches,
  after its own commit. A session starts without waiting for the cloud.
- After each connection Home and cloud compare count and digest. On a difference the
  Home sends its whole list. So the directory can always be built again.
- A link to a session carries the Home. The directory answers for links without one
  and, later, for sessions that moved.
- Nobody takes a decision with an effect from the directory.

#### Which account is meant

The cloud must recognise one Claude account under two local IDs. Each Home makes its
own account IDs, and `identity_fingerprint` contains the Provider, so two Providers of
one vendor give two fingerprints. The **account key** is a SHA-256 over a fixed label,
the vendor, and the vendor's own account ID as verified at sign-in. Neither Home,
Provider nor local ID is part of it.

It is not keyed with a secret of the fleet. If two Homes had different secrets, they
would get different keys, and the protection would fail without a sign. The vendor's ID
is random, so the key does not reveal who it is. For a vendor whose ID can be guessed,
such as an email address, the cloud could test a guess. This is accepted.

An Anthropic account without a verified identity can be used only on the Home where the
floor already allows it.

#### Claude: a fixed assignment

Three locks are independent of each other. Each alone prevents use by a second Home.

| Lock | Where | Rule |
| --- | --- | --- |
| 1. Floor | Root-owned file of each Home | Lists the Anthropic accounts it may use. The default is none. So a new Home cannot even begin such a sign-in |
| 2. Assignment | `Account` object, and a signed receipt in the Home | One Home and one generation for each account key, signed by the owner. **No end time.** The Home needs its receipt, not the cloud |
| 3. Machine | The Machine that has the credential | Obeys only the Home and generation it has stored, for starts, prompts, sign-in and usage reads. A higher one needs the owner's signature |

- A cloud outage changes nothing for the assigned Home, however long it lasts.
- No code path in the cloud or in a Home moves an assignment by itself.
- A second Home that asks for an assigned account gets "belongs to another Home". It
  sends nothing to the Provider.
- All use goes through the one account gate that exists: start, prompt, usage read,
  renewal, sign-in, automation, reset. The receipt is one more check there. It adds no
  request.
- **An old state cannot come back.** The Home keeps the receipt, the highest generation
  it has seen and "given up" outside its backup. The `Account` object keeps the highest
  generation too, and the Machine from lock 3 on. Each refuses a lower one, and a Home
  refuses the generation that it gave up. A receipt counts only with the owner's
  signature, so the cloud's key alone cannot make a higher one.
- A Home that lost this record keeps Claude closed until the owner signs a new
  generation. The cloud's copy alone is not enough. After any restore the existing hold
  (`accounts.hold_after_restore`) applies too. A whole disk that is put back brings an
  old record with it, and software on it cannot see that. So the restore procedure
  deletes the record before the first start.

**Moving an account to another Home** happens only by the owner's order, with a
passkey that names account, old Home, new Home and new generation:

1. The object changes to "releasing". Nobody may start anything new.
2. The old Home closes its gate. A running turn ends normally; only the owner can stop
   it early. Then it stores "given up, generation n" outside its backup and confirms.
3. The Machine with the credential checks the owner's signature, waits until no process
   of the old Home is left, stores the new Home and generation, and confirms.
4. After both, the object assigns the account to the new Home. There it starts
   **held**. The owner releases it, and the known spacing applies.

If the old Home is dead, step 3 alone is enough only if the credential was never
anywhere but on that Machine. Otherwise the account stays closed until the Home is
back or the old credential is proven dead.

**Before lock 3 exists (G7), no account moves unless the old credential is proven dead**,
even if the old Home confirms: a Home restored from a backup could still use it. Proven
means that the owner revoked it at the vendor, saw it there, and says so in the signed
order. Matrix does not test it with a request. Time never counts as proof.

#### Other accounts

Each account of another vendor also has one Home. A second Home that needs the same
vendor signs in to another account.

**Later, not part of this change: lending such an account to another Home.** It would
need a change of its own, and two conditions. The Machine that runs the workers must
enforce the end of the loan itself, also when the borrower hangs or is cut off. And the
early return must be signed by the borrower and checked by the owner's Home, so that the
cloud alone cannot call a loan over. Claude accounts stay excluded.

#### Moving a session (stage G5)

This happens on the owner's order, between two Homes that are both connected. It has
the steps of "Moving a session" in chg-n24pzc with a second ledger as the target. No
turn may be open, and each unconfirmed prompt must be settled first. The source stores
"handed over, number n + 1" and closes the session. Then the target opens it, and the
directory follows. A crash in between leaves the session closed at both, never open at
both. Its account must be assigned to the target, so Claude sessions move only with
their account. The move has a design of its own before G5.

### 3. Clients

- **One address.** The Worker serves the app, the list of Homes and the directory. The
  phone signs in once with Cardea.
- **Data goes to the Homes.** The client has one connection, one local data set and one
  outbox for each Home. It takes LAN, overlay or edge as in req-ca5303. The Worker
  forwards as today and stores nothing. The list of Homes comes from the netmap, no
  longer from code.
- **One list.** The client joins the lists by (Home, session ID) and sorts them by last
  activity. Folders stay with their Home. A folder of the same name can be shown as
  one, but moving a session into the other Home's folder is a session move. A new
  session names its Home; the default is the last one used.
- **An action goes to one Home**, with its own operation ID. An action over two Homes
  is two actions with two results.

| Down | What the phone does |
| --- | --- |
| Cloud | The installed app starts from its cache with the last list of Homes and connects by LAN or overlay. Each Home also still serves the whole app at its own address. Only through the edge nothing works |
| One Home | Its sessions stay in the list, grey, with "waiting for this Home". Cached text can be read. New messages stay in the outbox of that Home and are sent only to it |
| Cardea | Existing sign-ins work until their end. No new device and no approval |

A browser binds its key to one address. So a phone registers a key for the common
address and one for each Home's address, in one procedure. Otherwise the way back is
closed when it is needed. The native app has one key for all.

Notifications come from each Home directly. A browser accepts one sender key for each
subscription, so the Homes share one push key pair, sealed from Home to Home. The cloud
does not have it.

### 4. Security and privacy

**Identity.** Cardea stays the only place for identity. A node signs a fresh challenge
with its Node Key. The Worker checks key, role and generation against the current
netmap. A Home can speak for itself and its Machines only. The cloud issues no
identities, and its database has no list of keys of its own.

**What the cloud sees:** names and roles of nodes, settings, project patterns in
settings, session IDs with creation time, account keys, times of connection, versions
and results. **What it never gets:** prompts, transcripts, titles, file names, code,
credentials, emails, usage and texts of agents or skills. The report format has a closed
list of fields, and a test checks it with planted secrets. Traffic forwarded for a
browser passes through Cloudflare in the clear for a moment, as already accepted in
req-ca5304.

**A stolen deploy token** lets someone replace the Worker, read its data, sign bundles
and serve changed web code.

| He can | He cannot, because |
| --- | --- |
| Change values inside the limits; stop updates | Widen a limit: the owner's passkey is checked on the node |
| Say that an account is free | Get Claude used by a second Home: locks 1 and 3 are on hosts |
| See the metadata above | Read prompts or credentials that were stored: they are not there |
| **Serve changed code to a browser that opens the common address, and act there as the user while it is open** | Do the same in the native app, which carries its own signed code, or at a Home's own address by LAN or overlay |

The last line is the largest risk and is not new; it exists for the edge path today.
Measures: the token can deploy this one Worker only, lives outside the reach of agents,
and each deployment needs a Cardea approval (req-ca5302). An independent job on a Home
compares the served files with the approved digest and warns. The passkey approval of
limits is confirmed in the Cardea app and shows the values, not only a digest. The Worker
is separate from Cardea's, with a token of its own.

### 5. Cost, failures, tests

**Cost.** Prices and included amounts were read on 2026-12-25 in the public Cloudflare
documentation. The calculation is for 10 Homes, 200 session changes a day and 100 app
starts a day.

| Item | Per month | Included in the paid plan |
| --- | --- | --- |
| Requests to DOs (app starts, bundles, reports) | under 60,000, with the hourly comparison | 1 million |
| Heartbeats every 30 s | about 860,000, answered by the platform without waking the object, not charged | — |
| Active time, 128 MB, 10 s each time | under 77,000 GB-s | 400,000 GB-s |
| Rows written | under 100,000 | 50 million |
| Storage | under 100 MB | 5 GB |

So there is no cost beyond the plan itself. Three rules keep it that way: sockets use
hibernation and the automatic answer, no DO has a repeating alarm, and presence is
written only when it changes. A Home without its socket polls the Worker, which answers
"nothing new" with one read. A daily limit on requests per node protects against a loop.

**Failures.**

| Failure | Effect | Way out |
| --- | --- | --- |
| Cloud or its region away | No edits, no directory. Homes go on | Nothing to do. A DO does not change its region |
| Home cut off from the cloud | Goes on; its sessions stay its own | Compares after reconnecting |
| Home away | Its sessions and accounts wait | No takeover (decided) |
| Bad configuration | First node returns by itself, inside the newest limits; rollout stops | New revision |
| Old backup of a Home put back | Its Claude accounts stay closed | The owner signs a new generation |
| Home and its Machine cut off from each other | As today; the Machine keeps the last bundle | Reconnect |
| `Fleet` damaged | Homes go on | Restore to a time within 30 days, or from the daily export; then compare with the nodes as in "Special cases" |
| `Account` lost or restored to an earlier time | The Home's receipt and the Machine's lock still hold | Built again only from both, by the owner |
| Two hosts claim one Home ID | The Node Key of the netmap decides; the other gets no connection | Owner removes one |
| New Worker with an error | Nodes refuse what they cannot check | Previous Worker version; the message format of the release before is always read |
| Cardea away | Running connections go on until the netmap ends | See open question 1 |

**Tests.**

- A model of account object, two Homes and a Machine, with lost, late and repeated
  messages, crashes, reboots, wrong clocks, a stolen cloud key, and a restore of each
  part to any earlier time. The property: never two Homes with a process on one Claude
  account, however wrong the clocks are.
- Limits narrowed, then a return: no withdrawn permission comes back, and only the
  affected function closes. Lists with an entry replaced at the same length.
- A restart value that fails only at the real start, and a crash at each step of it. The
  process starts with the last good file, and the rollout has not gone on.
- A lost hint with the socket open. `Fleet` restored to a time before a confirmed
  revision, with all nodes and with one missing.
- Repeated crashes, returns and release rollbacks with waiting Claude sessions: the
  spacing holds, and after the second unplanned start none of them starts by itself.
- The Worker and its DOs run locally in `workerd`; no test needs a Cloudflare account.
- The same test vectors for bundles, limits and receipts in Rust and TypeScript, with
  each field changed once.
- Every key of the schema passes import, bundle and written file with the same
  effective value. The previous release then starts with that file. Values that only
  the new release allows are held back.
- The Claude check of chg-n24pzc, Stage 4: old and new release with a fake Claude
  Machine, for start, bundle, return, cloud outage and reconnect. The new one may not
  send more. No test uses a live account.
- Client: both Homes, one Home, no cloud, wrong Home for an outbox entry.

### Open questions for the owner

1. **How long may a Home work with its own remote Machines while Cardea is away?**
   req-ca5301 says at most 24 hours. After that, sessions on remote Machines stop,
   which contradicts "a Home goes on for days". Recommended: 7 days between a Home and
   its own Machines, and 24 hours as today for clients and other Homes. The price: a
   Machine that was removed could be used for up to 7 days by someone who also blocks
   the contact to Cardea.
2. **May the cloud have names of Machines and projects and the values of settings in
   the clear?** Recommended: yes. Texts of agents, skills and automations only sealed.
3. **Is the common web address acceptable, although changed code there could act for
   the user?** Recommended: yes for daily use, with the comparison job; the native app
   for approvals.
4. **Lock 3 needs one host release on the Machine that runs Claude.** Recommended: yes,
   alone and as the last step. Until then a Claude account can move only after its old
   credential was revoked at the vendor.

## Migration / Compatibility

Each stage is a few small releases. Each has a switch and a way back. There is no G4: it
was lending of accounts, now under "Later".

| Stage | Result | Way back |
| --- | --- | --- |
| **G0. Prepare** (now, no code in the way of the Hub's end) | `home_id` is final (checked); sentences in chg-n24pzc corrected | — |
| **G1. Cloud configuration** | a) Worker and `Fleet`, Homes connect and report, read only. b) Import, limits, comparison. c) A Machine without Claude switches. d) The Home switches. e) Editing in client and MCP | `config_authority = file` |
| **G2. Directory and one address** | a) Homes report sessions. b) App from the common address with one Home. c) Client that can hold several Homes, tested with a second one that is empty | The Home's own address |
| **G3. Second Home** | **First** the account key, the `Account` object, floor and receipts, observed and then enforced. Then the second Home with sessions and accounts of its own | Switch off the second Home; the first is not affected |
| **G5. Sessions move between Homes** | Own design and ledger format | Move back |
| **G6. Sealed documents** | Preferences, agents, skills, routes and automations equal on all Homes | Each Home keeps its copy |
| **G7. Machine that runs Claude** | Its file from the cloud, and lock 3. One release, alone, with its own approval and a passed comparison | Previous release; the lock keeps its last state |

**One change to the order** shown to the owner: the *assignment* of accounts comes at
the start of step 3, not in step 4. Without it nothing in software would stop a second
Home from signing in to the same Claude account. Step 4, leases for other accounts, is
no longer part of this change.

- Until G7 the settings of the Machine that runs Claude stay in its file. The cloud
  shows them as reported. Its host, worker, Plugin and outgoing connections do not
  change in G0 to G6.
- G1 needs from Cardea: the published netmap, and a passkey approval over a limits
  document. Until the netmap exists, a) can run with a pinned Node Key for each Home.
- In G3 the Home claims the accounts it has, and the owner signs all of them once. The
  claim sends nothing to a Provider. The receipt is enforced only when each account has
  one, so the change stops no session.
- Design, message formats, test vectors and the model can be done before the Hub is
  gone. They touch no running code.

### Prototype

The owner decided on 2026-12-25 to build a prototype before G1 and to refactor it later.
It is `apps/matrix-control-plane`; its README is the runbook. It is not deployed. The first
deployment opens a path from outside, so the owner approves it first (req-ca5302).

**What exists.** A Worker and the `Fleet` object, for presence only. A small program on
each Home, outside Matrix, sends one signed report a minute and says separately whether
Matrix answers its health check. After 15 minutes of silence the object raises a P1, and
after 3 minutes without a good health check another one. A Home that is in the settings but
never reports counts as silent. Each incident is told once when it opens and once when it
ends. Alarms go through a general interface; Hermes is one adapter.
There is no configuration, directory, account, limit or bundle in it, and it can send
nothing to a node. An outage of Cloudflare is not noticed.

| Interim | Must become | When |
| --- | --- | --- |
| A key for each node (P-256, as Node Keys), pinned in a variable of the Worker | Node Key, role and generation from the netmap. Only the lookup of the key changes | When Cardea publishes the netmap, and before any other function trusts the identity |
| One HTTPS report a minute, and the last one is stored each time | The WebSocket of the Home, with hibernation; presence is stored only when it changes. The separate reporter stays, as it must outlive Matrix | G1a |
| Hermes token as a secret of the Worker | A token of Hermes that can only post events. Its present token can do more and must not be used | Before the first deployment |
| A cron trigger every 5 minutes, so that the object sees new settings and a Home that never reports | Not needed once a deployment can call the object with a signature | G1a |
| Tables without a version | Versioned schema | Before the object holds anything that a report cannot build again (G1b) |
| Own lockfile, own check `just control-plane-check` | Part of the common gate | G1a |
| Open alarms of the monitoring on the host are not passed on | A new closed field in the report | With that monitoring |

The object sleeps between two events and is billed only for them. This stays a rule: no timer
in memory, no open connection, and the Hibernation API for the WebSocket of G1a.

The prototype is evidence for none of the requirements below. It keeps to req-gc7a06: a
report has a closed list of fields, and an unknown one refuses it.

### What this replaces

Each row takes effect with its stage, not with this text.

| Where | Now | Then | Stage |
| --- | --- | --- | --- |
| chg-24jrxg, Decision | "No Matrix D1, custom Durable Objects" | Durable Objects for the control plane. Still no D1 | G1 |
| req-4p2k7d | Each process owns an independent file | Cloud is the source, the file is the node's copy. See Delta | G1 |
| req-4p2k7e | Writes are serialised on the file | Writes are serialised in the cloud. See Delta | G1 |
| req-cf3w93 | Refusals at the Home | Unchanged, and also in the cloud and by the limits | G1 |
| req-v2c010 | Sovereign values never leave the host | Sovereign values with a floor stay; the others need signed limits | G1 |
| req-v2c011 | The Controller's database is the source of Blueprints | The cloud is; the mirror gets its daily export | G6 |
| req-v2c012 | Compiled in the Controller | Same gates, in the Home before it seals | G6 |
| req-4p2k7a in chg-24jrxg | Two named Homes | Every node with the role Home in the netmap | G3 |
| req-ca5301 | Remote access ends after 24 hours | Depends on open question 1 | G1 |
| req-ca5302 | List of approved actions | Adds limits and account moves | G1, G3 |
| req-ca5304 | Two fixed names; one address per Home | Names from the netmap; adds the common address | G2 |
| req-a8k2pb | One subscription can sign in on two Machines | Only inside one Home | G3 |
| chg-n24pzc, section on the second Home | Actor IDs carry the Home; ten-minute leases for all but Claude | Address is (Home, name); one fixed Home for every account | G0, G3 |
| chg-n24pzc, Stage 12 | Second Home | G2 and G3 of this change | G3 |
| `docs/configuration.md`, `AGENTS.md` | "Where a setting belongs": file, never a database | Cloud by default; local only for the groups above | G1 |

Unchanged: Cardea as the only identity, root-owned floors, the two permission levels,
the three routes of req-ca5303, one writer per Home (req-ab5302), and all Claude rules
of chg-n24pzc.

## Delta

### ADDED req-gc7a01: The cloud is the source of node configuration

Every setting of a Home or Machine is in the cloud or on a closed list of local groups
with a reason. A node applies only a bundle for its own ID with a higher number, a
valid signature, a valid schema, and values inside the owner's newest signed limits and
the host's floor. It reports the result and returns to the last good values if the trial
fails; a return passes the same checks. A value of class `restart` stays pending, and
counts as applied only after a real start with it has passed. A node that missed a
message finds the newest revision by itself. The written file is always accepted by the
rollback release. Missing contact never expires a configuration, and no configuration
change restarts a process.

- Verified-by: manual:Change each field of a bundle once, replay an older one, stop the process during a trial and during a start with pending values, narrow the limits before a return, lose a hint, and keep a node offline for a week. Require the last good values that the newest limits allow each time.

### ADDED req-gc7a02: Only the owner widens a limit

The node verifies the owner's passkey signature over the limits against locally pinned
keys, and never accepts a lower counter. For a setting that reaches Claude the owner
signs the exact value. A change of a list is stricter only if its entries prove it;
whatever is not proven counts as wider. The signature of the cloud is not enough to widen
a limit, change a floor, cause more starts, prompts or usage reads for an Anthropic
account, or leave no usable Provider or no Machine that accepts sessions.

- Verified-by: manual:With the cloud's signing key, send values outside the limits, old limits, unsigned limits, lists with a replaced entry, another value for a Claude setting, and the closing of the last Provider and Machine. Require a refusal on the node.

### ADDED req-gc7a03: A Home needs no cloud for its own sessions

A Home creates, runs and stops its sessions and uses its assigned accounts without the
cloud, for as long as an outage lasts. The directory is an index built from the Homes'
ledgers. No Home takes over a session of another one that is not reachable.

- Verified-by: manual:Cut the cloud off, restart the Home, run and create sessions, then reconnect and compare the directory. Stop one Home and require that the other starts none of its sessions.

### ADDED req-gc7a04: An Anthropic account belongs to one Home

The assignment has no end time and is never lent or moved automatically. A Home without
the entry in its floor and a valid receipt sends nothing for that account, a sign-in and
usage read included. A move needs the owner's signed order and proof that no process of
the old Home is left; without the lock on the Machine it needs the old credential to be
revoked. An elapsed time is no proof. No restore of a Home or of the cloud makes an
older generation valid again. Assigning, checking and moving send
nothing to the Provider, and the account starts held after a move.

- Verified-by: manual:Run the model with partitions, crashes, restores and arbitrary clocks. Then try both Homes against a fake Claude Machine and require at most one with a process.

### ADDED req-gc7a06: The cloud holds no content and no credentials

Reports and records use a closed list of fields. Prompts, transcripts, titles, paths,
emails and secrets are not among them. Documents with free text are stored only sealed
to the Homes.

- Verified-by: manual:Plant marked values in each source on a node and search all messages and stored rows for them.

### ADDED req-gc7a07: A client works with each Home on its own

A client keeps data set, connection and outbox for each Home and identifies a session by
Home and session ID. A Home or cloud that is down does not block the other Homes. A
queued action is sent only to the Home it was made for.

- Verified-by: manual:Use two Homes with equal session IDs, stop the cloud and then each Home, and check list, reading and outbox.

### MODIFIED req-4p2k7d @ sha256:4a174c3f9ab2: One schema per enforcing process

Service and Device each have one schema and one effective document (schema 1). The
cloud is the source of its values where `config_authority` is `cloud`; the node then
writes the TOML document itself, as its last applied copy. Where it is `file`, the
document is edited on the host as before. Identity, wiring, secrets and floors remain
inputs of the host. Settings of a session belong to its Home.

- Under the Service data directory or Machine state directory, prefer
  `config/matrix-service.toml` or `config/matrix-device.toml`, with the
  earlier filenames retained for compatibility.
- Each schema declaration supplies the kind, bounds, default, reload class, authority
  class, the direction that is stricter, and description. Typed keys, CLI
  schema/explain output and checked-in examples derive from the same declarations.
- Missing files yield defaults. Invalid schema, syntax, names, bounds or
  units produce diagnostics instead of silently accepting the candidate.

Source: `src/config.rs`, `src/config/schema.rs`, `src/config/compat.rs`.

- Verified-by: `test:src/config/tests.rs::every_typed_key_matches_a_declared_field_of_its_kind`
- Verified-by: `test:src/config/tests.rs::checked_in_examples_match_the_schema`
- Verified-by: `test:src/config/tests.rs::missing_file_yields_defaults_and_valid_values_override_them`
- Verified-by: `test:src/config/tests.rs::ranges_units_schema_and_syntax_are_enforced`

### MODIFIED req-4p2k7e @ sha256:5e2dcca72d4f: Validated reload and serialized writes

A running process applies only valid live-class changes; restart-class
values stay effective at their startup values until restart.

- Poll interval is five seconds. Validate a candidate with
  `matrix config check` before installation; preserve the previous valid
  document and bounded history.
- With `config_authority = cloud`, changes are made against a cloud revision and refused
  if another one came first. The node replaces a hand edit, except for a local override
  by the administrator, which ends after at most 24 hours.
- With `config_authority = file`, typed agent patches compare the observed persisted
  revision, serialize competing writers and recheck original authority after waiting.
- New settings expose scoped discovery/control through the existing typed
  API, or document a concrete exception; a writable policy is not implied
  by its discoverability.

Source: `src/config/handle.rs`, `src/config/cli.rs`.

- Verified-by: `test:src/config/tests.rs::reload_applies_live_fields_and_holds_restart_fields`
- Verified-by: `test:src/config/tests.rs::install_validates_keeps_history_and_rejects_unsafe_files`
- Verified-by: `test:src/config/tests.rs::agent_patch_compares_persisted_revision_and_serializes_competing_writers`
- Verified-by: `test:src/config/tests.rs::patch_rechecks_original_authority_after_waiting_for_the_shared_writer`

## Verification

This text changes no behaviour. Before G1 is built it needs a design review with risk
`high`, because it touches account handling and access. Each stage replaces its
`manual:` anchors with tests before its switch is used.

- Verified-by: manual:Before each switch compare the effective configuration, the commands sent to a fake Claude Machine and the way back with the release before.
