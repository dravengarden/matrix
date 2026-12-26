namespace Example;
alias Count = Int<0, 100>;
alias Time = Int<0, 9007199254740991>;
model State { count: Count; }
model Command { nowMs: Time; }
model Effect { count: Count; }
model Contract { state: State; command: Command; effects: Effect; }
