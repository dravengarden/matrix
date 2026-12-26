//! Real placement and restore fixtures for call actor tests.
use super::*;

impl Store {
    pub async fn prepare_call_outbox_for_test(&self, home: &Path, ledger: &Ledger) -> Result<()> {
        let floor = home.join("test-outbox-floor");
        std::fs::write(
            &floor,
            serde_json::json!({"schema":1,"readerSchema":Outbox::FORMAT}).to_string(),
        )?;
        self.move_notifications_for_test(ledger, &floor).await?;
        self.move_outbox_as(home, ledger, &floor, &[ledger_format::OUTBOX])
            .await
    }

    pub async fn dispute_call_outbox_for_test(&self) -> Result<()> {
        self.set_moved_mark::<Outbox>(Some("moved:old")).await
    }

    pub fn may_write_outbox_for_test(&self) {
        self.moved.write_formats(&[ledger_format::OUTBOX]);
    }
}
