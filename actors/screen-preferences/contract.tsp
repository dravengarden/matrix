namespace Screen;
alias Id = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_.:", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_.:", 128>;
alias Ids = List<Id, 256>;
alias Revision = Int<0, 9007199254740991>;
alias Scope = "about";
model Values {
  usage_order?: Ids;
  machine_order?: Ids;
  usage_top_bar_hidden?: Ids;
  usage_windows?: Ids;
}
model State { scope: Scope; revision: Revision; values: Values; }
model Command { nowMs: Revision; expected_revision: Revision; changes: Values; }
model Contract { state: State; command: Command; }
