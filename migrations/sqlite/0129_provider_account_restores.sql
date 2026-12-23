-- The last restore of each database file after which all Claude accounts were
-- held (specs/changes/chg-n24pzc-hub-sunset, "Decided"). Written in the
-- transaction that holds them.
CREATE TABLE provider_account_restores (
    file TEXT PRIMARY KEY CHECK (file IN ('main', 'ledger')),
    epoch INTEGER NOT NULL
);
