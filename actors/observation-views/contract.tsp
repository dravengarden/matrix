namespace ObservationViews;
alias Label = Text<65536>;
alias JsonText = Text<1048576>;
alias MaybeJson = Nullable<JsonText>;
alias Flag = Bool;
alias BoolArg = Nullable<Flag>;
alias Time = Int<0, 9007199254740991>;
alias Signed = Int<-9007199254740991, 9007199254740991>;
alias NumberArg = Nullable<Signed>;
alias Position = Nullable<Time>;
alias Maybe = Nullable<Label>;
alias Labels = List<Label, 4096>;
alias SelectTag = "select";
alias PageTag = "page";
alias ListTag = "list";
alias ReadTag = "read";
alias ErrorTag = "error";
model Options { path?: Maybe; limit?: NumberArg; offset?: NumberArg; chars?: NumberArg; describe?: BoolArg; }
model Select { tag: SelectTag; data: JsonText; args: Options; }
model Page { tag: PageTag; data: JsonText; args: Options; }
model Binding { account: Label; label: Label; }
alias Bindings = List<Binding, 4096>;
model Refresh { last_attempt_at_ms: Signed; manual_refresh_after_ms: Signed; next_auto_refresh_at_ms: Signed; stale: Flag; failures?: Time; }
alias MaybeRefresh = Nullable<Refresh>;
model Observation {
  account: Label; status: Label; source: Label; observed: Signed; refresh: MaybeRefresh; error: Maybe;
  profile: MaybeJson; quota: MaybeJson; activity: MaybeJson;
}
alias Observations = List<Observation, 4096>;
model ListArgs { after?: Maybe; limit?: NumberArg; }
model ReadArgs { account?: Maybe; section?: Maybe; path?: Maybe; limit?: NumberArg; offset?: NumberArg; describe?: BoolArg; }
model Listing {
  tag: ListTag; args: ListArgs; bindings: Bindings; observations: Observations;
  refreshing: Labels; nextRefresh: Signed; interval: Time;
}
model Read {
  tag: ReadTag; args: ReadArgs; bindings: Bindings; observations: Observations;
  refreshing: Labels; nextRefresh: Signed; interval: Time;
}
union Fact { Select, Page, Listing, Read }
alias Facts = List<Fact,1>;
model Command { nowMs: Time; facts: Facts; }
model Contract { command: Command; }
model Range { offset: Time; next: Position; total: Time; }
enum Kind { array, object, value, string }
model Selection { path: Label; kind: Kind; describe?: Flag; data: JsonText; range: Range; }
model Selected { tag: PageTag; value: Selection; }
model Sections { account: Flag; quota: Flag; activity: Flag; }
model Summary {
  account: Label; label: Label; status: Label; source: Maybe; observed_at_ms: Position;
  refresh: MaybeRefresh; refreshing: Flag; error: Maybe; sections: Sections;
}
alias Accounts = List<Summary,100>;
model ListValue { accounts: Accounts; next: Maybe; next_refresh_at_ms: Signed; refresh_interval_ms: Time; }
model Listed { tag: ListTag; value: ListValue; }
enum Section { account, activity, quota }
model Detail {
  account: Label; label: Label; status: Label; source: Maybe; observed_at_ms: Position;
  refresh: MaybeRefresh; refreshing: Flag; error: Maybe; section: Section; available: Flag; page: Selection;
}
model ReadAnswer { tag: ReadTag; value: Detail; }
model Problem { tag: ErrorTag; error: Label; }
union Answer { Selected, Listed, ReadAnswer, Problem }
