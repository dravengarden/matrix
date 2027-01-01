namespace SignIn;
alias Subject = NonBlankText<512>;
alias Milliseconds = Int<0, 9007199254740991>;
model BrowserSession { person: Subject; expires_ms: Milliseconds; }
model Contract { state: BrowserSession; }
alias Current = Bool;
model BrowserGrant { current: Current; expires_ms: Milliseconds; }
alias BrowserGrants = List<BrowserGrant, 4096>;
model BrowserInventory { sessions: BrowserGrants; }

enum Protocol { v4, v1 }
alias Issuer = NonBlankText<256>;
alias PrincipalId = NonBlankText<22>;
alias KeyId = NonBlankText<43>;
alias CallbackUri = NonBlankText<2048>;
model V1Profile {
  issuer: Issuer;
  principal_id: PrincipalId;
  kid: KeyId;
  callback_uri: CallbackUri;
  subject: Subject;
}
