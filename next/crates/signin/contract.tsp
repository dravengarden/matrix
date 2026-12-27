namespace SignIn;
alias Subject = NonBlankText<512>;
alias Milliseconds = Int<0, 9007199254740991>;
model BrowserSession { person: Subject; expires_ms: Milliseconds; }
model Contract { state: BrowserSession; }
