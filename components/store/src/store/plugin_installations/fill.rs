//! A journal of any size for tests, without one transaction for each phase.
use super::*;
use crate::plugin_operation::installation::fixture;

impl Store {
    /// Adds `count` valid operations in `phase`, each for a Plugin of its own.
    pub async fn fill_plugin_installs_for_test(
        &self,
        count: i64,
        phase: InstallPhase,
    ) -> Result<()> {
        let mut rows = Vec::new();
        for index in 0..count {
            let mut intent = fixture(&format!("fill-{index}"));
            intent.plugin_id = format!("fill-{index}");
            let document = serde_json::to_string(&intent)?;
            rows.push(format!(
                "('{}','{}','{}','{}','{document}','{:x}','{}',{index}+1,{index}+1)",
                intent.operation_id,
                intent.service_id,
                intent.machine_id,
                intent.plugin_id,
                Sha256::digest(document.as_bytes()),
                phase.as_str(),
            ));
        }
        for rows in rows.chunks(400) {
            self.execute_for_test(&format!(
                "INSERT INTO plugin_install_operations \
                 (operation_id, service_id, machine_id, plugin_id, intent, intent_sha256, phase, \
                  created_at_ms, updated_at_ms) VALUES {}",
                rows.join(",")
            ))
            .await?;
        }
        Ok(())
    }
}
