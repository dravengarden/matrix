
// Only the separately packaged copy can enter this branch. The component
// selection for the other Machine is never authority over this dataset.
fn checkout_admitted(namespace: &Path, machine: &str) -> Result<bool> {
    let Some(revision) = option_env!("NEXT_CHECKOUT_WRITER_REVISION") else { return Ok(false) };
    let profile=Path::new("/etc/matrix-next/checkout-machine");
    let receipt=Path::new("/etc/matrix-next/checkout-reader-floor.json");
    let selected=selected_release(profile)?;
    let exe=selected.join("bin/.next-machine-copy-wrapped");
    let meta=exe.symlink_metadata()?;
    trusted_metadata(&meta,0)?;
    ensure!(meta.is_file() && exe.canonicalize()? == exe && std::env::current_exe()? == exe,
        "checkout writer executable not selected");
    trusted_parents(receipt)?;
    let floor: Floor=serde_json::from_slice(&read_regular(receipt,0)?)?;
    floor.validate(namespace,machine)?;
    ensure!(floor.revision==revision && floor.release==selected && selected_release(profile)?==selected,
        "checkout reader floor is not for this package");
    Ok(true)
}
