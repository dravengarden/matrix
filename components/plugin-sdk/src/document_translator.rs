//! Declarative description of a document translation service. The Controller
//! chooses how to reach it; a package never names an endpoint or a credential.

use std::collections::BTreeSet;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::PluginManifest;

pub const DOCUMENT_TRANSLATOR_SCHEMA_VERSION: u16 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentTranslatorContract {
    pub schema_version: u16,
    pub id: String,
    pub version: String,
    pub display_name: String,
    pub description: String,
    pub protocol: DocumentTranslatorProtocol,
    /// Languages the service translates into, as BCP 47 tags.
    pub target_languages: Vec<String>,
}

/// Closed, because the Controller must implement what it forwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentTranslatorProtocol {
    /// `/v1/translations` of <https://github.com/dravengarden/torres>.
    TorresHttpV1,
}

pub(crate) fn validate_manifest(
    manifest: &PluginManifest,
    contract: &DocumentTranslatorContract,
) -> Result<()> {
    ensure!(
        contract.schema_version == DOCUMENT_TRANSLATOR_SCHEMA_VERSION,
        "unsupported document translator contract"
    );
    ensure!(
        manifest.entrypoint == "contract.json",
        "document translator requires contract.json"
    );
    ensure!(
        contract.id == manifest.id && contract.version == manifest.version,
        "document translator payload identity mismatch"
    );
    ensure!(
        (1..=64).contains(&contract.display_name.len())
            && (1..=256).contains(&contract.description.len()),
        "invalid document translator description"
    );
    ensure!(
        (1..=32).contains(&contract.target_languages.len())
            && contract
                .target_languages
                .iter()
                .collect::<BTreeSet<_>>()
                .len()
                == contract.target_languages.len()
            && contract.target_languages.iter().all(|tag| language(tag)),
        "invalid document translator target languages"
    );
    Ok(())
}

fn language(tag: &str) -> bool {
    tag.len() <= 35
        && tag.split('-').enumerate().all(|(index, part)| {
            let minimum = if index == 0 { 2 } else { 1 };
            (minimum..=8).contains(&part.len())
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphabetic() || (index > 0 && byte.is_ascii_digit()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DOCUMENT_TRANSLATOR_RELEASE_SCHEMA_VERSION, PluginPackage, PluginPayload};

    fn package(change: impl FnOnce(&mut DocumentTranslatorContract)) -> Result<PluginPackage> {
        let manifest: PluginManifest =
            serde_json::from_str(include_str!("../../../plugins/torres/plugin.json")).unwrap();
        let mut contract =
            serde_json::from_str(include_str!("../../../plugins/torres/contract.json")).unwrap();
        change(&mut contract);
        PluginPackage::new(
            manifest.clone(),
            manifest.component_release.clone(),
            PluginPayload::DocumentTranslator(contract),
        )
    }

    #[test]
    fn the_first_party_translator_is_valid_and_controller_only() {
        let package = package(|_| {}).unwrap();
        assert!(!package.manifest.kind.machine_installable());
        assert_eq!(
            package.minimum_release_schema(),
            DOCUMENT_TRANSLATOR_RELEASE_SCHEMA_VERSION
        );
        assert!(package.validate_host_contract(None).is_ok());
        assert!(
            package
                .validate_host_contract(Some(&std::collections::BTreeMap::new()))
                .is_err()
        );
    }

    #[test]
    fn a_translator_must_match_its_manifest_and_name_its_languages() {
        assert!(package(|contract| contract.id = "other".to_owned()).is_err());
        assert!(package(|contract| contract.version = "9.9.9".to_owned()).is_err());
        assert!(package(|contract| contract.schema_version = 2).is_err());
        assert!(package(|contract| contract.target_languages.clear()).is_err());
        for tag in ["zh_CN", "", "z", "zh-", "../x"] {
            assert!(
                package(|contract| contract.target_languages = vec![tag.to_owned()]).is_err(),
                "{tag:?}"
            );
        }
    }

    #[test]
    fn an_endpoint_or_credential_cannot_be_packaged() {
        for field in ["endpoint", "token"] {
            let mut contract: serde_json::Value =
                serde_json::from_str(include_str!("../../../plugins/torres/contract.json"))
                    .unwrap();
            contract[field] = "x".into();
            assert!(serde_json::from_value::<DocumentTranslatorContract>(contract).is_err());
        }
    }
}
