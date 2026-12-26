# Inventory: where the code treats one provider or account specially

Belongs to [spec.md](spec.md). Read at commit `d5e96c7e2`, production code without
tests. A row is one place that decides something, not one line of source.

Paths are shortened: `SR` = `components/server-runtime/src/server`, `SA` =
`components/server-accounts/src/server/provider_accounts`, `ST` =
`components/store/src`, `MA` = `components/machine/src`, `WI` =
`components/wire/src`. All other paths start at the root of the repository.

**About**: ACCOUNT = the state of one account. PROVIDER = every account of a provider.
MACHINE = the place and network it runs from. CLI = a feature of the client program.

**Fate**: `table` = the rule stays where it is, and reads from the one table which
accounts it covers. `keep` = stays as it is: an independent lock or a rule of its own.

## A. Rules for an account in use

| ID | Place | What it does | About | Fate |
| --- | --- | --- | --- | --- |
| A1 | `SA/controls/claude.rs:214` `holds`, with its callers there and in `claude_restore.rs:47,66`, `crash_brake.rs:348` | Says which accounts have the rules A2 to A8 | PROVIDER, ACCOUNT | table |
| A2 | `SA/controls/claude.rs:222` `refusal`, asked by `:74`, `:95` | No use before the stored state is loaded, and none while the account is held | ACCOUNT | table |
| A3 | `SA/controls/claude.rs:26,109,240`, `claude_pace.rs:197` | Session starts 15 s apart. One clock when the queue is dispatched, one at the Machine | ACCOUNT | table |
| A4 | `SA/controls/claude.rs:148`, `claude_pace.rs:283` | A run of an automation holds a turn in the same spacing until it is handed over | ACCOUNT | table |
| A5 | `SA/controls/claude.rs:176,189`, `claude_pace.rs:152,159` | Sessions cut off with their Machine come back one after another | ACCOUNT | table |
| A6 | `SA/controls/claude.rs:40,57,253`, `src/remote_runtime/account_gate.rs:184` | A refusal by the provider holds the account and is stored before the event is acknowledged | ACCOUNT | table |
| A7 | `SA/controls/crash_brake.rs:346,359,419`, `src/remote_runtime/account_gate.rs:97` | When the Controller crashes in a loop, only a person starts a worker | ACCOUNT | table |
| A8 | `SA/controls/claude_restore.rs:33,46,54`, `ST/store/account_controls.rs:244,517` | Accounts are held after a restore, where configured, and no usage is read before that is settled | ACCOUNT | table |
| A9 | `SA/controls/side_question.rs:90,287,359`, `src/remote_runtime/btw.rs:222` | Side questions: one at a time, spaced, limited per hour, with a last look of their own | ACCOUNT | table |
| A10 | `src/core/hub_queue/automatic_restart.rs:162,245,281` | After a failure, nobody but a person starts the session a second time | PROVIDER | table |
| A11 | `SR/session_actor/import/build.rs:253` | The same rule for a session that has an actor | PROVIDER | table |
| A12 | `src/core/context_rollover.rs:434` | Whose worker may be put to sleep after a refusal. An allow list with one other provider | PROVIDER | keep |
| A13 | `src/remote_runtime/account_gate.rs:125,137` | Says which commands and accounts the last step looks at | PROVIDER, ACCOUNT | table |
| A14 | `SA/controls.rs:656` `governed`, and `:520,571,1172,1178`, `controls/http.rs:93`, `SA.rs:149` | Says which accounts obey block, clear and limit | PROVIDER, ACCOUNT | table |
| A15 | `src/remote_runtime/native_admission.rs:737` | The last common step of queued commands asks A2, A3 and A7 | ACCOUNT | keep |
| A16 | `src/remote_runtime/config_sync.rs:405` | A prompt that may have left is repeated only to the same live worker; else it is parked | all | keep |
| A17 | `SR/send_delivery.rs:210,346,362,974`, `SR/client_commands.rs:787`, `client_commands/actor.rs:403`, `client_commands/wrap_up.rs:143`, `SR/session_actor/dispatch.rs:206`, `SR/background_jobs/dispatch.rs:137`, `SR/session_maintenance.rs:364,390,461,490,564` | Early answers and waits, from the same rules | ACCOUNT | keep |
| A18 | `ST/account_controls/claude_hold.rs:46,84`, `transition.rs:61,119`, `SA/controls/claude.rs:305` | A weaker reason never replaces a stronger hold; who may end one | ACCOUNT | keep |
| A19 | `SA/controls/dispatch.rs:98`, `ST/account_controls.rs:346-453`, `SA/controls/quota.rs` | A limit is no hold: it ends by itself, after a look at the known usage and the exact revision | ACCOUNT | keep |
| A20 | `SA/controls.rs:506,823` | Admission and model gate of another provider with named accounts only | ACCOUNT | keep |
| A21 | `ST/account_controls.rs:421` `custody_family` | Which provider names share one limit | PROVIDER | keep |
| A22 | `src/scheduler.rs:227`, `src/core/hub_actor_timers.rs:30` | Overdue timers of one account fire 15 s apart, in the Hub and at actors | ACCOUNT | keep |
| A23 | `src/core/hub_queue/settled_pause.rs`, `refused_notices.rs` | Pause of a settled session; longer waits for a refused notice | all | keep |
| A24 | `MA/machine_broker.rs:101` | A refused start is not tried again with an older worker | PROVIDER | keep |
| A25 | `src/provider/mod.rs:1432` and the plugin manifest | No automation profile | PROVIDER | keep |
| A26 | `src/remote_runtime/wrap_up.rs:296-314` | The hint to finish a turn, for one other provider, goes to the Machine directly | PROVIDER | keep |
| A27 | `SR/session_maintenance/actor_queues.rs:172` | Whose queue at an actor asks again more slowly after a refusal | PROVIDER | keep |

## B. Usage reads, resets and other commands to a Machine

They have rules of their own on purpose. This change does not touch them.

| ID | Place | What it does | About | Fate |
| --- | --- | --- | --- | --- |
| B1 | `ST/account_controls.rs:160`, `SA/usage.rs:654,786,1056`, `SA/usage/portable.rs:477` | Usage is not read for an account that has to be verified or is suspended | ACCOUNT | keep |
| B2 | `ST/account_controls.rs:167`, `SA/usage/reset/schedule.rs:254,359`, `SA/usage/reset.rs:322` | A scheduled reset waits for every refusal but a limit | ACCOUNT | keep |
| B3 | `SA/usage/reset.rs:289` | A reset by a person has checks of its own | ACCOUNT | keep |
| B4 | `ST/store/restored_resets.rs:89,114`, `SR/startup_tasks.rs:80` | Schedules of a restored database are withdrawn, and no reset timer runs before that check | ACCOUNT | keep |
| B5 | `src/usage/limiter.rs`, configuration `usage.*` | How often usage is read | PROVIDER | keep |
| B6 | The plugin's usage collector, `src/usage.rs:320,391,1439`, `src/usage/reset.rs:137` | Collects usage, on a Machine or beside the Controller | PROVIDER | keep |
| B7 | `SA/usage/portable/renewal.rs:226,302`, `src/usage/portable.rs:309,402` | Renews sign-ins and translates text for plugins that declare it | PROVIDER | keep |
| B8 | `WI/machine_protocol/account_admission.rs:92-148`, `src/machine_control.rs:573,755` | Says which account a command to a Machine uses | ACCOUNT | keep |
| B9 | `src/remote_runtime.rs:2082`, `SR/background_jobs.rs:162`, `SR/session_provider_updates.rs:303,426`, `MA/machine_broker/provider_roll.rs:77` | Changes of worker and plugin versions | MACHINE | keep |
| B10 | `components/cli/src/cli.rs:549` | A person tries an agent at a terminal | CLI | keep |

## C. Fixed Machine and network

| ID | Place | What it does | About | Fate |
| --- | --- | --- | --- | --- |
| C1 | `src/project_placement.rs:53,80,111,142,164` | The provider may run only on the Machine named at start of the Controller | MACHINE | keep |
| C2 | `src/project_placement/floor.rs:329-416` | The host's own record names vendor, address and network | MACHINE | keep |
| C3 | `src/supervisor/runtime_policy.rs:74,97,223` | Joins C1, C2 and the last network proof into one answer | MACHINE | keep |
| C4 | `src/admission/enforcement/egress_tracker.rs:102,550` | Without a fresh proof of the address, no use | MACHINE | keep |
| C5 | `SR/managed_calls/p10_gate.rs:535` | A call reads C4 again just before it is claimed | MACHINE | keep |
| C6 | `MA/machine_floor.rs:199,253,302,319`, `machine_floor/lease_watchdog.rs:72` | The Machine itself refuses the vendor, and stops its workers without a renewed proof | MACHINE | keep |
| C7 | `MA/machine_browser/manager.rs:1239`, `SA/browser/families.rs:7-53`, `SA/browser/network.rs:114,306` | Browsers reach the vendor only through the permitted network | MACHINE | keep |
| C8 | `SR/agents/catalog.rs:144` | An agent needs exactly one permitted Machine | MACHINE | keep |
| C9 | `ST/store/automations.rs:106` | Without a policy check, automations refuse the vendor | MACHINE | keep |
| C10 | `src/policy_floor/mod.rs`, `src/supply.rs:47,158-191` | Which client, credential and network belong together on a host | MACHINE | keep |

## D. Sign-in and credentials

| ID | Place | What it does | About | Fate |
| --- | --- | --- | --- | --- |
| D1 | `WI/provider_account.rs:400-475` | Lists: native only, named only, fixed to a Machine | PROVIDER | keep |
| D2 | `WI/machine_protocol/account_scope.rs:51`, `MA/machine_plugins/custody.rs`, `native_profile.rs`, `account_stop/` | A sign-in or key stays on its Machine and is never copied | PROVIDER | keep |
| D3 | `ST/provider_service/portable_accounts.rs:13-95`, `ST/store/provider_accounts/logins.rs:432`, `logins/native_admission.rs:187` | The Controller stores no copy of such a sign-in | PROVIDER | keep |
| D4 | `components/provider-sdk/src/backend.rs:171`, `ST/store/p10_management/types.rs:426-503`, `grants.rs:150` | A plugin cannot declare another custody, and nobody can share it | PROVIDER | keep |
| D5 | `src/remote_runtime/native_donor.rs:83,197,282`, `hibernation.rs:111`, `custody.rs:12`, `MA/machine_broker.rs:1780` | Which sign-in a worker starts and wakes with | PROVIDER | keep |
| D6 | `src/provider_catalog.rs:415-439`, `SA/login/options.rs:181`, `SA/metadata.rs:53-80`, `SA/revocation/native.rs:142,213` | Which ways to sign in and out are offered | PROVIDER | keep |

## E. Move to actors, and programs that choose

| ID | Place | What it does | About | Fate |
| --- | --- | --- | --- | --- |
| E1 | `ST/store/transcript_source.rs:17-27` | Sessions of these providers stay in the old store | PROVIDER | keep |
| E2 | `components/server-runtime/src/actor_runtime/session_lane.rs:124` | The lane of the actors refuses the vendor even if E1 were wrong | PROVIDER | keep |
| E3 | `SR/agent_tools.rs:26,30`, `SR/managed_calls/coordinator/readiness.rs:416`, `SR/automations/engine/launch.rs:569` | A call or run uses an account only as its owner allowed | ACCOUNT | keep |
| E4 | `contracts/actor-sdk-v1/session-supervisor-pack/strategy.ts:538,1174,1309`, `top-arbiter.ts:287,553,698` | When the supervisor may advise a change towards the vendor | PROVIDER | table |

E1 and E2 leave in the release that lets those sessions move, as chg-n24pzc says.

## F. Ordinary differences

No protection. They may keep a provider name.

| ID | Place | What it does | About |
| --- | --- | --- | --- |
| F1 | `components/provider-sdk/src/backend.rs:11-16`, `src/admission/shadow/translate.rs:122-179` | Short name to full name | PROVIDER |
| F2 | `SR/session_supervisor/snapshot.rs:288,297`, `SR/automations/engine/quota.rs:52`, `ST/store/provider_accounts/browser_families.rs:15`, `legacy_cards.rs:19` | Which usage card or browser profile belongs to it | PROVIDER |
| F3 | `ST/context_rollover.rs:90,104` | Length of the prompt cache | CLI |
| F4 | `SR/managed_calls.rs:5` | Length and depth of calls | PROVIDER |
| F5 | `SR/managed_calls/selection.rs`, `coordinator/fable_gate.rs`, `coordinator.rs:737` | Which model a call gets | CLI |
| F6 | `SR/agents/migration.rs:209`, `SR/execution/sessions.rs:806`, `SR/session_api/resolve_creation.rs:26`, `SR/folder_defaults.rs:116`, `SR/superagent.rs:195` | Default provider where the owner chose none | PROVIDER |
| F7 | `SR/automations/placement.rs:146,161`, `WI/automations/spec.rs:961,1204`, `WI/managed_calls/`, `ST/managed_calls/cli.rs:72,575`, `SR/session_api/delegation_creation.rs:45` | Provider names that a program or call may contain | PROVIDER |
| F8 | `SR/capability_exposure.rs:64`, `SR/session_context/fork.rs:21`, `src/remote_runtime/btw.rs:277` | Swarm, fork, side questions | CLI |
| F9 | `src/remote_runtime/highwaters.rs:356`, `src/worker/request_observation*`, `src/logs/*`, `src/metrics_egress.rs` | Measures the prompt cache and requests | CLI |
| F10 | `src/provider/mod.rs:587`, `src/acp*.rs`, `MA/execution_host/user_mcp.rs`, `MA/memory_relay.rs:705` | Directory, environment and messages of the client | CLI |
| F11 | `ST/store/` (preferences, evals, prices, experiments), `web/src` | Skills, evaluation, names and icons | CLI |

## Lists that say the same thing twice

| Question | Places that answer it with a list of their own |
| --- | --- |
| Which accounts have account rules? | A1, A8, A9, A10, A11, A13, A14: seven, joined in the table |
| Which names belong to the vendor? | C1, C2, C4, C6, C7, C8, C9, C10, D3, D4, E1, A21, F2: thirteen, not joined |

The lists of the second kind answer different questions: whose account, whose program,
which network. Several run in another process. They stay apart, and one test compares all
of them with the table and names each difference with its reason.

## The present boundary check

`tools/check-claude-boundary.ts` compares eight groups of source with a recorded
baseline. It answers "did code that can reach the account change?". It stays and gets the
table as a ninth group.
