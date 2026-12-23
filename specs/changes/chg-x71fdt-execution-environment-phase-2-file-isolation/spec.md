# Project execution environments: file isolation

## Goal

An agent in one project should not be able to damage, or casually read, what
belongs to the host, to another session or to another project. It should notice
nothing in ordinary work: same paths, same tools, same speed.

**Protecting the Claude accounts outranks every feature in this change.** When
the two conflict, drop the feature.

This is phase 2 of four. Phase 1 is
[closed](../../domains/execution/execution-environment.md). Phase 3 covers
network and secret mediation.

## Context

Every agent command runs as the owner's own user. It can overwrite a stable
checkout, delete another session's worktree, read every credential in the home
directory, start work outside its limits through the user's systemd, and become
root with `sudo`. Only prose rules prevent this today.

What 984 recorded sessions with 91,000 commands on both targets needed:

| Need | Sessions |
| --- | --- |
| `nix` | 67 % |
| `/tmp` | 60 % |
| `git push` | 14 % |
| `ssh` to another machine | 8 % |
| `sudo` | 6 %: 33 in `columbus`, 16 in `matrix`, 7 elsewhere |
| Cloudflare credentials | 5 %: mostly `columbus`, `cardea`, `carrack` |
| Apple release credentials | 2 %: mostly `cardea` |
| Changing a user service | 2 % |
| Docker | 0.3 % |

89 % needed none of `sudo`, special credentials, user services or Docker.

A probe on Workshop (2026-12-17) ran the proposed sandbox as the plain user.
`nix develop`, `cargo`, `bun test`, Git commits, `ssh` to GitHub and Attic,
`workshop route`, the system journal and a nested sandbox all worked. Entering it
took 9 ms. The probe found two traps:

- Root-owned files appear to belong to `nobody`, so `ssh` refuses the host's
  client configuration. An equivalent copy owned by the user fixes that.
- `~/.cache/nix` and other caches are links into project storage. The real
  directories must be writable, or Nix silently refetches and takes a minute.

## Options & Trade-offs

| Option | Verdict |
| --- | --- |
| **Mount, process and IPC namespaces around the executor, as the plain user** | Chosen. No privileged helper, one place to apply it, and file tools and commands share one view. `sudo` cannot work inside. |
| Landlock | Cannot hide a path below a readable parent and, on the running kernels, does not stop a connection to a Unix socket such as the user's systemd. May be added later as a second layer. |
| A Unix user for each session | Needs root for every session and breaks ownership of shared caches and Git stores. |
| Containers or microVMs | Strong, but tools, caches and Nix store would differ from the host. Reserved for phase 4. |
| Wrap each command instead of the executor | File tools would see another `/tmp` than commands, and a background server would not survive between commands. |

## Decision & Invariants

1. **The keeper starts the native executor inside the sandbox.** Everything the
   executor does, file tools and commands alike, inherits one view. The keeper
   stays outside and runs no project code there: evaluating the development
   shell and its `shellHook` happens inside too. Providers do not change.
2. **Three kinds of path.** Everything is read-only unless listed as writable.
   Credentials not granted to the project are unreadable. The Machine's own
   configuration owns both lists, so a project cannot widen them by itself.
3. **Two access levels, one field.** `standard` and `heavy-build` are isolated.
   A new profile `host-admin` keeps today's access, with the limits of
   `heavy-build`. Extras are named grants in the project's document:

   ```json
   {
     "fields": {
       "project": "cardea",
       "access": ["cloudflare", "apple-release"],
       "write": ["<storage-root>/cardea"]
     }
   }
   ```

   The owner approves each with a passkey, as for any other raised limit.
4. **A refusal is an ordinary error that says what to do.** A hidden credential
   gives "permission denied", never "not found", so an agent does not conclude
   that it is missing.
5. **Columbus and Matrix start as `host-admin`.** They deploy with `sudo` and
   hold 71 % of sessions, so isolating them now would stop unattended work. The
   first rollout therefore protects the host *from* every other project, and
   not from these two. A later change can replace `sudo` with a deployment
   action and then isolate them.

### What this does not protect

This stops accidents and simple prompt injection. It is not a boundary against
a deliberate attacker, and the Card says so. Until phase 3:

- SSH keys stay readable because `git push` needs them, so a command can still
  open a shell on this host or another machine.
- The network is open, including services on the loopback address.
- Shared caches are writable. So are the Git store and the task worktrees of
  the session's own project, which its other sessions share.

## Non-goals

Network policy, secret injection, changes to `sudo` rules, colocated sessions,
containers and VMs.

## Migration / Compatibility

1. Release a reader for `access`, `write` and `host-admin` with isolation off.
   Reading the fields and enforcing isolation are two separate Machine
   capabilities.
   As in phase 1, the Controller refuses to write them until the recorded
   rollback release can read them.
2. The owner approves `host-admin` for `columbus` and `matrix`, and the grants
   for `cardea` and `carrack`.
3. Switch on one project (`vela`), then the rest of Workshop, then Attic. Between
   steps, run the Claude comparison of req-ev1a05 and look for new permission
   errors in three days of sessions.

A Machine setting turns isolation off for new sessions only. An existing
session keeps its access, also when recovery replaces its keeper.

## Delta

### ADDED req-ev2a01: Run an isolated session's executor in its own file view

When the environment is isolated, the keeper starts the native executor in its
own mount, process and IPC namespaces, without privileged help and with no way
to gain privileges. File tools, commands and background processes of a session
share that view, and it lasts as long as the keeper.

- Every host path keeps its real name. Tools, Nix store and system services
  look the same as outside.
- A start reports the same exit status, signals and output as without
  isolation, and stopping it still ends its whole process tree.
- The view hides processes of other sessions and of the host.
- The keeper places each start in its process tree before the command runs,
  because the view has no writable cgroup. If it cannot, the start fails. This
  includes starts that phase 1 left outside, such as one that sets `LD_*`.
- Builds run directly under the session's own limit. They no longer go to the
  shared build slice, which needs the user's service manager. The Card says so.
- Project evaluation and `shellHook` run inside the view at the times that
  req-ev1a02 sets.
- A read-only managed call gets the same hidden paths through its own
  admission, keeps its stricter rules, and still gets no project environment.
- The session's connection to Matrix, including managed calls, works inside and
  survives a Machine restart without exposing another session's connection.

Require isolation only from a Machine that reports it can enforce it, and check
the mode that the keeper reports before the first start. If either is missing,
or the view cannot be created, refuse the session and name the failed step.
Never start it without isolation instead.

Store the admitted access with the session. A keeper that recovery creates uses
the stored access, whatever the Machine setting is by then.

- Verified-by: check:check-compact

### ADDED req-ev2a02: Writable, read-only and hidden paths

Writable: the session's own worktree, its project's task-worktree directory and
Git store, build and package caches, and what the project document lists under
`write`. Resolve links first, so that the real location is writable and not
only its name.

`/tmp`, `/var/tmp` and the effective `TMPDIR` are private to the session, keep
their storage routing, survive between commands and keeper reconnects, and are
removed with the session. Create the private directories that the executor and
user MCP servers need there before the first start.

Everything else is read-only: stable checkouts, the directory that holds all
session worktrees, other sessions created later, and the Git stores of other
projects. Git hooks are read-only in the project's store as well.

Hidden: credential files and directories that the Machine configuration names,
and the sockets of the user's service manager, container engine, desktop and
Matrix Machine. Keep the sockets that ordinary work uses: the Nix daemon, the
system bus and the build-slot directory. A hidden path exists but cannot be
opened.

The workload cannot write its own cgroup limits.

A `write` entry must be an absolute path without links, inside a storage root
that the Machine configuration allows. Refuse one that holds credentials,
system state or another project's checkout. Accept at most 16.

- Verified-by: check:check-compact

### ADDED req-ev2a03: Access is granted by name and by the owner

`access` accepts only names that the Machine configuration defines, at first
`cloudflare`, `apple-release` and `containers`. Each name makes a fixed set of
paths or sockets usable. Git hosting and SSH work without a grant until phase 3.

`host-admin` turns isolation off. Adding a name, a `write` path or `host-admin`
needs the owner's step-up. Removing one is also the owner's decision, because
it changes later sessions in more than a limit. A session keeps the access it
started with.

A Machine that does not know a requested name refuses the session and names it.

- Verified-by: check:check-compact

### ADDED req-ev2a04: Tell the agent what is closed and how to ask

The `environment` facet reports `isolated`, the granted names, the project's
`write` entries, the number of writable roots from the Machine, and whether a
real security boundary exists, which in this phase is always `false`. Keep it
within the existing facet limit: when entries do not fit, shorten the list and
report the total. Add no MCP tool and no prompt text.

In an isolated session `sudo` fails at once with one line that names
`host-admin` and the owner's approval. When a failed command's output shows a
read-only or hidden path, the Claude tool layer adds the same
`{code, what, why, fix, needs_approval}` object as for memory. It decides from
the path list, asks the target, and never changes the command's own output.

- Verified-by: check:check-compact

### ADDED req-ev2a05: Isolation does not change what Claude sees at startup

Everything in req-ev1a05 holds for isolated sessions. The startup survey must
return byte-identical results with and without isolation for the same worktree,
and the first message must be identical. Isolation applies only to the
execution target, never to the Claude process, its host or its egress.

Any difference blocks rollout for that project, whatever the Provider. Never
start only the Claude sessions of an isolated project without isolation.

- Verified-by: check:check-compact

## Verification

Automated tests cover each rule above with a real sandbox, including:

- a write to a stable checkout, to another project's Git store, and a rename or
  removal of another session's worktree, also one created after the start;
- a read of a hidden file by a command, a file tool, a managed call and through
  `/proc`;
- a `shellHook` that writes outside, a start through the user's service manager
  and a change of the workload's own limit;
- a nested sandbox, a user MCP server, and a stop that ends detached children;
- two sessions with the same `TMPDIR` route;
- a managed call before and after a Machine restart;
- recovery after isolation was turned off, and a Machine that can read but not
  enforce.

- Verified-by: check:check-compact
- Verified-by: manual:In vela, cardea and carrack run each project's own check and one push from an isolated session
- Verified-by: manual:Compare command latency with and without isolation and keep the median difference under 20 ms
- Verified-by: manual:Compare the Claude startup survey and Studio launch before and after each rollout step
