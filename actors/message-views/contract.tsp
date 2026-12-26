namespace MessageViews;
alias Count = Int<0, 9007199254740991>;
alias Number = Int<-9007199254740991, 9007199254740991>;
alias Option = Nullable<Number>;
alias TextArg = Nullable<Label>;
alias Label = Text<65536>;
alias Body = Text<1048576>;
alias Flag = Bool;
alias QueueTag = "queue";
alias MessageTag = "message";
alias DocumentTag = "document";
alias HeadingTag = "heading";
alias ErrorTag = "error";
model PageArgs { after?: TextArg; limit?: Option; chars?: Option; }
model WindowArgs { offset?: Option; chars?: Option; }
model Block { type?: TextArg; text?: TextArg; }
alias Blocks = List<Block,4096>;
model Schedule { fire_at_ms: Number; }
model Message { id: Label; text: Body; content: Blocks; schedule?: Schedule; }
alias Messages = List<Message,4096>;
model Queue { tag: QueueTag; args: PageArgs; messages: Messages; }
model Single { tag: MessageTag; args: WindowArgs; message: Message; }
enum Kind { document, folder }
model Draft {
  id: Label; kind: Kind; title: Label; parent_id: TextArg; body: Body; attachments: Count;
  revision: Number; body_revision: Number; metadata_revision: Number; updated_at_ms: Number;
  deleted: Flag; trashed_at_ms?: Number; source_session_id?: Label;
}
model Document { tag: DocumentTag; args: WindowArgs; document: Draft; }
model Heading { tag: HeadingTag; args: WindowArgs; document: Draft; }
union Fact { Queue, Single, Document, Heading }
alias Facts = List<Fact,1>;
model Command { nowMs: Count; facts: Facts; }
model Contract { command: Command; }
alias Next = Nullable<Count>;
model Range { offset: Count; next: Next; total: Count; }
model Item { id: Label; text: Label; attachments: Count; scheduled_at_ms?: Number; range: Range; }
alias Items = List<Item,100>;
model QueueAnswer { tag: QueueTag; value: Items; }
model MessageAnswer { tag: MessageTag; value: Item; }
model Summary {
  id: Label; kind: Kind; title: Label; parent_id: TextArg;
  revision: Number; body_revision: Number; metadata_revision: Number; updated_at_ms: Number;
  deleted: Flag; trashed_at_ms?: Number; source_session_id?: Label;
}
model Full {
  id: Label; kind: Kind; title: Label; parent_id: TextArg; body: Label;
  revision: Number; body_revision: Number; metadata_revision: Number; updated_at_ms: Number;
  deleted: Flag; trashed_at_ms?: Number; source_session_id?: Label;
  attachments: Count; range: Range;
}
model DocumentAnswer { tag: DocumentTag; value: Full; }
model HeadingAnswer { tag: HeadingTag; value: Summary; }
model ErrorAnswer { tag: ErrorTag; error: Label; }
union Answer { QueueAnswer, MessageAnswer, DocumentAnswer, HeadingAnswer, ErrorAnswer }
