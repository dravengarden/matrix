namespace Preferences;
alias Id = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-", 128>;
alias Count = Int<0, 9007199254740991>;
alias Flag = Bool;
alias Providers = List<Id, 2>;
model CallDefaults {
  enabled: Flag;
  targets: Providers;
  preferred: Id;
  concurrent: Count;
  per_turn: Count;
}
model AgentPolicy { provider: Id; revision: Count; settings?: CallDefaults; }
alias Policies = List<AgentPolicy, 2>;
model AgentCatalog { policies: Policies; open: Count; enabled: Flag; }
model Contract { state: AgentCatalog; command: AgentPolicy; }
