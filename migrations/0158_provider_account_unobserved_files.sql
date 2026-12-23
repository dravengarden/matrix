-- The database files for which all Claude accounts were already held because a
-- start could not tell whether they were restored. A row goes once the file was
-- observed again. `provider_account_restores` keeps the last restore dealt with
-- meanwhile.
CREATE TABLE provider_account_unobserved_files (
    file TEXT PRIMARY KEY CHECK (file IN ('main', 'ledger'))
);
