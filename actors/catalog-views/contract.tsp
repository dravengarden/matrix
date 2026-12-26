namespace CatalogViews;

alias Label = Text<65536>;
alias Body = Text<1048576>;
alias Time = Int<0, 9007199254740991>;
alias Flag = Bool;
alias Labels = List<Label, 4096>;
alias MaybeLabels = Nullable<Labels>;
alias MaybeBody = Nullable<Body>;
alias Facts = List<Fact, 4096>;
model Command { nowMs: Time; facts: Facts; }
model Contract { command: Command; }

alias CompileTag = "compile";
alias CardsTag = "cards";
alias ProfilesTag = "profiles";
union Fact { Compile, Cards, Profiles }
union Answer { Compiled, Projected, Grouped }

enum Mode { validate, preview }
model FileEntry { path: Label; text: Body; }
alias Files = List<FileEntry, 4096>;
model Current { key: Label; revision: Label; }
alias Heads = List<Current, 4096>;
model Original { key: Label; fields: Body; dependencies: Labels; }
alias Originals = List<Original, 4096>;
model Compile { tag: CompileTag; mode: Mode; files: Files; current: Heads; originals: Originals; }
model Revision { key: Label; revision: Label; runtime_skill?: Body; }
alias Revisions = List<Revision, 4096>;
enum Action { add, edit, delete }
model Change { field: Label; before: Body; after: Body; }
alias Changes = List<Change, 4096>;
model Impact { key: Label; action: Action; changes: Changes; affected: Labels; dependencies: MaybeLabels; effective_revision: MaybeBody; }
alias Impacts = List<Impact, 4096>;
model Compiled { tag: CompileTag; revisions: Revisions; impact: Impacts; }

enum Kind { agent, route, account, identity, entitlement, machine, service, session, call, runtime, `model`, skill, mcp_server, policy_profile, automation, workspace, provider, offering }
model Fields {
 runtime?: Label; backend?: Label; usable?: Flag; revision?: Time; candidates?: Time;
 provider?: Label; provider_key?: Label; eligible?: Flag; ready?: Flag; verified?: Flag;
 connected?: Flag; schedulable?: Flag; sessions?: Time; active?: Flag; status?: Label;
 queued?: Time; available?: Flag; family?: Label; vendor?: Label; maker?: Label;
 bindings?: Time; shared?: Flag; active_revision?: Label; pending_revision?: Label;
 approval_pending?: Flag; task?: Label; context_window?: Time;
}
enum Activation { pending, override }
model AgentInfo { definition_rev: Label; archived: Flag; activation?: Activation; }
model Facet { rev: Label; tokens: Time; }
model CardInput { kind: Kind; id: Label; name: Label; state: Label; facts: Fields; links: Labels; agent?: AgentInfo; definition_rev?: Label; observation?: Label; supply?: Body; }
alias Inputs = List<CardInput, 4096>;
model Cards { tag: CardsTag; rows: Inputs; runtimes?: Flag; }
alias Version = "matrix.card.v1";
alias Actions = List<Label, 0>;
model Facets { supply?: Facet; bindings?: Facet; }
model Card {
 ref: Label; kind: Kind; name: Label; state: Label; summary: Label; rev: Label;
 api_rev: Version; facts: Fields; links: Labels; view_rev: Label; live_rev: Label;
 actions: Actions; facets: Facets;
}
alias Results = List<Card, 4096>;
model Projected { tag: CardsTag; cards: Results; }

model ProfileRow { id: Label; revision: Time; resource: Label; agent_id: Label; shared: Flag; }
alias ProfileRows = List<ProfileRow, 4096>;
model Profiles { tag: ProfilesTag; rows: ProfileRows; }
model Profile { id: Label; revision: Time; resource: Label; affected_agents: Labels; shared: Flag; }
alias ProfileCards = List<Profile, 4096>;
model Grouped { tag: ProfilesTag; cards: ProfileCards; }
