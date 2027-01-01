namespace Push;
alias Id = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-", 128>;
alias Endpoint = Text<2048>;
alias Key = Text<128>;
model Keys { auth: Key; p256dh: Key; }
alias SubscribeTag = "subscribe";
alias RemoveTag = "remove";
model Subscribe { tag: SubscribeTag; operation: Id; endpoint: Endpoint; keys: Keys; }
model Remove { tag: RemoveTag; operation: Id; endpoint: Endpoint; }
alias Flag = Bool;
model Choices { input: Flag; error: Flag; completed: Flag; }
alias ChooseTag = "choose";
model Choose { tag: ChooseTag; operation: Id; endpoint: Endpoint; choices: Choices; }
alias ChosenTag = "chosen";
model ReadChoices { tag: ChosenTag; endpoint: Endpoint; }
model Chosen { tag: ChosenTag; choices: Choices; }
union Request { Subscribe, Remove, Choose, ReadChoices }
alias StoredTag = "stored";
model Stored { tag: StoredTag; operation: Id; }
model ServerKey { public_key: Key; }
enum Kind { approval, question, finished, failed, limit }
model Notice { session: Id; kind: Kind; }
model Replies { stored: Stored; chosen: Chosen; key: ServerKey; }
model Contract { command: Request; state: Replies; effects: Notice; }
