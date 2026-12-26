namespace FolderViews;
alias Clock = Int<0,9007199254740991>;
alias Ordinal = Int<-9007199254740991,9007199254740991>;
alias Key = Text<200>;
alias Name = Text<80>;
alias MaybeKey = Nullable<Key>;
alias Setting = Text<65536>;
alias Value = Nullable<Setting>;
alias Defaults = Map<Value, 16>;
model Folder { id: Key; name: Name; parent: MaybeKey; position: Ordinal; project: MaybeKey; defaults?: Defaults; trashed_at_ms?: Ordinal; }
alias Folders = List<Folder,512>;
alias Placement = Map<Key,4096>;
model Query { session: Key; project: MaybeKey; }
alias Queries = List<Query,4096>;
model Fact { folders: Folders; placement: Placement; queries: Queries; }
alias Facts = List<Fact,1>;
model Command { nowMs: Clock; facts: Facts; }
model Contract { command: Command; }
model Snapshot { folders: Folders; placement: Placement; }
alias Choices = List<MaybeKey,4096>;
model Answer { display: Choices; snapshot: Snapshot; }
