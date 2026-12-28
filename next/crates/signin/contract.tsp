namespace SignIn;
alias Subject = NonBlankText<512>;
alias Milliseconds = Int<0, 9007199254740991>;
model BrowserSession { person: Subject; expires_ms: Milliseconds; }
model Contract { state: BrowserSession; }
alias Current = Bool;
model BrowserGrant { current: Current; expires_ms: Milliseconds; }
alias BrowserGrants = List<BrowserGrant, 4096>;
model BrowserInventory { sessions: BrowserGrants; }
