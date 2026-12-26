namespace SettingsReads;
alias Time = Int<0, 9007199254740991>;
alias Label = Text<8192>;
alias Flag = Bool;
alias Rank = Int<0, 65535>;
alias Maybe = Nullable<Label>;
alias Minutes = Nullable<Time>;
alias Facts = List<Fact, 1>;
model Command { nowMs: Time; facts: Facts; }
model Contract { command: Command; }
union Fact { About, Rollover }
union Answer { Choices, Providers }

alias AboutTag = "about";
model Binding { account: Label; product?: Maybe; order?: NullableRank; }
alias NullableRank = Nullable<Rank>;
alias Bindings = List<Binding, 4096>;
model Entry { id: Label; label: Label; }
alias Entries = List<Entry, 4096>;
model Group { id: Label; identity_id: Label; primary_identity_id?: Maybe; }
alias Groups = List<Group, 4096>;
model Machine { id: Label; display_name: Label; }
alias Machines = List<Machine, 4096>;
model About { tag: AboutTag; bindings: Bindings; accounts: Entries; groups: Groups; machines: Machines; }
model Usage { id: Label; name: Label; identity_id?: Maybe; }
model Name { id: Label; name: Label; }
alias UsageOrder = List<Usage, 8192>;
alias MachineOrder = List<Name, 4096>;
model Orders { usage_order: UsageOrder; machine_order: MachineOrder; }
model Choices { tag: AboutTag; choices: Orders; }

alias RolloverTag = "rollover";
model Source { id: Label; name: Label; independent: Flag; }
alias Sources = List<Source, 4096>;
model Rollover { tag: RolloverTag; entries: Sources; }
model Provider {
 id: Label; name: Label; builtin_idle_minutes: Minutes; recommended_idle_minutes: Minutes;
 policy_restricted: Flag; restriction: Maybe; keepalive_independent: Flag;
}
alias Options = List<Provider, 4096>;
model Providers { tag: RolloverTag; providers: Options; }
