use super::{InputPreferences, PrivateSyncSnapshot};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WordState {
    pub present: bool,
    pub revision: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudDocument {
    pub revision: u64,
    pub dictionary: BTreeMap<String, WordState>,
    pub prompt: String,
    pub input_preferences: InputPreferences,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FieldChoice {
    Local,
    Cloud,
}
impl CloudDocument {
    pub fn seed(snapshot: &PrivateSyncSnapshot) -> Self {
        Self {
            revision: 0,
            dictionary: snapshot
                .vocabulary
                .iter()
                .map(|word| {
                    (
                        word.clone(),
                        WordState {
                            present: true,
                            revision: 0,
                        },
                    )
                })
                .collect(),
            prompt: snapshot.prompt.clone(),
            input_preferences: snapshot.input_preferences.clone(),
        }
    }
    pub fn snapshot(&self) -> PrivateSyncSnapshot {
        PrivateSyncSnapshot {
            vocabulary: self
                .dictionary
                .iter()
                .filter(|(_, state)| state.present)
                .map(|(word, _)| word.clone())
                .collect(),
            prompt: self.prompt.clone(),
            input_preferences: self.input_preferences.clone(),
        }
    }
}
fn select<T: Clone + PartialEq>(
    field: &str,
    base: Option<&T>,
    local: &T,
    cloud: &T,
    choices: &BTreeMap<String, FieldChoice>,
    conflicts: &mut Vec<String>,
) -> T {
    if local == cloud || base.is_some_and(|value| value == local) {
        return cloud.clone();
    }
    if base.is_some_and(|value| value == cloud) {
        return local.clone();
    }
    match choices.get(field) {
        Some(FieldChoice::Local) => local.clone(),
        Some(FieldChoice::Cloud) => cloud.clone(),
        None => {
            conflicts.push(field.into());
            cloud.clone()
        }
    }
}
/// Three-way merge. A stale device's unchanged word never revives a tombstone;
/// a concurrent deletion also wins over an add made without seeing that deletion.
pub fn merge(
    base: Option<&CloudDocument>,
    local: &PrivateSyncSnapshot,
    cloud: &CloudDocument,
    choices: &BTreeMap<String, FieldChoice>,
) -> (CloudDocument, Vec<String>) {
    let mut merged = cloud.clone();
    let revision = cloud.revision.saturating_add(1);
    let mut conflicts = Vec::new();
    let local_words: std::collections::BTreeSet<_> = local.vocabulary.iter().cloned().collect();
    let mut keys = local_words.clone();
    if let Some(base) = base {
        keys.extend(base.dictionary.keys().cloned());
    }
    for word in keys {
        let local_present = local_words.contains(&word);
        let original = base.and_then(|base| base.dictionary.get(&word));
        let base_present = original.is_some_and(|state| state.present);
        let remote = cloud.dictionary.get(&word);
        let changed = if base.is_some() {
            local_present != base_present
        } else {
            local_present && remote.is_none()
        };
        if !changed {
            continue;
        }
        if local_present && remote.is_some_and(|state| !state.present) && remote != original {
            continue;
        }
        if remote.is_some_and(|state| state.present == local_present) {
            continue;
        }
        merged.dictionary.insert(
            word,
            WordState {
                present: local_present,
                revision,
            },
        );
    }
    merged.prompt = select(
        "prompt",
        base.map(|v| &v.prompt),
        &local.prompt,
        &cloud.prompt,
        choices,
        &mut conflicts,
    );
    merged.input_preferences.dictation_hotkey = select(
        "dictationHotkey",
        base.map(|v| &v.input_preferences.dictation_hotkey),
        &local.input_preferences.dictation_hotkey,
        &cloud.input_preferences.dictation_hotkey,
        choices,
        &mut conflicts,
    );
    merged.input_preferences.audio_cue_on_record = select(
        "audioCueOnRecord",
        base.map(|v| &v.input_preferences.audio_cue_on_record),
        &local.input_preferences.audio_cue_on_record,
        &cloud.input_preferences.audio_cue_on_record,
        choices,
        &mut conflicts,
    );
    merged.input_preferences.cursor_context_enabled = select(
        "cursorContextEnabled",
        base.map(|v| &v.input_preferences.cursor_context_enabled),
        &local.input_preferences.cursor_context_enabled,
        &cloud.input_preferences.cursor_context_enabled,
        choices,
        &mut conflicts,
    );
    if merged != *cloud {
        merged.revision = revision;
    }
    (merged, conflicts)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> PrivateSyncSnapshot {
        PrivateSyncSnapshot {
            vocabulary: vec!["term".into()],
            prompt: "base".into(),
            input_preferences: InputPreferences {
                dictation_hotkey: crate::shared_types::ShortcutBinding::unassigned(),
                audio_cue_on_record: true,
                cursor_context_enabled: false,
            },
        }
    }
    #[test]
    fn concurrent_dictionary_delete_and_add_preserve_tombstone_and_never_revive() {
        let base = CloudDocument::seed(&sample());
        let mut local = sample();
        local.vocabulary.clear();
        let mut remote = base.clone();
        remote.dictionary.insert(
            "remote".into(),
            WordState {
                present: true,
                revision: 1,
            },
        );
        remote.revision = 1;
        let (deleted, conflicts) = merge(Some(&base), &local, &remote, &BTreeMap::new());
        assert!(conflicts.is_empty());
        assert!(!deleted.dictionary["term"].present);
        let mut stale = sample();
        stale.vocabulary.push("other".into());
        let (merged, _) = merge(Some(&base), &stale, &deleted, &BTreeMap::new());
        assert_eq!(merged.snapshot().vocabulary, vec!["other", "remote"]);
        let (fresh, _) = merge(None, &sample(), &deleted, &BTreeMap::new());
        assert!(!fresh.dictionary["term"].present);
    }
    #[test]
    fn preferences_merge_by_field_and_prompt_conflict_requires_explicit_choice() {
        let base = CloudDocument::seed(&sample());
        let mut local = sample();
        local.input_preferences.audio_cue_on_record = false;
        local.prompt = "local".into();
        let mut cloud = base.clone();
        cloud.input_preferences.cursor_context_enabled = true;
        cloud.prompt = "cloud".into();
        let (merged, conflicts) = merge(Some(&base), &local, &cloud, &BTreeMap::new());
        assert_eq!(conflicts, vec!["prompt"]);
        assert!(!merged.input_preferences.audio_cue_on_record);
        assert!(merged.input_preferences.cursor_context_enabled);
        let (resolved, conflicts) = merge(
            Some(&base),
            &local,
            &cloud,
            &BTreeMap::from([("prompt".into(), FieldChoice::Local)]),
        );
        assert!(conflicts.is_empty());
        assert_eq!(resolved.prompt, "local");
        assert!(resolved.input_preferences.cursor_context_enabled);
    }
}
