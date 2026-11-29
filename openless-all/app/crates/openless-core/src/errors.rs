use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendErrorCode {
    InvalidArgument,
    InvalidState,
    Busy,
    Cancelled,
    PermissionDenied,
    Unsupported,
    Provider,
    Persistence,
    Platform,
    OutcomeUnknown,
    Internal,
}

#[derive(Debug, Clone, Error, Serialize, Deserialize, PartialEq, Eq)]
#[error("{message}")]
pub struct BackendError {
    pub code: BackendErrorCode,
    pub message: String,
    pub retryable: bool,
    pub details: Option<serde_json::Value>,
}

impl BackendError {
    /// Fixed, content-free diagnostics. Never return provider response bodies.
    pub fn diagnostic_reason(&self) -> &'static str {
        match self.message.as_str() {
            "整理结果格式不完整，请重试。" => "invalidDictationPlan",
            "处理超过 30 秒，已停止；请复制已有文字或重试。" | "处理超过本次时限，已停止；请重试。" => "processingDeadlineExceeded",
            "Experimental transcription timed out" => "localAsrTimeout",
            "Experimental chunk drain timed out" => "localAsrChunkDrainTimeout",
            "Experimental native task timed out" => "localAsrNativeTaskTimeout",
            "Unable to load SenseVoice" => "localAsrLoadFailed",
            "Experimental model was unloaded; enable it again" => "localAsrUnloaded",
            "Experimental model is not enabled and ready" => "localAsrNotReady",
            "SenseVoice returned no result" => "localAsrNoResult",
            "Invalid PCM length" => "invalidPcmLength",
            "未收到有效音频，请检查麦克风输入设备后重试" => "noValidAudio",
            "未开始录音：请先在系统设置中允许 Speak More 的辅助功能权限。" => "accessibilityDenied",
            "未开始录音：当前处于安全输入状态，请在普通输入框中重试。" => "secureInputActive",
            "未开始录音：密码输入框不支持语音回填。" => "secureTextField",
            "未开始录音：当前应用受隐私保护，请切换到普通输入框。" => "blockedApp",
            "未开始录音：请先点击可编辑的输入框，再按快捷键。" => "dictationTargetUnavailable",
            "未开始录音：暂时无法获取当前应用的输入框信息，请稍后重试。" => "dictationCaptureFocusQueryFailed",
            "未开始录音：原输入位置在启动期间发生变化，请重新点击输入框后再试。" => "dictationTargetChanged",
            msg if msg == crate::tencent_account::TIMED_OUT => "tencentAccountTimeout",
            msg if msg == crate::tencent_account::NETWORK => "tencentAccountNetworkFailed",
            msg if msg == crate::tencent_account::AUTH
                || msg == crate::tencent_account::HTTP_AUTH
                || msg == crate::tencent_account::PERMISSION =>
            {
                "tencentAccountAuthFailed"
            }
            msg if msg == crate::tencent_account::INVALID
                || msg == crate::tencent_account::HTTP_FAILED
                || msg == crate::tencent_account::FAILED =>
            {
                "tencentAccountLookupFailed"
            }
            "连接腾讯云语音识别超时，请检查网络后重试。" => "tencentAsrConnectTimeout",
            "腾讯云语音识别握手超时，请检查网络后重试。" => "tencentAsrHandshakeTimeout",
            "无法连接腾讯云语音识别，请检查网络后重试。" => "tencentAsrConnectionFailed",
            "等待腾讯云语音识别最终结果超时，请重试。" => "tencentAsrFinalTimeout",
            "腾讯云语音识别未返回最终结果，请重试。" => "tencentAsrNoFinalResult",
            "腾讯云语音识别鉴权失败（4002），请检查 SecretId 和 SecretKey 是否匹配。"
            | "腾讯云语音识别尚未开通（4003），请在密钥所属账号开通语音识别服务。"
            | "腾讯云语音识别额度不足（4004），请检查可用额度及后付费服务是否已开通。"
            | "腾讯云账号已欠费（4005），请结清欠费后重试。" => "tencentAsrAuthOrQuotaFailed",
            "腾讯云语音识别请求过于频繁，请稍后重试。" => "tencentAsrRateLimited",
            "腾讯云语音识别服务暂不可用，请稍后重试。" => "tencentAsrServiceUnavailable",
            _ => match self.code {
                BackendErrorCode::InvalidArgument => "InvalidArgument",
                BackendErrorCode::InvalidState => "InvalidState",
                BackendErrorCode::Busy => "Busy",
                BackendErrorCode::Cancelled => "Cancelled",
                BackendErrorCode::PermissionDenied => "PermissionDenied",
                BackendErrorCode::Unsupported => "Unsupported",
                BackendErrorCode::Provider => "Provider",
                BackendErrorCode::Persistence => "Persistence",
                BackendErrorCode::Platform => "Platform",
                BackendErrorCode::OutcomeUnknown => "OutcomeUnknown",
                BackendErrorCode::Internal => "Internal",
            },
        }
    }

    pub fn new(code: BackendErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retryable: false,
            details: None,
        }
    }

    pub fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    pub fn target_unavailable(mut self) -> Self {
        self.details = Some(serde_json::json!({"target_unavailable": true}));
        self
    }

    pub fn is_target_unavailable(&self) -> bool {
        self.details
            .as_ref()
            .and_then(|details| details.get("target_unavailable"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }

    /// Startup was rejected before the recorder/recognizer ran. Hosts may show
    /// the failure without creating a completed-recording history row.
    pub fn recording_not_started(mut self) -> Self {
        let mut details = self.details.take().and_then(|value| value.as_object().cloned()).unwrap_or_default();
        details.insert("recording_not_started".into(), serde_json::Value::Bool(true));
        self.details = Some(serde_json::Value::Object(details));
        self
    }

    pub fn is_recording_not_started(&self) -> bool {
        self.details.as_ref()
            .and_then(|details| details.get("recording_not_started"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_are_stable_and_errors_do_not_invent_secret_fields() {
        let value = serde_json::to_value(
            BackendError::new(BackendErrorCode::PermissionDenied, "permission required")
                .retryable(false),
        )
        .unwrap();
        assert_eq!(value["code"], "permission_denied");
        assert_eq!(value["retryable"], false);
        assert!(value.get("token").is_none());
        assert!(value.get("authorization").is_none());
        assert!(value.get("pin").is_none());
    }

    #[test]
    fn tencent_failures_map_to_distinct_diagnostic_reasons() {
        for (message, expected) in [
            (crate::tencent_account::TIMED_OUT, "tencentAccountTimeout"),
            (crate::tencent_account::NETWORK, "tencentAccountNetworkFailed"),
            (crate::tencent_account::AUTH, "tencentAccountAuthFailed"),
            (crate::tencent_account::FAILED, "tencentAccountLookupFailed"),
            ("连接腾讯云语音识别超时，请检查网络后重试。", "tencentAsrConnectTimeout"),
            ("腾讯云语音识别握手超时，请检查网络后重试。", "tencentAsrHandshakeTimeout"),
            ("无法连接腾讯云语音识别，请检查网络后重试。", "tencentAsrConnectionFailed"),
            ("等待腾讯云语音识别最终结果超时，请重试。", "tencentAsrFinalTimeout"),
            ("腾讯云语音识别未返回最终结果，请重试。", "tencentAsrNoFinalResult"),
            ("腾讯云语音识别鉴权失败（4002），请检查 SecretId 和 SecretKey 是否匹配。", "tencentAsrAuthOrQuotaFailed"),
            ("腾讯云语音识别请求过于频繁，请稍后重试。", "tencentAsrRateLimited"),
            ("腾讯云语音识别服务暂不可用，请稍后重试。", "tencentAsrServiceUnavailable"),
        ] {
            let error = BackendError::new(BackendErrorCode::Provider, message);
            assert_eq!(error.diagnostic_reason(), expected);
        }
    }
}
