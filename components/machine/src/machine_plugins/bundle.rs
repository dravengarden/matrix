use super::*;
pub(super) fn validate_portable_bundle(
    auth: &cowboy_provider_sdk::AuthenticationContract,
    bundle: &PortableCredentialBundle,
) -> Result<()> {
    ensure!(
        bundle.portable_schema == auth.portable_schema,
        "portable credential schema mismatch"
    );
    let method = auth
        .methods
        .iter()
        .find(|method| method.id == bundle.method_id)
        .context("portable credential bundle references an unknown authentication method")?;
    let allowed: BTreeSet<_> = auth
        .credential_files
        .iter()
        .map(|file| file.bundle_key.as_str())
        .chain(auth.environment_projection.values().map(String::as_str))
        .collect();
    ensure!(
        bundle
            .values
            .keys()
            .all(|key| allowed.contains(key.as_str())),
        "portable credential bundle contains undeclared values"
    );
    ensure!(
        method
            .required_bundle_keys
            .iter()
            .all(|key| bundle.values.contains_key(key)),
        "portable credential bundle is missing a method-required value"
    );
    Ok(())
}

pub(super) fn verify_replica(
    package: &ProviderPackage,
    envelope: &SealedProviderAuth,
    bundle: &PortableCredentialBundle,
) -> Result<()> {
    ensure!(
        package.manifest.id == envelope.provider_id,
        "portable source provider mismatch"
    );
    validate_portable_bundle(&portable_contract::contract(package), bundle)?;
    portable_contract::verified_source(
        package,
        bundle,
        &envelope.auth_contract_fingerprint,
        &envelope.projection_schema,
        envelope.auth_generation,
    )?;
    Ok(())
}
