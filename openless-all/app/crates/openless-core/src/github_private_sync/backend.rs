//! Native backend bridge; only the narrow snapshot can cross IPC.
use super::OpenLessBackend;
use crate::github_private_sync::PrivateSyncSnapshot;
use crate::{BackendError, BackendErrorCode};
impl OpenLessBackend {
    pub fn get_private_sync_snapshot(&self) -> Result<PrivateSyncSnapshot, BackendError> {
        self.local_migration_store
            .capture_private_preferences()
            .map_err(|e| BackendError::new(BackendErrorCode::InvalidState, e.to_string()))
    }
    pub async fn apply_private_sync_snapshot(
        &self,
        snapshot: PrivateSyncSnapshot,
        expected: PrivateSyncSnapshot,
    ) -> Result<(), BackendError> {
        self.local_migration_store
            .apply_private_preferences(snapshot, expected)
            .await
            .map_err(|e| BackendError::new(BackendErrorCode::InvalidState, e.to_string()))?;
        self.publish_preferences_changed();
        self.publish_vocabulary_changed();
        self.publish_style_packs_changed();
        Ok(())
    }
}
