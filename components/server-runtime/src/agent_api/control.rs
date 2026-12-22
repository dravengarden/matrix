//! On-demand product capability catalog. Four MCP tools remain the whole
//! resident surface; adding an operation never adds a model-visible tool.
use serde_json::{Value, json};

pub struct Operation {
    pub name: &'static str,
    pub write: bool,
    pub input: &'static str,
}

macro_rules! operations {
    ($($name:literal, $write:literal, $input:literal;)+) => {
        pub const OPERATIONS: &[Operation] = &[$(Operation {name:$name,write:$write,input:$input},)+];
    }
}

operations! {
    "agents.list", false, "{}; owner Agents, revision and availability";
    "agents.get", false, "{id:string}; inspect an owned Agent";
    "sessions.review_open", true, "{session_id:string,path:string,line?:integer}; select a worktree-relative file in this session's Matrix Zed Review using the existing synchronized tabs. Markdown opens as rendered preview; other files use their normal viewer. line (1-based) moves Desktop Review's cursor to that line. Does not switch the user's active session, grant filesystem access, or start an agent. accepted means navigation state saved, NOT proof a browser displayed it; inspect sync.read mobile-review:<session>. Offline clients adopt it when they next open this session. Use native Git to identify changed paths and sync.read for Review's comparison";
    "operations.receipt", false, "{operation:string}; full durable result for this parent; select/paginate large results";
    "configuration.service", false, "{}; persisted Service file revision/values; configuration.read('service') gives effective values";
    "configuration.service_set", true, "{expected_revision:string,changes:Record<string,unknown|null>}; owner role; account admission, native Claude switches and browser gates require a person (owner_only_preference); dotted keys from configuration.schema('service'); null restores default; live fields apply, restart fields await restart; capability selectors and legacy delegation.* are operator-owned (use tools.capabilities_set to narrow a session)";
    "plugins.catalog", false, "{}";
    "plugins.call", true, "{plugin:string,query?:{version:string,digest:string},body:unknown}; exact signed Plugin command contract from catalog; no generic shell";
    "plugins.install", true, "{machine:string,plugin:string,version:string,digest:string}; exact ready signed release; managed membership requires host CLI; inspect plugins.install_operations after uncertainty";
    "plugins.uninstall_plan", true, "{machine:string,plugin:string}; prepares an expiring owner-bound plan; no removal";
    "plugins.uninstall", true, "{machine:string,plugin:string,body:{plan_id:string,confirm_active_sessions?:boolean}}; read uninstall_plan first; explicitly confirm any affected sessions";
    "plugins.installations", false, "{machine:string}";
    "plugins.operations", false, "{machine:string,plugin:string}";
    "plugins.install_operations", false, "{machine:string,plugin:string}";
    "plugins.history", false, "{machine:string,plugin:string}; bounded lifecycle history";
    "plugins.machine_receipt", false, "{machine:string,plugin:string,operation:string}; observe the existing Machine operation; never repeats it";
    "plugins.recovery_assessment", false, "{machine:string,plugin:string,operation:string}; read-only recovery evidence";
    "machines.health", false, "{machine:string}";
    "machines.refresh", true, "{machine:string}; requests current read-only inventory; does not install or restart components";
    "machines.durable_state", false, "{machine:string}";
    "machines.maintenance", false, "{}";
    "machines.maintenance_set", true, "{machine:string,body:{memory_reclaim?:boolean|null,reclaim_on_capacity?:boolean|null,auto_update_idle_sessions?:boolean|null}}; null inherits Service config";
    "projects.list", false, "{machine:string}";
    "projects.workspaces", false, "{}; registered New Session choices";
    "projects.policies", false, "{}";
    "projects.placements", false, "{machine:string}";
    "projects.request", true, "{machine:string,body:{action:'list'}|{action:'discover',root:string}|{action:'adopt',expected_revision:string}|{action:'upsert',expected_revision:string,project:MachineWorkspace}|{action:'remove',expected_revision:string,id:string}}; removal only unregisters; list supplies revision/project shape";
    "projects.policy_set", true, "{machine:string,body:{expected_revision:string,policy:{agent_mode:'disabled'|'local'|'remote'|'either',hosts_projects:boolean,remote_targets:string[]|null},preferred:boolean}}; read projects.policies first";
    "folders.list", false, "{}";
    "folders.defaults", false, "{folder:string}";
    "folders.create", true, "{body:{name:string,parent?:string|null,defaults?:Record<string,string|null>}}; defaults keys: project,machine,runtime_machine,provider,preset,review_directory,language_servers (on|off),mcp_bindings (JSON list of {name,plugin_id,tools,sources})";
    "folders.defaults_set", true, "{folder:string,body:{values:Record<string,string|null>,inherit?:string[]}}; keys: project,machine,runtime_machine,provider,preset,review_directory,language_servers (on|off),mcp_bindings (JSON list of {name,plugin_id,tools,sources}); null blocks inheritance; inherit removes override";
    "tools.resources", false, "{}; owner-scoped Skill, MCP Server and Policy Profile heads and immutable Agent bindings";
    "tools.resource_revision", true, "{body:{definition:{skill:{catalog_id,summary,triggers,runtimes,agents,requires}}|{mcp:{name,transport,placement,tools,sources}},expected?:{id,revision},archive?:boolean}}; owner only, creates metadata without adoption or launch";
    "tools.defaults", false, "{}; agents[].profiles lists pinned restrictions, latest head and affected Agents";
    "tools.profile_narrow", true, "{profile:string,body:{expected_revision:number,concurrency:number,private_agent?:{id:string,revision:number}}}; owner only, lower a positive concurrency limit, private_agent applies a private edit atomically, shared revisions require per-Agent adoption";
    "tools.profile_adopt", true, "{agent:string,body:{expected_revision:number,profile:{id:string,revision:number}}}; owner only, adopt a newer revision of the same profile for one Agent";
    "tools.session", false, "{session_id:string}";
    "tools.defaults_set", true, "{provider:string,body:{settings:AgentTools|null}}; owner role; tools.defaults supplies shape and choices";
    "tools.session_set", true, "{session_id:string,body:SessionTools}; tools.session supplies override/effective/catalog; existing Tools policy validation applies; cannot widen calls or memory for the caller or its lineage (tools_widening_denied)";
    "tools.capabilities", false, "{session_id:string}; run mode, Service defaults, override, effective policy and revision";
    "tools.capabilities_set", true, "{session_id:string,body:{revision:number,values:{commands?:boolean|null,subagents?:boolean|null,swarm?:boolean|null,workflows?:boolean|null,code_reads?:boolean|null,code_extras?:boolean|null,post_edit?:'off'|'shadow'|'inject'|null}}}; commands can be enabled only for antigravity:remote; null restores the Service default; read tools.capabilities for revision; cannot widen the target's effective policy (tools_widening_denied)";
    "sessions.delegate", true, "{agent?:string,overrides?:{effort?:string},preset?:string,risk?:\"routine\"|\"elevated\"|\"critical\"|\"high\",reason?:string,role?:string,category?:string,paths?:string[],traits?:string[],escalated_from?:string,escalation_trigger?:string,cwd?:string,machine_id?:string,runtime_machine_id?:string,title:string,task_id:string,owns?:string[],base?:{commit:string}|{branch:string},brief:string,wait_ms_before_async?:integer,goal_mode?:boolean,goal_token_budget?:integer,memory_recall?:boolean,web_search?:\"disabled\"|\"cached\"|\"live\",owner_requested?:boolean}; creates an owned executor on a managed worktree with the v3 executor contract and a per-prompt completion watch. preset must be provider/preset when supplied; otherwise the first runnable standard Skill Config executor is used. critical requires category and non-empty reason. cwd and machine_id default to your execution workspace and Machine. runtime_machine_id optionally constrains the Provider runtime Machine to an already-allowed runtime (failing closed if disallowed or unavailable). For codex presets, goal_mode defaults to true (pass false to opt out) and attaches a bounded native Codex goal (optional goal_token_budget) so completion watches wait for active goal continuations and clear on terminal STATUS or shutdown; goal_mode:true, goal_token_budget, memory_recall or web_search on non-codex presets is rejected. Codex and Antigravity delegates use the signed executor_v1 profile when declared by the pinned Provider package and supported by the runtime Machine (runtime protocol 12+); older Machines or packages keep ordinary launches. Antigravity supports the profile in both colocated and split execution. Codex delegates inherit the owner's delegation defaults; memory_recall (off by default) and web_search can override them on signed executor_v1 launches. goal_token_budget may lower, but not exceed, an owner-configured ceiling. Only the owner config selects fast_mode and service_tier. owner_requested is a retired compatibility field and is ignored. Only surviving legacy Sol contexts retain their old Codex quota/pause/slot gate until Clear or rollover. The receipt includes task_id";
    "sessions.create", true, "{body:{agent?:string,overrides?:{effort?:string},provider?:string,provider_account_id?:string,machine_id:string,cwd?:string,runtime_machine_id?:string,folder_id?:string,preset?:string,title?:string,initial_prompt?:string,context_sources?:string[]},notify?:boolean,wait_ms_before_async?:integer}; creates an owned ordinary session on a managed worktree; optional same-owner context links, never copied credentials or native history. Without folder_id the session is filed beside you in the Sessions list: your folder (or the top level), right after you and your earlier spawns, in creation order; an explicit folder_id (\"\" is the top level) wins and applies that folder's defaults to omitted cwd/preset/runtime, while the implicit placement only moves the row and never changes the resolved project, Machine, runtime or account. A creator in Trash or already deleted leaves the session where it is created. title (text, trimmed, not empty, as sessions.rename) replaces the title otherwise derived from initial_prompt. notify:true (requires initial_prompt) queues one [Matrix] notice into this session when that first prompt's turn ends, plus a no-activity reminder after 30 min; approval, question and Machine offline alerts go to the owner: end your turn instead of polling; the receipt names target and prompt for `matrix session wait` (legacy `cowboy session wait`). wait_ms_before_async requires notify:true; eligible callers can receive the result inline before the watch falls back to its notice";
    "sessions.context", false, "{session_id:string}; context links, revision, pending fresh-agent selection and last send receipt; no worker starts";
    "sessions.lineage", false, "{session_id:string}; ordered ancestor lineage hops (including archived/purged parents), display_detached flag, and sibling/child branches authorized through this session";
    "sessions.lineage_history", false, "{session_id:string,hop_id:string,query?:{before_seq?:number,edge_version?:number}}; child-scoped immutable ancestor history page strictly clamped to the lineage cutoff, working after parent Clear or Purge";
    "sessions.lineage_question_pages", false, "{session_id:string,hop_id:string,query?:{before?:number,limit?:number}}; child-scoped ancestor Explore question index strictly clamped to the lineage cutoff";
    "sessions.lineage_question_page", false, "{session_id:string,hop_id:string,page_id:string}; child-scoped ancestor Explore question page detail strictly below the lineage cutoff (decimal string)";
    "sessions.config_revert", false, "{session_id:string}; values the latest in-place changes (model, reasoning and other sessions.configure options) replaced since the last sent message; empty once a message is sent";
    "sessions.config_revert_restore", true, "{session_id:string}; Back: re-applies those values through the sessions.configure path and clears the record; refused once a message was sent";
    "sessions.context_set", true, "{session_id:string,body:{revision:number,sources:string[],next_agent?:{provider:string,provider_account_id:string,machine_id:string,cwd:string,runtime_machine_id?:string,preset?:string,inherit_settings?:boolean}|null,resolve_operation?:string}}; CAS staging only. Up to 32 same-owner sources, including none. Fresh agent defaults to current session as source, stays beside it in the same folder, and inherits compatible settings at send (inherit_settings defaults true); explicit preset overrides model/reasoning without widening permissions. Editable until send; reasoning/permissions use sessions.configure. No native history, credentials or file transfer. Only after inspecting an unresolved send, resolve_operation acknowledges that exact receipt with empty sources and no next_agent; preserves its destination, never resends";
    "sessions.context_send", true, "{session_id:string,body:{revision:number,operation:string,text:string,content?:unknown[],consume_queued_id?:string}}; first explicit send consumes staged context, creates a fresh isolated session only if next_agent was selected. Stable operation id is required. For next_agent Replace, source must not be busy/starting/in-flight; non-reserved drafts (including schedules/attachments) and remaining user queued prompts transfer atomically to the destination (held queue rows from a paused source become destination drafts; runtime ledger completion notices stay on source), and optional consume_queued_id consumes that exact queued row as the bootstrap prompt without duplication. For links-only sends on the same session, the source queue must be empty. Returns destination and receipt; preparing/unknown means observe, never replay using a new id. All later messages use normal queue.submit";
    "sessions.review_fetch", true, "{session_id:string,body:{comparison:string}}; updates one remote branch from Review's comparisons (refs/remotes/..., optionally committed:) into Review's own refs so the comparison is current; never moves remote-tracking refs; refused on a Machine without it. Repeating is harmless";
    "sessions.duplicate", true, "{session_id:string,body:{operation:string,provider:string,provider_account_id:string,preset?:string|null,inherit_settings?:boolean,config?:object,before_seq?:number,copy_workspace?:boolean,include_uncommitted?:boolean}}; create a linked copy on another Provider/subscription or historical cutoff (before_seq); include_uncommitted:false requires Machine capability fork_workspace_mode (v54); inspect destination before retrying";
    "sessions.fork", true, "{session_id:string,body:{operation:string,message_id?:string,latest_completed?:boolean,reuse?:string,config?:object}}; creates a new session beside the source on the same Provider, subscription, Machines and project whose agent natively copies the conversation (Claude Code, Codex); message_id (an agent_message_chunk messageId ending a completed turn) forks through that answer. latest_completed forks from the newest finished turn without waiting for a running one; reuse names an earlier fork to return while it starts from that same answer. Whole forks need an idle source. The worktree starts from the source's HEAD plus uncommitted and untracked non-ignored files. Stable operation id; a retry returns the same destination. config sets live options (model, reasoning) on the copy before its first launch. For another agent or subscription use sessions.duplicate (a copy) or sessions.context_set (continue)";
    "sessions.placements", false, "{query?:{runtime_machine_id?:string,machine_id?:string}}; discovers compatible remote execution placements and Providers";
    "sessions.wake", true, "{session_id:string}; restores the worker without submitting a model turn";
    "sessions.reload_plan", false, "{session_id:string}";
    "sessions.reload", true, "{session_id:string,query?:{upgrade_provider:boolean}}; read reload_plan before applying";
    "sessions.update_policy", true, "{session_id:string,body:{enabled?:boolean,when_idle?:boolean}}";
    "sessions.hibernate", true, "{session_id:string}";
    "sessions.cache_protection", false, "{session_id:string}";
    "sessions.cache_metrics", false, "{session_id:string,query?:{limit?:integer}}; indexed turn-level prompt cache efficiency, recent turns, coverage and effective vs inherited cache strategy";
    "accounts.cache_metrics", false, "{account:string,query?:{window?:'24h'|'7d'|'30d',from_ms?:integer,to_ms?:integer}}; indexed turn-level prompt cache efficiency, per-model breakdown, coverage and runtime capabilities for one owned registered account";
    "cache.heartbeat_report", false, "{query?:{days?:integer}}; owner-scoped shadow planner wake and retention evidence, default 7 days, maximum 30";
    "sessions.context_rollover", false, "{session_id:string}; effective context renewal policy, idle time and whether the next message renews";
    "sessions.context_rollover_set", true, "{session_id:string,body:{enabled:boolean|null}}; renew this session's agent context when a message arrives after the Provider cache expired; null inherits preferences.context_rollover";
    "sessions.sol_delegation", false, "{session_id:string}; retired read-only compatibility view of the calling session; no new Sol preference or prompt guidance";
    "sessions.sol_delegation_set", true, "{session_id:string,body:{revision:number,enabled:boolean}}; retired; replays a matching committed operation receipt, rejects new IDs (operation_retired)";
    "sessions.questions", false, "{session_id:string,query?:{before:number,limit:number}}";
    "sessions.question", false, "{session_id:string,page:string}; exact question-page sequence as a decimal string";
    "sessions.calls", false, "{session_id:string}";
    "sessions.call", false, "{session_id:string,call:string}";
    "sessions.call_cancel", true, "{session_id:string,call:string}; request cancellation of this exact managed call; observe terminal state";
    "sessions.calls_dismiss", true, "{session_id:string,body:{call_ids:string[],dismissed:boolean}}; hide at most 100 ended calls; false restores them; keeps results and admission receipts";
    "sessions.rename", true, "{session_id:string,title:string}";
    "sessions.pause", true, "{session_id:string,paused:boolean}";
    "queue.options", false, "{session_id:string}; delivery target, queue pause and versioned policy; does not wake a worker";
    "queue.policy_set", true, "{session_id:string,mode:'steer'|'tool_boundary'|'next_turn',revision:number}; CAS session preference, including empty or dormant sessions; affects future choices only";
    "queue.release_hold", true, "{session_id:string,operation:string}; explicitly release the matching interrupt hold only on an idle worker after inspecting transcript/receipt; never resends the replacement; preserves Pause";
    "sessions.configure", true, "{session_id:string,config_id:string,value:string|boolean}; configuration.read('session') discovers Provider choices";
    "sessions.cancel", true, "{session_id:string}; accepted means cancellation requested, not confirmed stopped";
    "sessions.cancel_subagent", true, "{session_id:string,subagent_session_id:string}; stop one ACP subagent (the sessionId of its cowboy_subagent row) while the turn continues; only while that row is cancellable; observe the row's state";
    "sessions.retry", true, "{session_id:string}; explicitly repeats the last failed prompt";
    "sessions.reset", true, "{session_id:string}; destructive: clears conversation context";
    "sessions.delete", true, "{session_id:string}; PERMANENT, skips Trash; a trashed root also deletes its remaining Trash batch. Accepted means close/delete requested; observe session absence before assuming deletion. Prefer sessions.trash";
    "sessions.trash", true, "{session_ids?:string[],folder_ids?:string[]}; move to Trash (recoverable until the owner's preferences.trash retention_days). A session takes its ordinary sidebar descendants; a folder takes every session filed in it. All-or-nothing: a working session refuses the request. Observe trashed_at_ms on the sessions";
    "sessions.restore", true, "{session_ids?:string[],folder_ids?:string[]}; restore from Trash to the original folder, or its nearest live ancestor. A session restores its original Trash batch; a folder restores everything below it. Restored sessions stay asleep until opened or sent work";
    "sessions.purge", true, "{session_ids?:string[],folder_ids?:string[]}; PERMANENT deletion of items already in Trash; a session takes its remaining Trash batch and a folder takes its trashed contents";
    "queue.submit", true, "{session_id:string,text:string,content?:unknown[],delivery?:'next_turn'|'current_turn'|'next_checkpoint'|'interrupt'|'session_default',target?:{worker_epoch:string,turn_id:string},front?:boolean,force?:boolean,notify?:boolean,wait_ms_before_async?:integer}; omitted delivery is next_turn. notify:true (next_turn, another session) queues one [Matrix] notice into this session when that prompt's turn ends (and a no-activity reminder; approval, question and Machine offline alerts go to the owner): end your turn instead of polling; the receipt's prompt id works with `matrix session wait` (legacy `cowboy session wait`), and its next says what to do. wait_ms_before_async requires notify:true; eligible callers can receive the result inline before the watch falls back to its notice. Read queue.options for exact target and native controls. next_checkpoint consumes after foreground tools or at turn end. interrupt requires target, cancels that turn and sends once while preserving Pause/other rows. session_default resolves before self-steer checks. Observe pending/unknown receipts; never retry with a new operation. To correct a running target use the delivery queue.options recommends (Claude next_checkpoint, Codex current_turn); a not_delivered receipt means its turn already ended, so resubmit as next_turn with notify:true";
    "queue.edit", true, "{session_id:string,id:string,text:string,content:unknown[]}; explicit complete replacement; preserve existing attachment blocks";
    "queue.delivery_receipt", false, "{session_id:string,operation:string}; observe an HTTP/CLI current-turn delivery without resending; MCP control.apply uses its existing control receipt";
    "queue.remove", true, "{session_id:string,id:string}";
    "queue.clear", true, "{session_id:string}";
    "queue.send", true, "{session_id:string,id:string}";
    "queue.force_send", true, "{session_id:string,id:string}; interrupts current work";
    "queue.to_draft", true, "{session_id:string,id:string}";
    "queue.reorder", true, "{session_id:string,order:string[]}";
    "drafts.add", true, "{session_id:string,text:string,content?:unknown[]}";
    "drafts.edit", true, "{session_id:string,id:string,text:string,content:unknown[]}; explicit complete replacement";
    "drafts.remove", true, "{session_id:string,id:string}";
    "drafts.move", true, "{session_id:string,id:string,to_session:string}; both sessions must be owned";
    "drafts.clear", true, "{session_id:string}";
    "drafts.activate", true, "{session_id:string,id:string}";
    "drafts.activate_all", true, "{session_id:string}";
    "drafts.reorder", true, "{session_id:string,order:string[]}";
    "drafts.schedule", true, "{session_id:string,id?:string,text?:string,content?:unknown[],fire_at_ms:number,delivery?:'back'|'front'}";
    "drafts.unschedule", true, "{session_id:string,id:string}";
    "accounts.browser_open", true, "{account:string,body:{width:number,height:number,scale:1|2,machine_id?:string,expected_browser?:string}}; open the account's Machine browser as a tab on its Machine; expected_browser (accounts.browser().browser_identity) refuses with browser_identity_changed if the card moved to another browser; machine_id opens only there (browser_not_placed unless the account has a placement or credentials there, or has neither anywhere yet; browser_machine_unavailable when it is not connected or cannot run browsers); the owner streams the display from the Matrix UI";
    "accounts.browser_navigate", true, "{account:string,body:{machine_id:string,instance:{account_id:string,instance_id:string,incarnation:number},url:string,attachment_id?:string,expected_browser?:string}}; https only; tab browsers only; machine_id and instance as read from accounts.browser; attachment_id binds to that current viewer; expected_browser (accounts.browser().browser_identity) refuses with browser_identity_changed under the share fence if the card's browser or share membership changed; browser_instance_changed when that Machine no longer runs exactly that instance";
    "accounts.browser_snapshot", true, "{account:string,body:{machine_id:string,instance:{account_id:string,instance_id:string,incarnation:number}}}; frozen profile snapshot while running; machine_id and instance as read from accounts.browser";
    "accounts.browser_hibernate", true, "{account:string,body:{machine_id:string,instance:{account_id:string,instance_id:string,incarnation:number}}}; graceful stop with a snapshot; machine_id and instance as read from accounts.browser";
    "accounts.browser_reset", true, "Person only. Agent requests return owner_only_preference.";
    "accounts.control", true, "{account:string,body:{action:'unadmit'|'block'|'stop_units',expected_revision?:number,confirm?:boolean}}; block with confirm:true durably blocks before stopping units. stop_units retries existing stop fences only. unadmit requires the Service owner role. admit, clear, unblock and logout require a person.";
    "sessions.acknowledge_uncertain_effect", true, "{session_id:string,body:{sequence:number}}; deprecated compatibility no-op: uncertain target effects no longer park session queues and accounts.list().account_controls.accounts[].uncertain_effects is always empty; preserves the existing request/response shape without mutating durable state or dispatching queued prompts";
    "usage.refresh", true, "{account?:string}; shared per-account cooldown and in-flight deduplication; Service collectors return immediately; named account IDs await their bounded native query; no account also refreshes your named accounts once, serially";
    "usage.reset", true, "{account:string,body:{confirm:'confirm',expected_credit_id:string}}; consumes a reset credit; explicit user intent required";
    "usage.reset_schedule", true, "{account:string,body:{fire_at_ms:number,confirm:'confirm'}}; schedules credit consumption";
    "usage.reset_cancel", true, "{account:string}; cancels only a scheduled reset";
    "usage.account_reset", true, "{account:string,body:{confirm:'confirm',expected_credit_id:string}}; named Claude or Codex account (accounts.list id) whose accounts.usage(id).resets_supported is true, immediate: spends the confirmed banked reset (accounts.usage(id).usage.rate_limits.rateLimitResetCredits: nearestCreditId when present, else the earliest available credits[].id) through the Machine holding its native login (Claude) or its usage Machine (Codex 3.6.22, protocol 51, verified subscription identity); Grok and DeepSeek have none; explicit current owner intent required. 409 reset_failed sent nothing; reset_outcome_unknown may have spent it: read usage, never retry blindly";
    "usage.account_reset_schedule", true, "{account:string,body:{fire_at_ms:number,confirm:'confirm'}}; the same named account, only while accounts.usage(id).resets_supported is true: spends its nearest banked reset once at fire_at_ms (1 minute to 1 year ahead; replaces its schedule; accounts.usage(id).reset_schedule). Withdrawn unspent if the account signs in again, is disabled or revoked, or the fire is over an hour late; never retried after it was sent (usage.logs lane account-<id>). Explicit current owner intent required";
    "usage.account_reset_cancel", true, "{account:string}; cancels the named account's scheduled reset, never one already started";
    "usage.executor_set", true, "{account:string,body:{machine_id:string|null}}";
    "usage.activity", false, "{account:string,query?:{window?:string,model?:string,agent?:string,from_ms?:number,to_ms?:number}}; cached activity; model/agent are comma-separated filters";
    "usage.logs", false, "{}; select the required collector log";
    "diagnostics.logs", false, "{query?:{kind?:string,severity?:string,state?:string,agent?:string,window?:string,from_ms?:number,to_ms?:number,session?:string,cursor?:string,limit?:number}}; pass next_cursor to continue";
    "diagnostics.metrics", false, "{query?:{memory_schema?:1|2}}; use selection for compact operational metrics; memory_schema=2 reports optional evidence availability";
    "diagnostics.perf", false, "{query:{kind:'catalog'|'find'|'trace'|'series'|'top'|'compare'|'around',population?:'operational'|'frontend_latency'|'sqlite'|'client_resource'|'server_resource',window?:string,from_ms?:integer,to_ms?:integer,machines?:string,session_id?:string,trace_id?:string,ref?:string,anchor_ms?:integer,before_ms?:integer,after_ms?:integer,signal_class?:'anomaly'|'incident'|'slo'|'resource_budget',code?:string,budget_status?:string,metric_ids?:string,step_ms?:integer,stat?:'p95'|'count'|'sum',surface?:string,platform?:string,engine?:string,build?:string,baseline_from_ms?:integer,baseline_to_ms?:integer,baseline_build?:string,limit?:integer,cursor?:string}}; operator-only retained evidence, exact half-open observation windows, start with catalog. Continuation passes kind and cursor. Check per-target scan and producer coverage; partial/absent is inconclusive";
    "diagnostics.log", false, "{id:string}";
    "diagnostics.incidents", false, "{}";
    "diagnostics.upgrade_overview", false, "{query?:{compact?:boolean,status?:'all'|'attention',machine?:string,plugin?:string,machines?:string,plugins?:string,drift_status?:string,layers?:string,include_operations?:boolean,operations_limit?:integer,operations_from_ms?:number,operations_to_ms?:number,operations_cursor?:string,refresh?:boolean}}; operator-only fleet drift and caller-scoped trailing sessions. CSV machines/plugins (or singular alias), layers=fleet,plugins,components,sessions,operations; drift_status=current,update_available,missing_desired,extra_undesired,ahead_of_catalog,draining_leases,sdk_incompatible,no_admission_target,no_platform_release,unmanaged,digest_mismatch,installing,uninstalling,failed,incompatible; max 16 items each. Operation ranges 1m..30d, omitted bounds retain latest history; repeat filters with operations_next_cursor. Compact <=10 KiB; short digests are not install authority. Read plugins.catalog for exact digests; compact:false for full view";
    "evals.exemplars", false, "{query:{metric:string,window?:string,from_ms?:integer,to_ms?:integer,side?:'numerator'|'denominator',dim?:string,value?:string,provider?:string,model?:string,execution_mode?:string,session_origin?:string,account_id?:string,machine_id?:string,cursor?:string,limit?:integer,detail?:'compact'|'full'}}; operator-only identifiers from newest matching facts of visible session incarnations. Window at most 90 days and within raw retention. Limit 1..20. Repeat filters with next_cursor.";
    "evals.compare", false, "{query:{metric:string,a_window?:string,b_window?:string,a_from_ms?:integer,a_to_ms?:integer,b_from_ms?:integer,b_to_ms?:integer,window?:string,from_ms?:integer,to_ms?:integer,dim?:string,a?:string,b?:string,provider?:string,model?:string,execution_mode?:string,session_origin?:string,account_id?:string,machine_id?:string,detail?:'compact'|'full'}}; operator-only observational change across two windows or strata with clustered intervals where covered";
    "evals.drilldown", false, "{query:{metric:string,dim:string,window?:string,from_ms?:integer,to_ms?:integer,cursor?:string,limit?:integer,provider?:string,model?:string,execution_mode?:string,session_origin?:string,account_id?:string,machine_id?:string,detail?:'compact'|'full'}}; operator-only ranked stratum breakdown and shrinkage; repeat filters with next_cursor";
    "evals.metric", false, "{query:{metric:string,window?:string,from_ms?:integer,to_ms?:integer,granularity?:'auto'|'hour'|'day',by?:string,include?:string,provider?:string,model?:string,execution_mode?:string,session_origin?:string,account_id?:string,machine_id?:string,detail?:'compact'|'full'}}; operator-only metric series; include=series,distribution,control and detail=full for quantile histograms";
    "evals.overview", false, "{query?:{window?:string,from_ms?:integer,to_ms?:integer,domain?:string,include?:'sparkline',provider?:string,model?:string,execution_mode?:string,session_origin?:string,account_id?:string,machine_id?:string,detail?:'compact'|'full'}}; operator-only metric scorecard, default 7d and maximum 90d";
    "evals.health", false, "{}; operator-only eval ledger, capture and projector health with a fixed 24-hour window";
    "evals.registry", false, "{query?:{cursor?:string,limit?:integer,detail?:'compact'|'full'}}; operator-only active eval metric declarations and exact pack generations, including retired definitions. Limit 1..50, default 20. Repeat query with next_cursor.";
    "diagnostics.observability_overview", false, "{query?:{window?:string,from_ms?:number,to_ms?:number,surface?:string,engine?:string,operation?:string,milestone?:string,build?:string,budget_status?:string,include_trends?:boolean,refresh?:boolean}}; operator-only Clio aggregates. window 5m..30d (e.g. 2h), default 24h, OR an exact 1m..30d epoch-ms range. CSV <=16 items; all alone. surface=desktop,mobile; engine=blink,webkit,gecko,other; operation=session.switch,transcript.scrollback,prompt.input,prompt.long_input,transcript.stream,main_thread_stall; budget_status=pass,warn,breach,insufficient_samples,incomplete,observed; bounded milestone/build tokens. Coverage/status_counts precede cohort filters, resolved_query echoes bounds; use local_query_complete + row coverage for RUM. Trends <=12 points. http_429: retry after 2s, do not read raw storage";
    "diagnostics.signal_digest", false, "{query?:{day?:integer,offset?:integer,limit?:integer}}; operator-only daily typed signals. day is UTC epoch day, default latest completed day. Own UI evidence only; 45 days retained, preceding 7-day baseline, missing coverage is not health. limit 1..50, repeat day with next_offset.";
    "diagnostics.signal_triage", true, "{body:{key:string,action:'acknowledge'|'fixed_pending_confirm',fixed_at_build?:string,deployed_at?:integer}}; operator-only own UI triage and shared Controller/Machine codes. Exact key from signal_digest; a fixed code requires registered regression test locks. Unwitnessed remote builds require the declared deployment epoch-ms and stay pending until verified evidence. No account setting or Provider effect.";
    "diagnostics.ui_anomalies", false, "{query?:{window?:string,from_ms?:number,to_ms?:number,domain?:string,code?:string,code_prefix?:string,level?:string,surface?:string,build?:string,trace_id?:string,cursor?:string,limit?:number}}; operator-only own UI evidence (admin HTTP may see across owners). Same window/range grammar; CSV <=16: domain=transcript,richtext,draft,queue,delivery,network; level=warning,error,critical; surface=desktop,mobile,tablet,other; bounded build tokens; code OR code_prefix; limit 1..50. Repeat filters with next_cursor to continue pinned range; if truncated without cursor narrow range. http_429: retry after 2s, do not read raw storage";
    "documents.history", false, "{id:string}; metadata index; content only through history_snapshot";
    "documents.history_snapshot", false, "{id:string,revision:string}";
    "documents.undo_copy", true, "{session_id:string,cmid:string,body:{text:string,content:unknown[]}}; removes the draft copy only if unchanged";
    "sync.read", false, "{state:'title'|'order'|'workspace-order'|'folders'|`queue:${string}`|`mobile-review:${string}`}; only owned sessions/folders";
    "sync.apply", true, "{state:string,name:string,args:unknown}; existing typed UI sync mutation and permission checks; operation supplies mutation id. Review: state mobile-review:<session> sets the comparison and bound repositories; describe lists mutations";
    "ci.fleet_state", false, "{query?:{repo?:string}}; snapshot of changes, jobs, hosts, workers and train counts (up to 500 each)";
    "ci.change_submit", true, "{body:{change_id?:string,repo:string,target_branch?:string,intent:string,revision_oid:string,depends_on?:string[],vasco_spec?:string,risk_tier?:'routine'|'high'|'critical',owner_session_id?:string}}; owner defaults to caller";
    "ci.change_revise", true, "{change_id:string,body:{revision_oid:string}}; append immutable revision";
    "ci.change_withdraw", true, "{change_id:string}; withdraw before integration";
    "ci.bundle_submit", true, "{body:{bundle_id:string,planner_session_id:string,repo:string,target_branch:string,change_ids:string[]}}; planner must be caller, up to 128 changes";
    "experiments.list", false, "{query?:{state?:string,layer?:string,limit?:number,cursor?:string}}; lists owner experiments, pending proposal counts, and operator policy floors";
    "experiments.read", false, "{experiment_id:string,query?:{revision?:number}}; full experiment header, declarative spec, proposals, audit log, and decision snapshots";
    "experiments.metrics", false, "{experiment_id:string,query?:{mode?:'preregistered'|'exploratory',provider?:string}}; live decision_rule_insitu_v1 metrics report with SRM, bootstrap CIs, proxies, and guardrail health";
    "experiments.assignments", false, "{experiment_id:string,query?:{arm?:string,source?:string,limit?:number,cursor?:string}}; paginated owner-scoped session experiment assignments";
    "experiments.proposals", false, "{query?:{experiment_id?:string,state?:string}}; list approval-bound transition proposals";
    "experiments.session_assignments", false, "{session_id:string}; effective experiment assignments frozen on one owned session";
    "experiments.create", true, "{body:{spec:ExperimentSpec,reason?:string}}; creates a draft experiment (requires experiments.ai_control_policy='draft_and_pause'; never activates live traffic)";
    "experiments.update_draft", true, "{experiment_id:string,body:{expected_revision:number,spec:ExperimentSpec,reason?:string}}; CAS draft spec update";
    "experiments.propose_transition", true, "{experiment_id:string,body:{expected_revision:number,action:'start'|'resume'|'conclude'|'clear_safety_fence',winner_arm?:string,reason?:string}}; creates a pending human-approval proposal bound to revision + spec_sha256; denied if caller or transitive lineage is enrolled in target layer";
    "experiments.pause", true, "{experiment_id:string,body:{expected_revision?:number,reason?:string}}; emergency pause safety brake (allowed under draft_and_pause)";
    "experiments.create_debug_session", true, "{experiment_id:string,body:{arm:string,session:NewSessionRequest}}; creates a fresh creation-time pinned debug session excluded from randomized KPIs";
    "admission.profiles", false, "{query?:{kind?:'placement_profile'|'call_policy'|'environment_profile'|'project_environment',include_archived?:boolean}}; owner-only P10 Portolan B profile heads and base watermark";
    "admission.metrics", false, "{}; owner-only P10 budget and admission summary (settled, reserved, unknown, remaining without double counting; live cutover default-off)";
    "admission.profile_plan", true, "{kind:'placement_profile'|'call_policy'|'environment_profile'|'project_environment',slug:string,expected_revision:integer,fields:object,dependencies?:string[],ceiling?:object}; compiles and authorizes a scoped Portolan B plan returning canonical plan_digest, base, dependency_revisions, and requires_step_up";
    "admission.profile_apply", true, "{kind:'placement_profile'|'call_policy'|'environment_profile'|'project_environment',slug:string,base:integer,expected_revision:integer,plan_digest:string,fields:object,dependencies?:string[],ceiling?:object}; applies a planned Portolan B edit with recheck at apply; agents may ONLY narrow (Decision::Allowed), widening or incomparable edits require Human with fresh plan-bound Cardea step-up, drift returns conflict without writes; exact replay via matrix_receipt";
    "admission.ask_owner", true, "{action:'account_grant_issue'|'account_grant_revoke'|'sovereign_ceiling_edit'|'host_floor_edit',summary:string,target?:string}; person-only sovereign actions can NEVER be applied directly by an agent and expose at most ask_owner";
}

pub fn find(name: &str) -> Option<&'static Operation> {
    OPERATIONS.iter().find(|op| op.name == name)
}

pub fn list(domain: Option<&str>) -> Value {
    if let Some(domain) = domain {
        return json!({"operations":OPERATIONS.iter().filter(|op| op.name.split('.').next()==Some(domain))
            .map(|op| json!({"name":op.name,"write":op.write})).collect::<Vec<_>>()});
    }
    let mut domains = std::collections::BTreeMap::<&str, usize>::new();
    for op in OPERATIONS {
        *domains
            .entry(op.name.split('.').next().unwrap())
            .or_default() += 1;
    }
    json!({"domains":domains,
        "next":"control.list(domain), then control.describe(name)",
        "exceptions":{"identity":"Interactive login, passkeys, credential export and granting authority stay with their identity owner.",
        "host":"Device-local config, binary deployment and host enrollment use their owning CLI; no host credential is inherited by a session.",
        "native":"Filesystem/code editing and native agent execution retain the runtime's native tools.",
        "machine_scope":"A parent executing outside the Controller host cannot write to other Machines or shared state (machine_scope_denied).",
        "streams":"UI subscriptions, telemetry ingestion and browser leases retain their protocol owners."}})
}

pub fn describe(name: &str) -> Option<Value> {
    let op = find(name)?;
    let mut value = json!({"name":op.name,"write":op.write,"input":op.input,
        "invoke":if op.write {"matrix_execute({action:'control.apply',operation,arguments:{name,input}})"} else {"matrix.control.read(name,input,{path?,offset?,limit?,chars?,describe?})"},
        "receipt":if op.write {Some("matrix_receipt({domain:'control',operation}); accepted is submission, not completion. Pending/unknown is not safe to replay under a new id.")} else {None}});
    match name {
        "tools.defaults" => {
            value["types"] = json!(
                "type PolicySource={id:string,revision:number,concurrency:number|null,tool_count:number|null,head:{revision:number,concurrency:number|null}|null,shared:boolean,consumers:string[],affected_agents:{id:string,name:string,revision:number,effective_concurrency:number}[]};"
            )
        }
        "tools.defaults_set" | "tools.session_set" => value["types"] = json!(TOOLS_TYPES),
        "projects.request" => {
            value["types"] = json!(
                "type MachineWorkspace={id:string,display_name:string,canonical_path:string};"
            )
        }
        "sync.apply" => value["mutations"] = sync_mutations(),
        _ => {}
    }
    Some(value)
}

pub const SDK: &str = r#"
export interface Cowboy {
 control: {
  list(domain?:string):Promise<unknown>; // small catalog; no payloads or schemas
  describe(name:string):Promise<unknown>; // exact operation input, authority and receipt contract
  read(name:string,input?:object,selection?:{path?:string;offset?:number;limit?:number;chars?:number;describe?:boolean}):Promise<unknown>;
 };
}
// Writes: matrix_execute({action:'control.apply',operation,arguments:{name,input}}).
// Reads cannot invoke writes. Same operation + identical input never submits twice.
// Receipts: matrix_receipt({domain:'control',operation}). Pending/unknown needs observation,
// never an automatic new operation. Domain admission does not prove asynchronous completion.
// Prefer MCP for Matrix state and control. CLI remains a supported fallback when the
// live MCP capability is unavailable; do not repeatedly reload help at the same revision.
"#;

const TOOLS_TYPES: &str = r#"
type CallTarget={agent:string,preset?:string,options?:Record<string,string>}; // preset/options mutually exclusive
type ReviewPreferences={claude:('opus'|'fable')[],gpt:('astra'|'sol')[],claude_effort?:'max'|'standard',gpt_effort?:'max'|'standard'}; // orders nonempty, unique, preferred first; defaults opus→fable and sol→astra. *_effort orders effort inside a family for reviews not declared risk:'high': max (default) tries Max first, standard starts at medium/default
type AgentTools={schema:1,memory:{tools:boolean,recall:boolean},calls:{enabled:boolean,targets:CallTarget[],default:string,max_concurrent:number,max_per_turn:number,review?:ReviewPreferences,images?:boolean,self_images?:boolean,self_calls?:boolean}}; // an agent may only turn the image switches off
type SessionTools={schema:1,memory?:{tools?:boolean,recall?:boolean},calls?:{enabled?:boolean,targets?:CallTarget[],default?:string,max_per_turn?:number,review?:Partial<ReviewPreferences>}}; // max_per_turn 1-256, omitted inherits the agent-kind default; an agent may only lower it
// Review only; each omitted family inherits the agent-kind Settings default.
// Never widen calls permissions when changing a preference. Read the current document and preserve unrelated fields.
"#;

fn sync_mutations() -> Value {
    json!({
        "title":{"rename":"{session_id:string,title:string}"},
        "order":{"reorder":"{order:string[]}"},
        "workspace-order":{"reorder":"{order:string[]}; session:<id> / draft:<id>, only the caller's ordering"},
        "folders":{
            "create":"{id:string,name:string,parent?:string|null,project?:string|null,defaults?:Record<string,string|null>}",
            "rename":"{id:string,name:string}", "move":"{id:string,parent:string|null}",
            "reorder":"{parent?:string|null,order:string[]}", "bind":"{id:string,project:string|null}",
            "place":"{session_ids:string[],folder:string|null}", "remove":"{id:string}; keeps child folders and sessions",
            "defaults":"{id:string,values:Record<string,string|null>,inherit?:string[]}; keys from folders.defaults_set"
        },
        "mobile-review:<owned-session>":{
            "setDirectory":"{directory:string|null}|{inherit:true}; prefer preferences.update for revision-checked defaults",
            "setRemoteReview":"{binding:null|{plugin_id:string,view:string,host:string,owner:string,repository:string,repository_id:string,number:string}}",
            "selectRemoteReview":"{selected:boolean}",
            "open":"{path:string,reveal?:boolean}; reveal requests the active session's Review surface without changing the active session", "close":"{path:string}", "activate":"{path:string|null}",
            "reorder":"{paths:string[]}", "setPinned":"{path:string,pinned:boolean}",
            "setMode":"{mode:'files'|'git'}", "setComparison":"{comparison:string|null}: '' uncommitted, a refs/... branch through the working tree, committed:refs/... stopping at HEAD, null follows the repository default",
            "bind":"{context:string}: show this code context in the session's Review, as session::<id>, workspace::<machine>::<id> (projects.workspaces), or worktree::<machine>::<workspace-id>::<hex of the absolute path> for a task worktree of that registered repository no session owns (Hawk-local Machines only); use when work spans repositories the session's own worktree does not hold. Grants no file access",
            "unbind":"{context:string}",
            "markReviewed":"{key:string,revision?:string|null}",
            "setPosition":"{path:string,line:number,revision?:string|null}"
        }
    })
}
