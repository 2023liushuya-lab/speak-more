//! Private-repo restore changes only three allowlisted domains. Complete journal images stay native.
use super::*;
use crate::cloud_sync_e2ee_documents::validate_sync_documents;
use crate::cloud_sync_e2ee_protocol::types::Tombstone;
use crate::github_private_sync::{InputPreferences, PrivateSyncSnapshot};
use serde_json::json;
pub(super) const PRIVATE_PREFERENCE_ORIGIN: &str = "https://private-preferences.speakmore.invalid";
impl CoreSyncStore {
    fn private_preference_scope(&self) -> SyncScope {
        SyncScope {
            service_origin: PRIVATE_PREFERENCE_ORIGIN.into(),
            owner_github_id: "1".into(),
            vault_id: "00000000-0000-4000-8000-000000000003".into(),
            key_id: "00000000-0000-4000-8000-000000000004".into(),
            device_id: self.inner.device.id.clone(),
        }
    }
    pub fn capture_private_preferences(&self) -> DocumentResult<PrivateSyncSnapshot> {
        let stamp = self.inner.gate.coherent_generation()?;
        let preferences = self.inner.repositories.preferences.get();
        let pack = self
            .inner
            .repositories
            .style_packs
            .get_or_default_active(&preferences.active_style_pack_id)
            .map_err(|_| DocumentError::CaptureFailed)?;
        let vocabulary = self
            .inner
            .repositories
            .vocabulary
            .list()
            .map_err(|_| DocumentError::CaptureFailed)?
            .into_iter()
            .map(|v| v.phrase)
            .collect();
        if self.inner.gate.coherent_generation()? != stamp {
            return Err(DocumentError::SourceChanged);
        }
        Ok(PrivateSyncSnapshot {
            vocabulary,
            prompt: pack.prompt,
            input_preferences: InputPreferences {
                dictation_hotkey: preferences.dictation_hotkey,
                audio_cue_on_record: preferences.audio_cue_on_record,
                cursor_context_enabled: preferences.cursor_context_enabled,
            },
        })
    }
    pub async fn apply_private_preferences(
        &self,
        desired: PrivateSyncSnapshot,
        expected: PrivateSyncSnapshot,
    ) -> DocumentResult<()> {
        crate::github_private_sync::validate_snapshot(&desired)
            .map_err(|_| DocumentError::InvalidDocument)?;
        let scope = self.private_preference_scope();
        if self.capture_private_preferences()? != expected {
            return Err(DocumentError::StalePreview);
        }
        // This complete snapshot is solely a native transaction before-image. It never crosses IPC/transport.
        let before = self.export_scope(scope.clone()).await?;
        if self.inner.gate.coherent_generation()?.0 != before.generation
            || self.capture_private_preferences()? != expected
        {
            return Err(DocumentError::StalePreview);
        }
        let preferences = self.inner.repositories.preferences.get();
        let active = self
            .inner
            .repositories
            .style_packs
            .get_or_default_active(&preferences.active_style_pack_id)
            .map_err(|_| DocumentError::CaptureFailed)?;
        let mut set = before.documents.documents().clone();
        let old: Vec<_> = set
            .documents
            .iter()
            .filter(|d| d.kind == DocumentKind::Dictionary)
            .cloned()
            .collect();
        set.documents.retain(|d| d.kind != DocumentKind::Dictionary);
        let mut kept = std::collections::BTreeSet::new();
        for (index, word) in desired.vocabulary.iter().enumerate() {
            let mut document = if let Some(previous) =
                old.iter().find(|d| d.value["phrase"] == *word)
            {
                previous.clone()
            } else {
                let id = uuid::Uuid::new_v4().to_string();
                LogicalDocument {
                    id: id.clone(),
                    kind: DocumentKind::Dictionary,
                    schema_version: 1,
                    value: json!({"id":id,"phrase":word,"note":null,"enabled":true,"hits":0,"createdAt":chrono::Utc::now().to_rfc3339()}),
                }
            };
            document.value["sortIndex"] = json!(index);
            kept.insert(document.id.clone());
            set.documents.push(document);
        }
        for removed in old.iter().filter(|d| !kept.contains(&d.id)) {
            set.tombstones
                .retain(|t| t.kind != DocumentKind::Dictionary || t.id != removed.id);
            set.tombstones.push(Tombstone {
                id: removed.id.clone(),
                kind: DocumentKind::Dictionary,
                deleted_at: chrono::Utc::now().to_rfc3339(),
                base_revision: before.documents.observed_revision(),
            });
        }
        for document in &mut set.documents {
            match document.kind {
                DocumentKind::StylePacks if document.id == active.id => {
                    document.value["pack"]["prompt"] = json!(desired.prompt);
                }
                DocumentKind::Preferences if document.id == "audioCueOnRecord" => {
                    document.value = json!(desired.input_preferences.audio_cue_on_record);
                }
                DocumentKind::Preferences if document.id == "cursorContextEnabled" => {
                    document.value = json!(desired.input_preferences.cursor_context_enabled);
                }
                DocumentKind::Preferences if document.id == "styleSystemPrompts" => {
                    if let Some(mode) = serde_json::to_value(active.base_mode)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                    {
                        if let Some(map) = document.value.as_object_mut() {
                            if map.contains_key(&mode) {
                                map.insert(mode, json!(desired.prompt));
                            }
                        }
                    }
                }
                DocumentKind::DeviceProfile if document.id == self.inner.device.id => {
                    document.value["preferences"]["dictationHotkey"] =
                        json!(desired.input_preferences.dictation_hotkey);
                }
                _ => {}
            }
        }
        let desired_documents = validate_sync_documents(set, before.documents.observed_revision())?;
        self.restore_scope(
            desired_documents,
            RestoreContext {
                scope,
                operation_id: uuid::Uuid::new_v4().to_string(),
                observed_revision: before.documents.observed_revision(),
                local_generation: before.generation,
                target_device: self.inner.device.clone(),
            },
        )
        .await?;
        if self.capture_private_preferences()? != desired {
            return Err(DocumentError::CaptureFailed);
        }
        Ok(())
    }
}
