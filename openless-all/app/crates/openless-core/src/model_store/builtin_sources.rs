//! Verified, fixed-revision alternatives for the two product-local models.
//! SenseVoice's ModelScope copy is a community mirror. Its bytes must retain
//! the original canonical package's size and SHA256, like the official Qwen copy.
use super::*;
use std::sync::OnceLock;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    model_id: String,
    modelscope_repository: String,
    modelscope_revision: String,
    files: Vec<ModelFile>,
}
fn sources() -> &'static [Source] {
    static SOURCES: OnceLock<Vec<Source>> = OnceLock::new();
    SOURCES.get_or_init(|| {
        serde_json::from_str(include_str!("../builtin-model-sources.json"))
            .expect("bundled verified model sources")
    })
}
fn source(target: &LocalAsrTarget) -> Option<&'static Source> {
    (target.runtime == LocalAsrRuntime::Generic).then(|| ())?;
    sources()
        .iter()
        .find(|source| source.model_id == target.model_id())
}
fn same_pin(file: &ModelFile, expected: &ModelFile) -> bool {
    file.path == expected.path
        && file.size_bytes == expected.size_bytes
        && expected.sha256.is_some()
        && file.sha256 == expected.sha256
}
fn modelscope_url(source: &Source, file: &ModelFile) -> String {
    format!(
        "https://modelscope.cn/models/{}/resolve/{}/{}",
        source.modelscope_repository, source.modelscope_revision, file.path
    )
}

pub(super) fn prefer_modelscope(
    target: &LocalAsrTarget,
    mut files: Vec<ModelFile>,
) -> Vec<ModelFile> {
    let Some(source) = source(target) else {
        return files;
    };
    // A future package update may invalidate this snapshot. Keep the original
    // canonical source unless every file still matches the verified package.
    if files.len() != source.files.len()
        || !files.iter().all(|file| {
            source
                .files
                .iter()
                .any(|expected| same_pin(file, expected) && file.url == expected.url)
        })
    {
        return files;
    }
    for file in &mut files {
        file.url = modelscope_url(source, file);
    }
    files
}

pub(super) fn candidates(target: &LocalAsrTarget, file: &ModelFile) -> Vec<String> {
    if let Some(source) = source(target) {
        if let Some(expected) = source
            .files
            .iter()
            .find(|expected| same_pin(file, expected))
        {
            if file.url == modelscope_url(source, expected) {
                return vec![file.url.clone(), expected.url.clone()];
            }
        }
    }
    // Explicit HF/other mirrors and arbitrary manifests keep their own source.
    vec![file.url.clone()]
}
