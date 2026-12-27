namespace SignIn;
alias Subject = NonBlankText<512>;
alias Milliseconds = Int<0, 9007199254740991>;
model BrowserSession { person: Subject; expires_ms: Milliseconds; }
model Contract { state: BrowserSession; }
alias AppFlag = Text<1>;
alias AppCode = Text<43>;
alias Verifier = Text<128>;
model SignInQuery { app?: AppFlag; challenge?: AppCode; }
model AppExchange { code: AppCode; verifier: Verifier; }
