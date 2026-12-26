/// A statement elsewhere would use the rows a move leaves behind.
#[test]
fn only_these_files_name_the_hold_tables() {
    assert_eq!(
        super::table_files::files_naming(&[
            "provider_account_controls",
            "provider_account_fences",
            "provider_account_restores",
            "provider_account_unobserved_files",
        ]),
        [
            "components/store/src/store/account_controls.rs",
            "components/store/src/store/account_controls/ledger.rs",
            "components/store/src/store/account_controls/ledger/settle.rs",
            "components/store/src/store/copy.rs",
        ]
    );
}
