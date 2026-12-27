namespace Push;
alias Id = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-", 128>;
alias Endpoint = Text<2048>;
alias Key = Text<128>;
model Keys { auth: Key; p256dh: Key; }
alias SubscribeTag = "subscribe";
alias RemoveTag = "remove";
model Subscribe { tag: SubscribeTag; operation: Id; endpoint: Endpoint; keys: Keys; }
model Remove { tag: RemoveTag; operation: Id; endpoint: Endpoint; }
union Request { Subscribe, Remove }
alias StoredTag = "stored";
model Stored { tag: StoredTag; operation: Id; }
model ServerKey { public_key: Key; }
enum Kind { approval, question, finished, failed }
model Notice { session: Id; kind: Kind; }
model Replies { stored: Stored; key: ServerKey; }
model Contract { command: Request; state: Replies; effects: Notice; }
