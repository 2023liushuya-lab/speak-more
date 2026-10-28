use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentalAsrReadyCheck {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    pub message: String,
    pub checks: Vec<String>,
}

impl ExperimentalAsrService {
    /// Explicit local setup verification. This operation does not opt in, fetch
    /// missing files, register/select a channel, or acquire an audio session.
    pub async fn check_ready(&self, model: ExperimentalAsrModel) -> ExperimentalAsrReadyCheck {
        let result = self.verify_ready(model).await;
        match result {
            Ok(checks) => ExperimentalAsrReadyCheck {
                ok: true,
                error_code: None,
                message: "模型文件与运行环境就绪。".into(),
                checks,
            },
            Err(code) => ExperimentalAsrReadyCheck {
                ok: false,
                error_code: Some(code.into()),
                message: match code {
                    "localModelBusy" => "请先结束当前录音或模型操作，再检查。",
                    "localModelIntegrityFailed" => "本地模型文件校验失败，请重新下载。",
                    "localModelRuntimeMissing" => "模型运行环境尚未就绪，请重新准备。",
                    "localModelInitializationFailed" => "本地模型加载检查失败，请重新准备。",
                    "localModelUnsupported" => "当前系统不支持此本地模型。",
                    _ => "本地模型尚未就绪，请先完成下载和准备。",
                }
                .into(),
                checks: Vec::new(),
            },
        }
    }

    async fn verify_ready(&self, model: ExperimentalAsrModel) -> Result<Vec<String>, &'static str> {
        let _configuration = self.claim_configuration().map_err(|_| "localModelBusy")?;
        let _worker = self.workers[model.index()]
            .try_lock()
            .map_err(|_| "localModelBusy")?;
        if self.runtime.unavailable_reason(model).is_some() {
            return Err("localModelUnsupported");
        }
        {
            let slots = self.slots.lock().unwrap();
            let slot = &slots[model.index()];
            if !slot.saved.enabled || slot.phase != ExperimentalAsrPhase::Ready {
                return Err("localModelNotReady");
            }
        }
        let target = model.target();
        if !self
            .store
            .is_installed(&target)
            .map_err(|_| "localModelNotReady")?
        {
            return Err("localModelNotReady");
        }
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || store.verify_pinned_target(&target))
            .await
            .map_err(|_| "localModelIntegrityFailed")?
            .map_err(|_| "localModelIntegrityFailed")?;
        let directory = self
            .store
            .runtime_model_dir(&model.target())
            .map_err(|_| "localModelNotReady")?;
        if !self.runtime.installed(model, &directory) {
            return Err("localModelRuntimeMissing");
        }
        let mut checks = vec!["pinnedFiles".into(), "runtimeFiles".into()];
        if self
            .runtime
            .check_initialization(model, directory)
            .await
            .map_err(|_| "localModelInitializationFailed")?
        {
            checks.push("runtimeInitialization".into());
        }
        Ok(checks)
    }
}
