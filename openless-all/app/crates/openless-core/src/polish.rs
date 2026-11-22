#![cfg_attr(target_os = "linux", allow(dead_code, unused_variables))]
#![allow(clippy::too_many_arguments)]
//! Channel-level text protocol clients and polish prompts.
//!
//! Prompts live in the `prompts` module: sectioned structure (role / task / common
//! rules / output / example headings), one 1-shot example per mode. Rewrite background
//! in issue #47.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use thiserror::Error;

use crate::llm_protocol::{LlmProtocolConfig, LlmRequestFormat, StreamEvent, TextEventStream};
use crate::shared_types::{ChineseScriptPreference, OutputLanguagePreference, QaChatMessage};
use crate::types::PolishMode;

pub use crate::output_cleaning::*;
pub use crate::prompt_compose::*;

const DEFAULT_TEMPERATURE: f32 = 0.3;
const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 30;

const BODY_PREVIEW_LIMIT: usize = 200;
pub const CODEX_OAUTH_PROVIDER_ID: &str = "codex_oauth";
pub const CODEX_DEFAULT_BASE_URL: &str = "https://chatgpt.com/backend-api";
// gpt-5.3-codex-spark must not be the default: with Codex OAuth on a ChatGPT account
// the backend rejects it with 400 ("model is not supported when using Codex with a
// ChatGPT account"), so every polish fails and falls back to the raw text. gpt-5.5
// is verified to work on this channel.
pub const CODEX_DEFAULT_MODEL: &str = "gpt-5.5";
const CODEX_MIN_TOKEN_TTL_SECS: u64 = 60;
/// Max gap between chunks after the first token. Once a stream emits text, chunk gaps
/// are milliseconds long; a silence this long means the stream is truly stuck (server
/// hung / connection broken without FIN), not still generating. Input-length
/// independent, hence a constant.
const POLISH_STREAM_IDLE_TIMEOUT_SECS: u64 = 20;
/// Connection hard cap for the polish client. Carries no business semantics (business
/// timeouts live at call sites); it only guards against leaks where the server neither
/// responds nor disconnects. Far larger than any reasonable polish duration.
const POLISH_CLIENT_HARD_CAP_SECS: u64 = 900;

/// Dynamic budget for waiting on the first body character in the polish path.
///
/// A fixed 30s breaks reasoning models such as stepfun step-3.x-flash: they run a long
/// thinking phase before emitting body text, and thinking time grows with input length
/// (a 7-minute recording, 1758 chars, measured 43-75s to first token), so a short
/// timeout cuts a healthy stream and returns the unpolished transcript.
///
/// Formula matches the ASR-side dynamic timeouts (`max(30, slope * amount + margin)`,
/// see the `coordinator::whisper_transcribe_timeout` family):
/// `max(30, ceil(chars * 0.05) + 30)`. Slope from measurement: 1758 chars gets 118s,
/// covering the worst observed 75s with margin; short inputs stay on the 30s floor.
pub(crate) fn polish_first_token_timeout_secs(input_chars: usize) -> Duration {
    let secs = ((input_chars as f64 * 0.05).ceil() as u64)
        .saturating_add(30)
        .max(DEFAULT_REQUEST_TIMEOUT_SECS);
    Duration::from_secs(secs)
}

/// The two criteria for streaming polish, replacing the old single whole-request 30s
/// timeout. One whole-request timeout cannot distinguish "the model is still producing,
/// the text is just long" from "the server is stuck", so:
/// - `first_token` caps how long the user stares at an empty screen (reasoning-model
///   thinking falls inside this window);
/// - `idle` caps how long a stall during text output counts as dead.
///
/// There is no separate total limit: a long transcript should finish as long as text
/// keeps flowing.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StreamingTimeouts {
    pub first_token: Duration,
    pub idle: Duration,
}

impl StreamingTimeouts {
    /// First-token budget scales with input length; idle budget is the constant.
    pub(crate) fn for_input(input_chars: usize) -> Self {
        Self {
            first_token: polish_first_token_timeout_secs(input_chars),
            idle: Duration::from_secs(POLISH_STREAM_IDLE_TIMEOUT_SECS),
        }
    }
}

/// Total budget for one polish call = first-token budget + budget to finish the body.
///
/// The output stage gets its own `max(30, ceil(chars * 0.03) + 20)`: a smaller slope
/// than first-token because body length measures about 60% of input and streams
/// continuously instead of waiting through a thinking phase. The non-streaming
/// (re-polish) path only has this total budget available — it never sees the "first
/// token" signal.
pub(crate) fn polish_total_timeout_secs(input_chars: usize) -> Duration {
    let generation_secs = ((input_chars as f64 * 0.03).ceil() as u64)
        .saturating_add(20)
        .max(DEFAULT_REQUEST_TIMEOUT_SECS);
    polish_first_token_timeout_secs(input_chars) + Duration::from_secs(generation_secs)
}

#[derive(Clone, Debug)]
pub struct OpenAICompatibleConfig {
    pub protocol: LlmProtocolConfig,
    pub provider_id: String,
    pub display_name: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub extra_headers: HashMap<String, String>,
    pub temperature: Option<f32>,
    pub request_timeout_secs: u64,
    /// true = enable reasoning/thinking on OpenAI-compatible providers that support it;
    /// false = disable or lower thinking via provider-specific official params. No model
    /// allowlist checks, but the official OpenAI channel skips ordinary chat models known
    /// not to support reasoning_effort.
    pub thinking_enabled: bool,
}

impl OpenAICompatibleConfig {
    pub fn new(
        provider_id: impl Into<String>,
        display_name: impl Into<String>,
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        let provider_id = provider_id.into();
        let temperature = openai_compatible_temperature_for_provider(&provider_id, None);

        Self {
            protocol: LlmProtocolConfig {
                format: LlmRequestFormat::default_for(&provider_id),
                ..Default::default()
            },
            provider_id,
            display_name: display_name.into(),
            base_url: base_url.into(),
            api_key: api_key.into(),
            model: model.into(),
            extra_headers: HashMap::new(),
            temperature,
            request_timeout_secs: DEFAULT_REQUEST_TIMEOUT_SECS,
            thinking_enabled: false,
        }
    }

    pub fn with_thinking_enabled(mut self, enabled: bool) -> Self {
        self.thinking_enabled = enabled;
        self
    }

    pub fn with_protocol(mut self, protocol: LlmProtocolConfig) -> Self {
        self.protocol = protocol;
        self
    }

    pub fn with_extra_headers(mut self, extra_headers: HashMap<String, String>) -> Self {
        self.extra_headers = extra_headers;
        self
    }

    pub fn with_temperature(mut self, temperature: Option<f32>) -> Self {
        self.temperature = temperature;
        self
    }
}

pub fn openai_compatible_temperature_for_provider(
    provider_id: &str,
    custom_temperature: Option<f32>,
) -> Option<f32> {
    if provider_id == "custom" || !is_builtin_llm_provider(provider_id) {
        custom_temperature
    } else {
        Some(DEFAULT_TEMPERATURE)
    }
}

/// Preserve the configured f32's shortest decimal representation on the wire.
/// Widening directly into a JSON Value sends 0.30000001192092896 for 0.3;
/// non-finite values retain serde_json's null representation.
pub(crate) fn temperature_json(temperature: f32) -> Value {
    serde_json::from_str::<f64>(&temperature.to_string()).map_or(Value::Null, |value| json!(value))
}

fn is_builtin_llm_provider(provider_id: &str) -> bool {
    matches!(
        provider_id,
        "ark"
            | "deepseek"
            | "siliconflow"
            | "atlascloud"
            | "openai"
            | "gemini"
            | "codex_oauth"
            | "mimo"
            | "cometapi"
            | "openrouterFree"
            | "requesty"
            | "api-route"
            | "orcarouter"
            | "alibabaCoding"
            | "codingPlanX"
            | "minimax"
            | "stepfun"
            | "opencode"
            | "tencentTokenHub"
    )
}

#[derive(Debug, Error)]
pub enum LLMError {
    #[error("{0}")]
    Siwc(crate::siwc::SiwcError),
    #[error("missing credentials")]
    MissingCredentials,
    #[error("network error: {0}")]
    Network(String),
    #[error("timeout")]
    Timeout,
    #[error("invalid response: status {status}, body: {body}")]
    InvalidResponse { status: u16, body: String },
    #[error("parse error: {0}")]
    ParseError(String),
    #[error("codex oauth credentials unavailable: {0}")]
    CodexAuth(String),
}

pub(crate) fn llm_error_from_reqwest(error: reqwest::Error) -> LLMError {
    if error.is_timeout() {
        LLMError::Timeout
    } else {
        LLMError::Network(crate::net::request_error_kind(&error).to_string())
    }
}

pub enum ActiveLLMProvider {
    OpenAI(OpenAICompatibleLLMProvider),
    Codex(CodexOAuthLLMProvider),
}

/// Build-time snapshot of one LLM call (provider id + normalized model id). The polish
/// path fills it once the provider is built successfully and the real call is about to
/// start; preflight failures such as missing credentials leave it empty, and callers
/// use that to decide whether to record llm_* / polish_ms into history — avoiding fake
/// "model recorded without a call" data (PR #826 review).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmCallLabel {
    pub provider: String,
    pub model: String,
}

impl ActiveLLMProvider {
    /// Build-time snapshot: reads provider/model from the already-built config (Codex's
    /// model is already normalized by normalize_codex_model) instead of re-reading
    /// global settings afterwards.
    pub fn call_label(&self) -> LlmCallLabel {
        match self {
            Self::OpenAI(p) => LlmCallLabel {
                provider: p.config.provider_id.clone(),
                model: p.config.model.clone(),
            },
            Self::Codex(p) => LlmCallLabel {
                provider: CODEX_OAUTH_PROVIDER_ID.to_string(),
                model: p.config.model.clone(),
            },
        }
    }

    /// Channel formats use their protocol decoder; Codex uses its dedicated
    /// Responses transport. Gemini is routed separately by cloud_providers.
    pub fn supports_streaming_polish(&self) -> bool {
        matches!(self, Self::OpenAI(_) | Self::Codex(_))
    }

    pub async fn polish_streaming<F, C>(
        &self,
        raw_text: &str,
        mode: PolishMode,
        hotwords: &[String],
        style_system_prompt: &str,
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
        cursor_context: Option<&str>,
        prior_turns: &[(String, String)],
        edit_plan_input: bool,
        on_delta: F,
        should_cancel: C,
    ) -> Result<String, LLMError>
    where
        F: Fn(&str) + Send + Sync,
        C: Fn() -> bool + Send + Sync,
    {
        match self {
            Self::OpenAI(provider) => {
                provider
                    .polish_streaming(
                        raw_text,
                        mode,
                        hotwords,
                        style_system_prompt,
                        working_languages,
                        chinese_script_preference,
                        output_language_preference,
                        front_app,
                        cursor_context,
                        prior_turns,
                        edit_plan_input,
                        on_delta,
                        should_cancel,
                    )
                    .await
            }
            Self::Codex(provider) => {
                provider
                    .polish_streaming(
                        raw_text,
                        mode,
                        hotwords,
                        style_system_prompt,
                        working_languages,
                        chinese_script_preference,
                        output_language_preference,
                        front_app,
                        cursor_context,
                        prior_turns,
                        edit_plan_input,
                        on_delta,
                        should_cancel,
                    )
                    .await
            }
        }
    }

    pub async fn polish(
        &self,
        raw_text: &str,
        mode: PolishMode,
        hotwords: &[String],
        style_system_prompt: &str,
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
        cursor_context: Option<&str>,
        prior_turns: &[(String, String)],
        edit_plan_input: bool,
    ) -> Result<String, LLMError> {
        match self {
            Self::OpenAI(provider) => {
                provider
                    .polish(
                        raw_text,
                        mode,
                        hotwords,
                        style_system_prompt,
                        working_languages,
                        chinese_script_preference,
                        output_language_preference,
                        front_app,
                        cursor_context,
                        prior_turns,
                        edit_plan_input,
                    )
                    .await
            }
            Self::Codex(provider) => {
                provider
                    .polish(
                        raw_text,
                        mode,
                        hotwords,
                        style_system_prompt,
                        working_languages,
                        chinese_script_preference,
                        output_language_preference,
                        front_app,
                        cursor_context,
                        prior_turns,
                        edit_plan_input,
                    )
                    .await
            }
        }
    }

    pub async fn translate_to(
        &self,
        raw_text: &str,
        target_language: &str,
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
    ) -> Result<String, LLMError> {
        match self {
            Self::OpenAI(provider) => {
                provider
                    .translate_to(
                        raw_text,
                        target_language,
                        working_languages,
                        chinese_script_preference,
                        output_language_preference,
                        front_app,
                    )
                    .await
            }
            Self::Codex(provider) => {
                provider
                    .translate_to(
                        raw_text,
                        target_language,
                        working_languages,
                        chinese_script_preference,
                        output_language_preference,
                        front_app,
                    )
                    .await
            }
        }
    }

    pub async fn translate_to_streaming<F, C>(
        &self,
        raw_text: &str,
        target_language: &str,
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
        on_delta: F,
        should_cancel: C,
    ) -> Result<String, LLMError>
    where
        F: Fn(&str) + Send + Sync,
        C: Fn() -> bool + Send + Sync,
    {
        match self {
            Self::OpenAI(provider) => {
                provider
                    .translate_to_streaming(
                        raw_text,
                        target_language,
                        working_languages,
                        chinese_script_preference,
                        output_language_preference,
                        front_app,
                        on_delta,
                        should_cancel,
                    )
                    .await
            }
            Self::Codex(provider) => {
                provider
                    .translate_to_streaming(
                        raw_text,
                        target_language,
                        working_languages,
                        chinese_script_preference,
                        output_language_preference,
                        front_app,
                        on_delta,
                        should_cancel,
                    )
                    .await
            }
        }
    }

    pub async fn answer_chat_streaming<F, C>(
        &self,
        messages: &[QaChatMessage],
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
        on_delta: F,
        should_cancel: C,
    ) -> Result<String, LLMError>
    where
        F: Fn(&str) + Send + Sync,
        C: Fn() -> bool + Send + Sync,
    {
        match self {
            Self::OpenAI(provider) => {
                provider
                    .answer_chat_streaming(
                        messages,
                        working_languages,
                        chinese_script_preference,
                        output_language_preference,
                        front_app,
                        on_delta,
                        should_cancel,
                    )
                    .await
            }
            Self::Codex(provider) => {
                provider
                    .answer_chat_streaming(
                        messages,
                        working_languages,
                        chinese_script_preference,
                        output_language_preference,
                        front_app,
                        on_delta,
                        should_cancel,
                    )
                    .await
            }
        }
    }
}

pub struct OpenAICompatibleLLMProvider {
    config: OpenAICompatibleConfig,
    siwc_access: Option<std::sync::Arc<crate::siwc::SiwcAccess>>,
    dictation_session_id: Option<crate::types::SessionId>,
    /// Polish-dedicated client: no input-length-dependent whole-request timeout, only a
    /// connection-leak hard cap. The real criteria live at call sites (streaming two
    /// criteria / non-streaming total budget).
    ///
    /// The `client` timeout must not be made dynamic: `cached_client` keys on timeout, so
    /// a per-utterance value would build a new client each time and invalidate the whole
    /// connection pool — a fresh TLS handshake on every polish, exactly the cost that
    /// cache exists to avoid. A constant cap keeps the cache key single.
    polish_client: reqwest::Client,
}

impl OpenAICompatibleLLMProvider {
    pub fn new(config: OpenAICompatibleConfig) -> Self {
        // Reuse a cached client (keyed by timeout + proxy-bypass) so the connection
        // pool survives across utterances instead of paying a fresh TLS handshake
        // every polish. Falls back to a default client if the builder somehow fails
        // so we still surface a useful error at request time.
        let no_proxy =
            crate::net::should_bypass_proxy(&config.base_url, crate::net::use_system_proxy());
        let polish_base_url = config.base_url.clone();
        let polish_client =
            crate::net::cached_client((POLISH_CLIENT_HARD_CAP_SECS, no_proxy), || {
                http_client_builder(&polish_base_url, POLISH_CLIENT_HARD_CAP_SECS)
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new())
            });
        Self {
            config,
            dictation_session_id: None,
            siwc_access: None,
            polish_client,
        }
    }

    pub(crate) fn with_siwc_access(mut self, access: crate::siwc::SiwcAccess) -> Self {
        self.siwc_access = Some(std::sync::Arc::new(access));
        self
    }

    pub(crate) fn set_dictation_session(&mut self, session_id: crate::types::SessionId) {
        self.dictation_session_id = Some(session_id);
    }

    pub async fn polish(
        &self,
        raw_text: &str,
        mode: PolishMode,
        hotwords: &[String],
        style_system_prompt: &str,
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
        cursor_context: Option<&str>,
        prior_turns: &[(String, String)],
        edit_plan_input: bool,
    ) -> Result<String, LLMError> {
        let (system_prompt, user_prompt) = crate::prompt_compose::compose_polish_prompts_for_input(
            raw_text,
            mode,
            hotwords,
            style_system_prompt,
            working_languages,
            chinese_script_preference,
            output_language_preference,
            front_app,
            cursor_context,
            !prior_turns.is_empty(),
            edit_plan_input,
        );
        log::info!(
            "[style-pack] llm polish assembled provider={} model={} mode={:?} base_prompt_chars={} effective_prompt_chars={} hotwords={} front_app={} prior_turns={}",
            self.config.provider_id,
            self.config.model,
            mode,
            style_system_prompt.chars().count(),
            system_prompt.chars().count(),
            hotwords.len(),
            front_app.is_some(),
            prior_turns.len()
        );
        // Budget scales with input length: with a fixed 30s, a 7-minute recording
        // (1758 chars) hit the same wall on 3 consecutive manual re-polishes even
        // though the model was producing normally each time.
        let budget = polish_total_timeout_secs(raw_text.chars().count());
        if prior_turns.is_empty() {
            self.chat_completion(&system_prompt, &user_prompt, budget)
                .await
        } else {
            self.chat_completion_with_polish_history(
                &system_prompt,
                prior_turns,
                &user_prompt,
                budget,
            )
            .await
        }
    }

    /// Streaming variant of the polish path. Prompts come from exactly the same source
    /// as `polish()`, sharing `compose_polish_prompts` and
    /// `build_polish_history_messages`; only the body sets `stream: true`, feeding SSE
    /// frames to `on_delta`. Returns the assembled full string so the caller can write
    /// history / record hotword hits.
    ///
    /// `should_cancel` lets the caller break the SSE read loop immediately on user
    /// cancel, avoiding wasted LLM quota.
    pub async fn polish_streaming<F, C>(
        &self,
        raw_text: &str,
        mode: PolishMode,
        hotwords: &[String],
        style_system_prompt: &str,
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
        cursor_context: Option<&str>,
        prior_turns: &[(String, String)],
        edit_plan_input: bool,
        on_delta: F,
        should_cancel: C,
    ) -> Result<String, LLMError>
    where
        F: Fn(&str) + Send + Sync,
        C: Fn() -> bool + Send + Sync,
    {
        let (system_prompt, user_prompt) = crate::prompt_compose::compose_polish_prompts_for_input(
            raw_text,
            mode,
            hotwords,
            style_system_prompt,
            working_languages,
            chinese_script_preference,
            output_language_preference,
            front_app,
            cursor_context,
            !prior_turns.is_empty(),
            edit_plan_input,
        );
        let messages = build_polish_history_messages(&system_prompt, prior_turns, &user_prompt);
        log::info!(
            "[llm] polish_streaming provider={} model={} prior_turns={} raw_chars={} raw_hash={}",
            self.config.provider_id,
            self.config.model,
            prior_turns.len(),
            raw_text.chars().count(),
            privacy_text_hash(raw_text)
        );
        self.chat_completion_messages_streaming(
            messages,
            StreamingTimeouts::for_input(raw_text.chars().count()),
            on_delta,
            should_cancel,
        )
        .await
    }

    /// Multi-turn selection Q&A, streamed. `messages` holds the conversation history
    /// (alternating user/assistant); the last entry must be the new user question. If
    /// the first user message carries a selection, the caller must inject the selection
    /// text into that content. `on_delta` fires on every SSE chunk; returns the
    /// assembled full string (for writing into the messages history). See issue #118 v2.
    pub async fn answer_chat_streaming<F, C>(
        &self,
        messages: &[QaChatMessage],
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
        on_delta: F,
        should_cancel: C,
    ) -> Result<String, LLMError>
    where
        F: Fn(&str) + Send + Sync,
        C: Fn() -> bool + Send + Sync,
    {
        let system_prompt = compose_qa_system_prompt(
            working_languages,
            chinese_script_preference,
            output_language_preference,
            front_app,
        );
        self.chat_completion_history_streaming(&system_prompt, messages, on_delta, should_cancel)
            .await
    }

    /// Translates the transcript into `target_language` (a native name the frontend
    /// picks from the built-in language list). `working_languages` and `front_app` are
    /// injected into the header as premises. See issues #4 and #116.
    pub async fn translate_to(
        &self,
        raw_text: &str,
        target_language: &str,
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        _output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
    ) -> Result<String, LLMError> {
        let (system_prompt, user_prompt) = compose_translate_prompts(
            raw_text,
            target_language,
            working_languages,
            chinese_script_preference,
            front_app,
        );
        // Non-streaming callers retain the configured total request budget.
        self.chat_completion(
            &system_prompt,
            &user_prompt,
            Duration::from_secs(self.config.request_timeout_secs),
        )
        .await
    }

    pub async fn translate_to_streaming<F, C>(
        &self,
        raw_text: &str,
        target_language: &str,
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        _output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
        on_delta: F,
        should_cancel: C,
    ) -> Result<String, LLMError>
    where
        F: Fn(&str) + Send + Sync,
        C: Fn() -> bool + Send + Sync,
    {
        let (system_prompt, user_prompt) = compose_translate_prompts(
            raw_text,
            target_language,
            working_languages,
            chinese_script_preference,
            front_app,
        );
        self.chat_completion_messages_streaming(
            build_polish_history_messages(&system_prompt, &[], &user_prompt),
            StreamingTimeouts::for_input(raw_text.chars().count()),
            on_delta,
            should_cancel,
        )
        .await
    }

    /// Conversation-aware polish path. `prior_turns` is a newest-first sequence of
    /// `(raw_transcript, polished_text)`; reversed to chronological order here, then
    /// expanded into OpenAI chat completions `user` / `assistant` messages with the
    /// current user prompt last. The LLM treats prior assistant outputs as things it
    /// already said and does not repeat them; together with the explicit system-prompt
    /// instruction (prompts::polish_context_instruction) the prior text serves only as
    /// semantic context, never as content to repeat.
    async fn chat_completion_with_polish_history(
        &self,
        system_prompt: &str,
        prior_turns: &[(String, String)],
        user_prompt: &str,
        budget: Duration,
    ) -> Result<String, LLMError> {
        let url = self.config.protocol.format.url(&self.config.base_url)?;
        let messages = build_polish_history_messages(system_prompt, prior_turns, user_prompt);
        let body = self.chat_body(false, messages);

        log::info!(
            "[llm] POST {} provider={} model={} prior_turns={}",
            crate::net::sanitized_url_for_logs(&url),
            self.config.provider_id,
            self.config.model,
            prior_turns.len()
        );

        // Reuses send_and_extract so chat_completion and this function share the
        // HTTP / parsing path.
        self.send_chat_request(&url, &body, budget).await
    }

    async fn chat_completion(
        &self,
        system_prompt: &str,
        user_prompt: &str,
        budget: Duration,
    ) -> Result<String, LLMError> {
        let url = self.config.protocol.format.url(&self.config.base_url)?;
        let body = self.chat_body(
            false,
            vec![
                json!({ "role": "system", "content": system_prompt }),
                json!({ "role": "user", "content": user_prompt }),
            ],
        );

        log::info!(
            "[llm] POST {} provider={} model={}",
            crate::net::sanitized_url_for_logs(&url),
            self.config.provider_id,
            self.config.model
        );

        self.send_chat_request(&url, &body, budget).await
    }

    fn chat_body(&self, stream: bool, messages: Vec<Value>) -> Value {
        if self.config.protocol.format != LlmRequestFormat::ChatCompletions {
            return crate::llm_protocol::request_body(&self.config, stream, messages);
        }
        let mut body = json!({
            "model": self.config.model,
            "stream": stream,
            "messages": messages,
        });
        if let Some(temperature) = self.config.temperature {
            // OpenAI 官方 gpt-5 / gpt-6 系列在 Chat Completions 只接受默认 temperature=1，
            // 传 0.3 会被 400 拒绝（issue #857 / #1101）。官方渠道的这些模型不下发该字段，
            // 让服务端用默认值；其余模型保持原行为。
            if !(self.config.provider_id.trim() == "openai"
                && openai_model_omits_custom_temperature(&self.config.model))
            {
                body["temperature"] = temperature_json(temperature);
            }
        }
        apply_openai_compatible_thinking_control(
            &mut body,
            &self.config.provider_id,
            &self.config.base_url,
            &self.config.model,
            self.config.thinking_enabled,
        );
        self.config
            .protocol
            .apply_service_tier(&self.config.provider_id, &mut body);
        body
    }

    /// Shared HTTP send + body parsing. chat_completion / chat_completion_with_polish_history
    /// both call here after building their body, avoiding a 30-line send/parse duplication.
    /// `budget` is the total budget for this call, chosen by the caller: polish scales
    /// with input length (`polish_total_timeout_secs`), translation and other paths use
    /// the configured fixed value. The client itself only carries a connection-leak hard
    /// cap; business criteria live here.
    async fn send_chat_request(
        &self,
        url: &str,
        body: &serde_json::Value,
        budget: Duration,
    ) -> Result<String, LLMError> {
        if let Some(access) = &self.siwc_access {
            return tokio::time::timeout(
                budget,
                access.infer(
                    body,
                    StreamingTimeouts {
                        first_token: budget,
                        idle: budget,
                    },
                    |_| {},
                    || false,
                ),
            )
            .await
            .map_err(|_| LLMError::Timeout)?
            .map(|text| clean_polish_output(&text));
        }
        let request_id = uuid::Uuid::new_v4();
        log::info!(
            "[llm] request_id={} session_id={} stream=false",
            request_id,
            self.dictation_session_id
                .map_or_else(|| "none".to_string(), |id| id.to_string()),
        );
        match tokio::time::timeout(budget, self.send_chat_request_inner(url, body, request_id))
            .await
        {
            Ok(result) => result,
            Err(_) => {
                log::error!("[llm] request_id={} timed out after {budget:?}", request_id);
                Err(LLMError::Timeout)
            }
        }
    }

    async fn send_chat_request_inner(
        &self,
        url: &str,
        body: &serde_json::Value,
        request_id: uuid::Uuid,
    ) -> Result<String, LLMError> {
        self.config
            .protocol
            .validate()
            .and_then(|_| {
                self.config
                    .protocol
                    .validate_headers(&self.config.extra_headers)
            })
            .map_err(|error| LLMError::ParseError(error.message))?;
        let request = self
            .authorize(self.polish_client.post(url))
            .header("Content-Type", "application/json")
            .json(body);

        let response = send_with_transient_retry(request).await?;

        let status = response.status();
        let body_text = response.text().await.map_err(llm_error_from_reqwest)?;

        let preview_end = BODY_PREVIEW_LIMIT.min(body_text.len());
        let preview = safe_str_slice(&body_text, preview_end);
        log::info!(
            "[llm] request_id={} HTTP {} response_bytes={}",
            request_id,
            status.as_u16(),
            body_text.len()
        );

        if !status.is_success() {
            return Err(LLMError::InvalidResponse {
                status: status.as_u16(),
                body: preview.to_string(),
            });
        }

        let extracted =
            crate::llm_protocol::extract_text_raw(self.config.protocol.format, &body_text)?;
        let cleaned = clean_polish_output(&extracted);
        log::info!(
            "[llm] request_id={} response provider={} model={} protocol={:?} extracted_chars={} extracted_hash={} cleaned_chars={} cleaned_hash={} extracted_near_duplicates={} cleaned_near_duplicates={}",
            request_id,
            self.config.provider_id,
            self.config.model,
            self.config.protocol.format,
            extracted.chars().count(),
            privacy_text_hash(&extracted),
            cleaned.chars().count(),
            privacy_text_hash(&cleaned),
            find_adjacent_near_duplicates(&extracted).len(),
            find_adjacent_near_duplicates(&cleaned).len(),
        );
        Ok(cleaned)
    }

    /// QA shares protocol decoding with polish, but QA keeps the configured
    /// whole-request budget.
    async fn chat_completion_history_streaming<F, C>(
        &self,
        system_prompt: &str,
        history: &[QaChatMessage],
        on_delta: F,
        should_cancel: C,
    ) -> Result<String, LLMError>
    where
        F: Fn(&str) + Send + Sync,
        C: Fn() -> bool + Send + Sync,
    {
        let mut messages = vec![json!({ "role": "system", "content": system_prompt })];
        for message in history {
            messages.push(json!({ "role": message.role, "content": message.content }));
        }
        let budget = Duration::from_secs(self.config.request_timeout_secs);
        tokio::time::timeout(
            budget,
            self.chat_completion_messages_streaming(
                messages,
                StreamingTimeouts {
                    first_token: budget,
                    idle: budget,
                },
                on_delta,
                should_cancel,
            ),
        )
        .await
        .map_err(|_| LLMError::Timeout)?
    }

    async fn chat_completion_messages_streaming<F, C>(
        &self,
        messages: Vec<Value>,
        timeouts: StreamingTimeouts,
        on_delta: F,
        should_cancel: C,
    ) -> Result<String, LLMError>
    where
        F: Fn(&str) + Send + Sync,
        C: Fn() -> bool + Send + Sync,
    {
        if let Some(access) = &self.siwc_access {
            return access
                .infer(
                    &self.chat_body(true, messages),
                    timeouts,
                    on_delta,
                    should_cancel,
                )
                .await;
        }
        if should_cancel() {
            return Err(LLMError::Network("cancelled".into()));
        }
        self.config
            .protocol
            .validate()
            .and_then(|_| {
                self.config
                    .protocol
                    .validate_headers(&self.config.extra_headers)
            })
            .map_err(|error| LLMError::ParseError(error.message))?;
        let url = self.config.protocol.format.url(&self.config.base_url)?;
        let request_id = uuid::Uuid::new_v4();
        let body = self.chat_body(true, messages);
        log::info!(
            "[llm] POST {} request_id={} session_id={} provider={} model={} format={:?} stream=true",
            crate::net::sanitized_url_for_logs(&url),
            request_id,
            self.dictation_session_id.map_or_else(|| "none".to_string(), |id| id.to_string()),
            self.config.provider_id,
            self.config.model,
            self.config.protocol.format
        );
        let request = self
            .authorize(self.polish_client.post(&url))
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream")
            .json(&body);
        let started = std::time::Instant::now();
        // Cancellation must wake a request waiting on network data, not merely be
        // checked between chunks.
        let cancellation = async {
            while !should_cancel() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        };
        tokio::pin!(cancellation);
        let mut response = tokio::select! {
            _ = &mut cancellation => return Err(LLMError::Network("cancelled".into())),
            result = tokio::time::timeout(timeouts.first_token, send_with_transient_retry(request)) => {
                result.map_err(|_| LLMError::Timeout)??
            }
        };
        let status = response.status();
        if !status.is_success() {
            let body_text = tokio::select! {
                _ = &mut cancellation => return Err(LLMError::Network("cancelled".into())),
                result = tokio::time::timeout(timeouts.first_token.saturating_sub(started.elapsed()), response.text()) => {
                    result.map_err(|_| LLMError::Timeout)?.map_err(llm_error_from_reqwest)?
                }
            };
            return Err(LLMError::InvalidResponse {
                status: status.as_u16(),
                body: safe_str_slice(&body_text, BODY_PREVIEW_LIMIT.min(body_text.len()))
                    .to_string(),
            });
        }
        let mut events = TextEventStream::new(self.config.protocol.format);
        let mut full_text = String::new();
        let mut delta_count = 0usize;
        let mut cancelled = false;
        while !events.done {
            if should_cancel() {
                cancelled = true;
                break;
            }
            let budget = if full_text.is_empty() {
                timeouts.first_token.saturating_sub(started.elapsed())
            } else {
                timeouts.idle
            };
            let chunk = tokio::select! {
                _ = &mut cancellation => { cancelled = true; break; }
                result = tokio::time::timeout(budget, response.chunk()) => {
                    result.map_err(|_| LLMError::Timeout)?.map_err(llm_error_from_reqwest)?
                }
            };
            let Some(chunk) = chunk else {
                break;
            };
            events.push(&chunk)?;
            loop {
                if should_cancel() {
                    cancelled = true;
                    break;
                }
                let Some(event) = events.next()? else {
                    break;
                };
                if let StreamEvent::Text(delta) = event {
                    if full_text.is_empty() {
                        log::info!(
                            "[llm] request_id={} first content delta after {:.2}s",
                            request_id,
                            started.elapsed().as_secs_f64()
                        );
                    }
                    delta_count += 1;
                    full_text.push_str(&delta);
                    on_delta(&delta);
                }
            }
            if cancelled {
                break;
            }
        }
        if !cancelled {
            events.finish()?;
        }
        let cleaned = clean_polish_output(&full_text);
        log::info!(
            "[llm] stream done request_id={} cancelled={} delta_count={} extracted_chars={} extracted_hash={} cleaned_chars={} cleaned_hash={} extracted_near_duplicates={} cleaned_near_duplicates={}",
            request_id,
            cancelled,
            delta_count,
            full_text.chars().count(),
            privacy_text_hash(&full_text),
            cleaned.chars().count(),
            privacy_text_hash(&cleaned),
            find_adjacent_near_duplicates(&full_text).len(),
            find_adjacent_near_duplicates(&cleaned).len(),
        );
        if full_text.is_empty() {
            return Err(LLMError::InvalidResponse {
                status: 200,
                body: "empty polish stream".into(),
            });
        }
        Ok(full_text)
    }

    fn authorize(&self, mut request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        for (name, value) in self.config.protocol.format.headers(&self.config.api_key) {
            request = request.header(name, value);
        }
        for (name, value) in &self.config.extra_headers {
            request = request.header(name, value);
        }
        request
    }
}

#[derive(Clone, Debug)]
pub struct CodexOAuthConfig {
    pub base_url: String,
    pub model: String,
    pub auth_path: Option<PathBuf>,
    pub reasoning_effort: Option<String>,
    pub text_verbosity: Option<String>,
    pub request_timeout_secs: u64,
}

impl CodexOAuthConfig {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            base_url: CODEX_DEFAULT_BASE_URL.to_string(),
            model: normalize_codex_model(model.into().as_str()),
            auth_path: None,
            reasoning_effort: Some("medium".to_string()),
            text_verbosity: Some("medium".to_string()),
            request_timeout_secs: DEFAULT_REQUEST_TIMEOUT_SECS,
        }
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn with_auth_path(mut self, auth_path: PathBuf) -> Self {
        self.auth_path = Some(auth_path);
        self
    }

    pub fn with_thinking_enabled(mut self, enabled: bool) -> Self {
        self.reasoning_effort = Some(if enabled { "medium" } else { "low" }.to_string());
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexOAuthCredentials {
    pub access_token: String,
    pub account_id: String,
    pub expires_at_unix_secs: u64,
}

impl CodexOAuthCredentials {
    pub fn load_default() -> Result<Self, LLMError> {
        Self::load_from_path(&default_codex_auth_path())
    }

    pub fn load_from_path(path: &Path) -> Result<Self, LLMError> {
        let body = std::fs::read_to_string(path).map_err(|e| {
            LLMError::CodexAuth(format!("无法读取 Codex 登录文件 {}: {}", path.display(), e))
        })?;
        let json: Value = serde_json::from_str(&body)
            .map_err(|e| LLMError::CodexAuth(format!("Codex 登录文件不是合法 JSON: {}", e)))?;
        let tokens = json
            .get("tokens")
            .and_then(|v| v.as_object())
            .ok_or_else(|| LLMError::CodexAuth("Codex 登录文件缺少 tokens 对象".into()))?;
        let access_token = tokens
            .get("access_token")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| LLMError::CodexAuth("Codex 登录文件缺少 access_token".into()))?;
        let account_id = tokens
            .get("account_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| LLMError::CodexAuth("Codex 登录文件缺少 account_id".into()))?;

        let payload = decode_jwt_payload(access_token)?;
        let expires_at_unix_secs = payload
            .get("exp")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| LLMError::CodexAuth("Codex access token 缺少 exp".into()))?;
        let claim_account_id = payload
            .get("https://api.openai.com/auth.chatgpt_account_id")
            .and_then(|v| v.as_str())
            .map(str::trim);
        if claim_account_id.is_some_and(|claim| claim != account_id) {
            return Err(LLMError::CodexAuth(
                "Codex access token 的 account id 与 auth.json 不一致".into(),
            ));
        }
        let now = unix_now_secs();
        if expires_at_unix_secs <= now + CODEX_MIN_TOKEN_TTL_SECS {
            return Err(LLMError::CodexAuth(
                "Codex access token 已过期或即将过期，请先在 Codex CLI/App 重新登录".into(),
            ));
        }

        Ok(Self {
            access_token: access_token.to_string(),
            account_id: account_id.to_string(),
            expires_at_unix_secs,
        })
    }
}

pub struct CodexOAuthLLMProvider {
    config: CodexOAuthConfig,
    client: reqwest::Client,
}

impl CodexOAuthLLMProvider {
    pub fn new(config: CodexOAuthConfig) -> Self {
        // Reuse a cached client so the connection pool survives across utterances
        // (see OpenAICompatibleLLMProvider::new for the why).
        let timeout = config.request_timeout_secs;
        let no_proxy =
            crate::net::should_bypass_proxy(&config.base_url, crate::net::use_system_proxy());
        let base_url = config.base_url.clone();
        let client = crate::net::cached_client((timeout, no_proxy), || {
            http_client_builder(&base_url, timeout)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new())
        });
        Self { config, client }
    }

    pub async fn polish(
        &self,
        raw_text: &str,
        mode: PolishMode,
        hotwords: &[String],
        style_system_prompt: &str,
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
        cursor_context: Option<&str>,
        prior_turns: &[(String, String)],
        edit_plan_input: bool,
    ) -> Result<String, LLMError> {
        self.polish_streaming(
            raw_text,
            mode,
            hotwords,
            style_system_prompt,
            working_languages,
            chinese_script_preference,
            output_language_preference,
            front_app,
            cursor_context,
            prior_turns,
            edit_plan_input,
            |_| {},
            || false,
        )
        .await
    }

    pub async fn translate_to(
        &self,
        raw_text: &str,
        target_language: &str,
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        _output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
    ) -> Result<String, LLMError> {
        self.translate_to_streaming(
            raw_text,
            target_language,
            working_languages,
            chinese_script_preference,
            _output_language_preference,
            front_app,
            |_| {},
            || false,
        )
        .await
    }

    pub async fn answer_chat_streaming<F, C>(
        &self,
        messages: &[QaChatMessage],
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
        on_delta: F,
        should_cancel: C,
    ) -> Result<String, LLMError>
    where
        F: Fn(&str) + Send + Sync,
        C: Fn() -> bool + Send + Sync,
    {
        let mut system_prompt = prompts::qa_system_prompt();
        if let Some(premise) = context_premise(
            working_languages,
            chinese_script_preference,
            output_language_preference,
            front_app,
        ) {
            system_prompt = format!("{}\n\n{}", premise, system_prompt);
        }

        let mut request_messages = Vec::with_capacity(messages.len() + 1);
        request_messages.push(json!({ "role": "system", "content": system_prompt }));
        for message in messages {
            request_messages.push(json!({ "role": message.role, "content": message.content }));
        }
        self.codex_responses(request_messages, on_delta, should_cancel)
            .await
    }

    pub async fn polish_streaming<F, C>(
        &self,
        raw_text: &str,
        mode: PolishMode,
        hotwords: &[String],
        style_system_prompt: &str,
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
        cursor_context: Option<&str>,
        prior_turns: &[(String, String)],
        edit_plan_input: bool,
        on_delta: F,
        should_cancel: C,
    ) -> Result<String, LLMError>
    where
        F: Fn(&str) + Send + Sync,
        C: Fn() -> bool + Send + Sync,
    {
        let (system_prompt, user_prompt) = crate::prompt_compose::compose_polish_prompts_for_input(
            raw_text,
            mode,
            hotwords,
            style_system_prompt,
            working_languages,
            chinese_script_preference,
            output_language_preference,
            front_app,
            cursor_context,
            !prior_turns.is_empty(),
            edit_plan_input,
        );
        self.codex_responses(
            build_polish_history_messages(&system_prompt, prior_turns, &user_prompt),
            on_delta,
            should_cancel,
        )
        .await
    }

    pub async fn translate_to_streaming<F, C>(
        &self,
        raw_text: &str,
        target_language: &str,
        working_languages: &[String],
        chinese_script_preference: ChineseScriptPreference,
        _output_language_preference: OutputLanguagePreference,
        front_app: Option<&str>,
        on_delta: F,
        should_cancel: C,
    ) -> Result<String, LLMError>
    where
        F: Fn(&str) + Send + Sync,
        C: Fn() -> bool + Send + Sync,
    {
        let (system_prompt, user_prompt) = compose_translate_prompts(
            raw_text,
            target_language,
            working_languages,
            chinese_script_preference,
            front_app,
        );
        self.codex_responses(
            build_polish_history_messages(&system_prompt, &[], &user_prompt),
            on_delta,
            should_cancel,
        )
        .await
    }

    async fn codex_responses<F, C>(
        &self,
        messages: Vec<Value>,
        on_delta: F,
        should_cancel: C,
    ) -> Result<String, LLMError>
    where
        F: Fn(&str) + Send + Sync,
        C: Fn() -> bool + Send + Sync,
    {
        let auth_path = self
            .config
            .auth_path
            .clone()
            .unwrap_or_else(default_codex_auth_path);
        let creds = CodexOAuthCredentials::load_from_path(&auth_path)?;
        let url = codex_responses_url(&self.config.base_url);
        let mut body = json!({
            "model": normalize_codex_model(&self.config.model),
            "store": false,
            "stream": true,
            "input": codex_input_from_chat_messages(&messages),
            "include": ["reasoning.encrypted_content"],
            "instructions": "You are OpenLess' text polishing assistant. Follow the developer messages exactly and return only the final user-visible text.",
        });
        if let Some(effort) = self.config.reasoning_effort.as_deref() {
            body["reasoning"] = json!({ "effort": effort });
        }
        if let Some(verbosity) = self.config.text_verbosity.as_deref() {
            body["text"] = json!({ "verbosity": verbosity });
        }

        log::info!(
            "[llm] POST {} provider={} model={} stream=true",
            crate::net::sanitized_url_for_logs(&url),
            CODEX_OAUTH_PROVIDER_ID,
            self.config.model
        );

        let request = self
            .client
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream")
            .header("Authorization", format!("Bearer {}", creds.access_token))
            .header("chatgpt-account-id", creds.account_id)
            .header("OpenAI-Beta", "responses=experimental")
            .header("originator", "codex_cli_rs")
            .json(&body);
        let response = match request.send().await {
            Ok(r) => r,
            Err(e) => {
                if e.is_timeout() {
                    return Err(LLMError::Timeout);
                }
                return Err(llm_error_from_reqwest(e));
            }
        };

        let status = response.status();
        if !status.is_success() {
            let body_text = response.text().await.map_err(llm_error_from_reqwest)?;
            let preview_end = BODY_PREVIEW_LIMIT.min(body_text.len());
            let preview = safe_str_slice(&body_text, preview_end);
            log::error!("[llm] codex HTTP {} body={}", status.as_u16(), preview);
            return Err(LLMError::InvalidResponse {
                status: status.as_u16(),
                body: preview.to_string(),
            });
        }

        let mut response = response;
        let mut buffer = String::new();
        let mut utf8_pending: Vec<u8> = Vec::new();
        let mut full_text = String::new();
        let mut final_text = String::new();
        let mut cancelled = false;
        loop {
            if should_cancel() {
                log::info!("[llm] codex stream cancelled by caller; breaking SSE loop");
                cancelled = true;
                break;
            }
            let chunk_opt = response.chunk().await.map_err(llm_error_from_reqwest)?;
            let Some(chunk) = chunk_opt else { break };
            append_utf8_sse_chunk(&mut buffer, &mut utf8_pending, &chunk)?;

            while let Some(idx) = buffer.find("\n\n") {
                let event = buffer[..idx].to_string();
                buffer.drain(..idx + 2);
                handle_codex_sse_event(&event, &mut full_text, &mut final_text, &on_delta);
            }
        }
        if !cancelled {
            finish_utf8_sse_chunks(&mut buffer, &mut utf8_pending)?;
        }
        if !buffer.trim().is_empty() {
            handle_codex_sse_event(&buffer, &mut full_text, &mut final_text, &on_delta);
        }

        if full_text.is_empty() && !final_text.is_empty() {
            full_text = final_text;
        }
        log::info!(
            "[llm] codex HTTP 200 stream done; total chars={}",
            full_text.chars().count()
        );
        if full_text.is_empty() {
            return Err(LLMError::InvalidResponse {
                status: 200,
                body: "empty stream".to_string(),
            });
        }
        Ok(clean_polish_output(&full_text))
    }
}

pub(crate) fn append_utf8_sse_chunk(
    buffer: &mut String,
    pending: &mut Vec<u8>,
    chunk: &[u8],
) -> Result<(), LLMError> {
    pending.extend_from_slice(chunk);
    drain_complete_utf8(buffer, pending)?;
    // Normalize only after reassembling UTF-8, including CR/LF split across chunks.
    // Omni, Codex and TextEventStream share this framing boundary.
    if buffer.contains("\r\n") {
        *buffer = buffer.replace("\r\n", "\n");
    }
    Ok(())
}

pub(crate) fn finish_utf8_sse_chunks(
    buffer: &mut String,
    pending: &mut Vec<u8>,
) -> Result<(), LLMError> {
    drain_complete_utf8(buffer, pending)?;
    if pending.is_empty() {
        Ok(())
    } else {
        Err(LLMError::Network(
            "non-utf8 SSE chunk: stream ended in the middle of a UTF-8 codepoint".to_string(),
        ))
    }
}

fn drain_complete_utf8(buffer: &mut String, pending: &mut Vec<u8>) -> Result<(), LLMError> {
    loop {
        match std::str::from_utf8(pending) {
            Ok(s) => {
                buffer.push_str(s);
                pending.clear();
                return Ok(());
            }
            Err(e) => {
                let valid_up_to = e.valid_up_to();
                if valid_up_to > 0 {
                    let valid = std::str::from_utf8(&pending[..valid_up_to]).expect("valid prefix");
                    buffer.push_str(valid);
                    pending.drain(..valid_up_to);
                    continue;
                }
                if e.error_len().is_none() {
                    return Ok(());
                }
                return Err(LLMError::Network(format!("non-utf8 SSE chunk: {e}")));
            }
        }
    }
}

/// Slice up to `end` bytes off `s`, but don't split a UTF-8 codepoint.
pub(crate) fn safe_str_slice(s: &str, end: usize) -> &str {
    if end >= s.len() {
        return s;
    }
    let mut cut = end;
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    &s[..cut]
}

/// Builds the chat completions message array for conversation-aware polish.
///
/// Invariants:
/// 1. Message 0 is always `system` (the full \[system_prompt\], including the
///    polish_context_instruction "do not repeat" directive, assembled by the caller).
/// 2. `prior_turns` arrives newest-first and is reversed to chronological order for
///    chat: oldest prior first, newest prior last, current user_prompt at the end.
/// 3. Each prior pair expands to (role=user, role=assistant): raw wrapped as
///    user_prompt, polished taken directly as the assistant output, so the LLM treats
///    polished as "content I already answered" and naturally does not repeat it.
/// 4. The last message is always role=user (the current raw_text wrapped as
///    user_prompt).
///
/// A standalone function purely for unit testing — see
/// polish::tests::build_polish_history_messages_*.
fn build_polish_history_messages(
    system_prompt: &str,
    prior_turns: &[(String, String)],
    user_prompt: &str,
) -> Vec<serde_json::Value> {
    let mut messages: Vec<serde_json::Value> = Vec::with_capacity(prior_turns.len() * 2 + 2);
    messages.push(json!({ "role": "system", "content": system_prompt }));
    // prior_turns arrives newest-first; reverse to chronological order for chat.
    for (raw, polished) in prior_turns.iter().rev() {
        messages.push(json!({ "role": "user", "content": prompts::user_prompt(raw) }));
        messages.push(json!({ "role": "assistant", "content": polished }));
    }
    messages.push(json!({ "role": "user", "content": user_prompt }));
    messages
}

pub(crate) fn chat_completions_url(base_url: &str) -> String {
    let trimmed = base_url.trim();
    let Ok(mut url) = reqwest::Url::parse(trimmed) else {
        let fallback = trimmed.trim_end_matches('/');
        return format!("{fallback}/chat/completions");
    };
    let path = url.path().trim_end_matches('/');
    if !path.ends_with("/chat/completions") {
        url.set_path(&format!("{path}/chat/completions"));
    }
    url.to_string()
}

pub fn http_client_builder(base_url: &str, timeout_secs: u64) -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder()
        // Same handshake budget as net::http(); audio generation can still use
        // its full request timeout after connecting. Never retry timeout errors.
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(timeout_secs));
    if crate::net::should_bypass_proxy(base_url, crate::net::use_system_proxy()) {
        builder.no_proxy()
    } else {
        builder
    }
}

/// Whether a TCP-handshake / request-writing phase network error is safe to retry.
///
/// Only connect / request failures (the server definitely never received the request)
/// are retried, and timeouts must be excluded: reqwest classifies body-write timeouts
/// as `is_request()` (sometimes also `is_timeout()`), so checking only
/// `is_connect() || is_request()` would let such a timeout hit the retry arm and
/// re-send a request that may already have been written — a non-idempotent request,
/// causing a duplicate LLM completion + double billing, contradicting this function's
/// documented intent (#680). A pure function for unit tests (arbitrary reqwest::Error
/// flag combinations cannot be constructed in tests).
fn should_retry_transient(is_connect: bool, is_request: bool, is_timeout: bool) -> bool {
    (is_connect || is_request) && !is_timeout
}

/// Send a request with one retry for transient network failures: only `is_connect()` /
/// `is_request()` failures, where the server definitely never received the request.
/// `is_timeout()` is deliberately not retried — on a timeout the server may already be
/// processing and billing the request (an LLM completion is non-idempotent), so a retry
/// would duplicate billing and completion. HTTP 4xx/5xx do not trigger retries here —
/// they go through the separate response.status() branch.
///
/// Precondition: the RequestBuilder body must be in-memory (json / form), not a stream
/// reader — retry relies on `try_clone()` to copy the RequestBuilder, which stream
/// bodies do not support.
///
/// Retrying the streaming SSE path is safe: connect / request failures happen during
/// TCP handshake / HTTP request write, before any response arrives, so on_delta has not
/// fired and already-streamed text cannot be duplicated.
pub(crate) async fn send_with_transient_retry(
    request: reqwest::RequestBuilder,
) -> Result<reqwest::Response, LLMError> {
    const RETRY_DELAY_MS: u64 = 500;
    let Some(initial) = request.try_clone() else {
        // try_clone failed (e.g. stream body is not cloneable) -> skip retry, send once.
        // expect() would panic and kill the process; fall back to a single send.
        log::warn!("[llm] request body not clonable, skipping retry");
        return match request.send().await {
            Ok(r) => Ok(r),
            Err(e) => Err(llm_error_from_reqwest(e)),
        };
    };
    match initial.send().await {
        Ok(r) => Ok(r),
        Err(e) if should_retry_transient(e.is_connect(), e.is_request(), e.is_timeout()) => {
            let failure = crate::net::request_error_kind(&e);
            log::warn!("[llm] send transient {failure} failure, retry in {RETRY_DELAY_MS}ms");
            tokio::time::sleep(Duration::from_millis(RETRY_DELAY_MS)).await;
            match request.send().await {
                Ok(r) => Ok(r),
                Err(e2) => Err(llm_error_from_reqwest(e2)),
            }
        }
        Err(e) => Err(llm_error_from_reqwest(e)),
    }
}

fn codex_responses_url(base_url: &str) -> String {
    let trimmed = base_url.trim();
    if trimmed.ends_with("/codex/responses") {
        return trimmed.to_string();
    }
    let without_trailing = trimmed.strip_suffix('/').unwrap_or(trimmed);
    format!("{}/codex/responses", without_trailing)
}

fn default_codex_auth_path() -> PathBuf {
    if let Ok(path) = std::env::var("OPENLESS_CODEX_AUTH_PATH") {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    default_codex_home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".codex")
        .join("auth.json")
}

fn default_codex_home_dir() -> Option<PathBuf> {
    if let Some(home) = non_empty_env_path("HOME") {
        return Some(home);
    }
    if let Some(userprofile) = non_empty_env_path("USERPROFILE") {
        return Some(userprofile);
    }
    let drive = std::env::var_os("HOMEDRIVE")?;
    let path = std::env::var_os("HOMEPATH")?;
    let drive = drive.to_string_lossy();
    let path = path.to_string_lossy();
    if drive.trim().is_empty() || path.trim().is_empty() {
        return None;
    }
    Some(PathBuf::from(format!("{drive}{path}")))
}

fn non_empty_env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

fn normalize_codex_model(model: &str) -> String {
    let trimmed = model.trim();
    let normalized = trimmed
        .rsplit_once('/')
        .map(|(_, tail)| tail.trim())
        .unwrap_or(trimmed);
    if normalized.is_empty() {
        CODEX_DEFAULT_MODEL.to_string()
    } else {
        normalized.to_string()
    }
}

fn codex_input_from_chat_messages(messages: &[Value]) -> Vec<Value> {
    messages
        .iter()
        .filter_map(|message| {
            let role = message.get("role").and_then(|v| v.as_str())?;
            let text = message.get("content").and_then(|v| v.as_str())?;
            let (codex_role, content_type) = match role {
                "system" => ("developer", "input_text"),
                "assistant" => ("assistant", "output_text"),
                _ => ("user", "input_text"),
            };
            Some(json!({
                "type": "message",
                "role": codex_role,
                "content": [{ "type": content_type, "text": text }],
            }))
        })
        .collect()
}

fn handle_codex_sse_event<F>(
    event: &str,
    full_text: &mut String,
    final_text: &mut String,
    on_delta: &F,
) where
    F: Fn(&str) + Send + Sync,
{
    for line in event.lines() {
        let Some(payload) = line
            .strip_prefix("data: ")
            .or_else(|| line.strip_prefix("data:"))
        else {
            continue;
        };
        let payload = payload.trim();
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }
        let v: Value = match serde_json::from_str(payload) {
            Ok(v) => v,
            Err(e) => {
                log::warn!(
                    "[llm] codex SSE parse skip: {e}; payload preview: {}",
                    safe_str_slice(payload, 80)
                );
                continue;
            }
        };
        if let Some(delta) = extract_codex_text_delta(&v) {
            if !delta.is_empty() {
                full_text.push_str(delta);
                on_delta(delta);
            }
        }
        let event_type = v.get("type").and_then(|t| t.as_str()).unwrap_or_default();
        if matches!(event_type, "response.done" | "response.completed") {
            if let Some(text) = extract_codex_response_text(v.get("response").unwrap_or(&v)) {
                *final_text = text;
            }
        }
    }
}

fn extract_codex_text_delta(event: &Value) -> Option<&str> {
    let event_type = event
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    if !(event_type.ends_with("output_text.delta") || event_type.ends_with("text.delta")) {
        return None;
    }
    event
        .get("delta")
        .and_then(|v| v.as_str())
        .or_else(|| event.get("text").and_then(|v| v.as_str()))
}

fn extract_codex_response_text(response: &Value) -> Option<String> {
    if let Some(text) = response.get("output_text").and_then(|v| v.as_str()) {
        return Some(clean_polish_output(text));
    }

    let mut pieces = Vec::new();
    let output = response.get("output").and_then(|v| v.as_array())?;
    for item in output {
        if item.get("type").and_then(|v| v.as_str()) != Some("message") {
            continue;
        }
        let Some(content) = item.get("content").and_then(|v| v.as_array()) else {
            continue;
        };
        for part in content {
            let text = part
                .get("text")
                .and_then(|v| v.as_str())
                .or_else(|| part.get("content").and_then(|v| v.as_str()));
            if let Some(text) = text {
                pieces.push(text);
            }
        }
    }
    if pieces.is_empty() {
        None
    } else {
        Some(clean_polish_output(&pieces.join("")))
    }
}

fn decode_jwt_payload(token: &str) -> Result<Value, LLMError> {
    let payload = token
        .split('.')
        .nth(1)
        .ok_or_else(|| LLMError::CodexAuth("Codex access token 不是 JWT 格式".into()))?;
    let bytes = decode_base64_url(payload)
        .map_err(|e| LLMError::CodexAuth(format!("Codex access token payload 解码失败: {e}")))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| LLMError::CodexAuth(format!("Codex access token payload 不是合法 JSON: {e}")))
}

fn decode_base64_url(input: &str) -> Result<Vec<u8>, String> {
    let mut buffer = 0u32;
    let mut bits = 0u8;
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            b'=' => continue,
            _ => return Err(format!("invalid base64url byte 0x{byte:02x}")),
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn apply_openai_compatible_thinking_control(
    body: &mut Value,
    provider_id: &str,
    base_url: &str,
    model: &str,
    thinking_enabled: bool,
) {
    if provider_id.trim() == "tencentTokenHub" {
        apply_tokenhub_chat_thinking_control(body, model, thinking_enabled);
        return;
    }
    // Dispatch by provider_id preset first; fall back to base_url matching for
    // custom / undeclared providers, so users connecting MiniMax via the "custom"
    // preset still get correct thinking control params. Zen is a multi-model gateway;
    // only DeepSeek models use DeepSeek's thinking params.
    let is_opencode = provider_id.trim() == "opencode"
        || (matches!(
            provider_id.trim(),
            "custom" | "custom_responses" | "custom_messages"
        ) && url::Url::parse(base_url.trim())
            .ok()
            .is_some_and(|url| url.host_str() == Some("opencode.ai")));
    let control = if is_opencode {
        model
            .trim()
            .starts_with("deepseek-")
            .then_some(ThinkingControl::DeepSeekThinking)
    } else {
        openai_compatible_thinking_control(provider_id)
            .or_else(|| openai_compatible_thinking_control_for_base_url(base_url))
    };
    match control {
        Some(ThinkingControl::ReasoningEffort) => {
            // Official OpenAI Chat Completions only accepts reasoning_effort on the
            // reasoning model families; ordinary chat models get a plain 400. Other
            // compatible channels keep sending it as declared per channel.
            let effort = if provider_id.trim() == "openai" {
                openai_chat_reasoning_effort(model, thinking_enabled)
            } else {
                Some(if thinking_enabled { "medium" } else { "low" })
            };
            if let Some(effort) = effort {
                body["reasoning_effort"] = json!(effort);
            }
        }
        Some(ThinkingControl::EnableThinking) => {
            body["enable_thinking"] = json!(thinking_enabled);
        }
        Some(ThinkingControl::OpenRouterReasoning) => {
            body["reasoning"] = json!({
                "effort": if thinking_enabled { "medium" } else { "none" },
                // OpenLess QA/polish output only shows the final answer; reasoning
                // content, even if generated, must not reach the UI.
                "exclude": true,
            });
        }
        Some(ThinkingControl::DeepSeekThinking) => {
            body["thinking"] = json!({
                "type": if thinking_enabled { "enabled" } else { "disabled" },
            });
        }
        // MiniMax's OpenAI-compatible Chat Completions accepts the official `thinking`
        // field: `disabled` to turn off, `adaptive` to turn on (omitting it defaults to
        // on; `adaptive` is sent explicitly to match the channel docs). Same schema as
        // DeepSeekThinking, different value literals — a separate variant keeps OpenLess
        // defaults (DeepSeek writes "enabled") from leaking into the MiniMax field.
        // Note: M2.x series cannot be turned off; even with `disabled` sent, the server
        // keeps thinking on. Consistent with the channel-level "send official params as
        // declared" policy; no per-model allowlist is maintained.
        Some(ThinkingControl::MiniMaxThinking) => {
            body["thinking"] = json!({
                "type": if thinking_enabled { "adaptive" } else { "disabled" },
            });
        }
        // Only sent when the LM Studio preset is explicitly selected; local services are
        // never inferred from address or port.
        Some(ThinkingControl::LmStudioThinking) => {
            body["chat_template_kwargs"] = json!({ "enable_thinking": thinking_enabled });
            if !thinking_enabled {
                body["reasoning_effort"] = json!("none");
                body["reasoning"] = json!({ "type": "disabled" });
            }
        }
        // Volcengine Ark (Doubao Seed) Chat Completions accepts the official `thinking`
        // field: `disabled` turns thinking off, `enabled` turns it on (omitting it keeps
        // the model default; Seed 2.x models default to thinking on, which adds seconds
        // of TTFT to dictation polish). Same schema and literals as DeepSeekThinking —
        // a separate variant keeps channel defaults independent.
        Some(ThinkingControl::VolcengineThinking) => {
            body["thinking"] = json!({
                "type": if thinking_enabled { "enabled" } else { "disabled" },
            });
        }
        None => {}
    }
}

fn apply_tokenhub_chat_thinking_control(body: &mut Value, model: &str, enabled: bool) {
    use crate::provider_rules::TokenHubChatModelPolicy::*;

    match crate::provider_rules::tokenhub_chat_model_policy(model) {
        Some(Hy3) => {
            body["thinking"] = json!({ "type": if enabled { "enabled" } else { "disabled" } });
            if enabled {
                body["reasoning_effort"] = json!("medium");
            }
        }
        Some(ToggleThinking) => {
            body["thinking"] = json!({ "type": if enabled { "enabled" } else { "disabled" } });
        }
        Some(QwenThinking) => body["enable_thinking"] = json!(enabled),
        Some(AdaptiveThinking) => {
            body["thinking"] = json!({ "type": if enabled { "adaptive" } else { "disabled" } });
        }
        Some(AlwaysThinking) if enabled => {
            body["thinking"] = json!({ "type": "enabled" });
        }
        Some(KimiK3) if enabled => body["reasoning_effort"] = json!("max"),
        Some(AlwaysThinking | KimiK3 | Plain) | None => {}
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThinkingControl {
    ReasoningEffort,
    EnableThinking,
    OpenRouterReasoning,
    DeepSeekThinking,
    MiniMaxThinking,
    LmStudioThinking,
    VolcengineThinking,
}

pub(crate) fn openai_compatible_thinking_control(provider_id: &str) -> Option<ThinkingControl> {
    match provider_id.trim() {
        "lmstudio" => Some(ThinkingControl::LmStudioThinking),
        "deepseek" => Some(ThinkingControl::DeepSeekThinking),
        // Volcengine Ark (Doubao Seed) — preset id is `ark` (ProvidersSection.tsx).
        "ark" | "volcengine" => Some(ThinkingControl::VolcengineThinking),
        // provider_id preset (see ProvidersSection.tsx::LLM_PRESETS).
        "minimax" => Some(ThinkingControl::MiniMaxThinking),
        "openrouterFree" => Some(ThinkingControl::OpenRouterReasoning),
        "alibabaCoding" => Some(ThinkingControl::EnableThinking),
        // StepFun step-3.x-flash series accepts reasoning_effort per official docs
        // (low/medium/high; thinking cannot be fully disabled); non-reasoning models
        // (e.g. step-1o-turbo-vision) ignore the field.
        "openai" | "orcarouter" | "codingPlanX" | "stepfun" => {
            Some(ThinkingControl::ReasoningEffort)
        }
        // custom / other undeclared providers fall back to base_url matching — when a
        // user connects MiniMax via a custom endpoint, a base_url hit sends the official
        // thinking params.
        _ => None,
    }
}

/// When provider_id is not in the known list (typically the "custom" preset), infer the
/// thinking control strategy from base_url. Returns `None` when the channel cannot be
/// recognized, preserving the previous "do not intervene" behavior.
///
/// Match rule: the base_url host contains a vendor keyword.
pub(crate) fn openai_compatible_thinking_control_for_base_url(
    base_url: &str,
) -> Option<ThinkingControl> {
    // Extract the host (case-insensitive), port allowed. `base_url` may end with
    // `/v1`, `/v1/`, or even `/v1/chat/completions` — always take the first `/`-separated
    // segment as the host.
    let host = base_url
        .trim()
        .trim_end_matches('/')
        .split_once("://")
        .map(|(_, rest)| rest.split('/').next().unwrap_or(rest).to_ascii_lowercase())
        .unwrap_or_default();
    if host.is_empty() {
        return None;
    }
    if host.contains("minimax") {
        return Some(ThinkingControl::MiniMaxThinking);
    }
    if host.contains("deepseek") {
        return Some(ThinkingControl::DeepSeekThinking);
    }
    // Ark (ark.cn-beijing.volces.com) and BytePlus ModelArk (bytepluses.com) run the
    // same Doubao Seed API with the same `thinking` field.
    if host.contains("volces") || host.contains("bytepluses") {
        return Some(ThinkingControl::VolcengineThinking);
    }
    if host.contains("openrouter") {
        return Some(ThinkingControl::OpenRouterReasoning);
    }
    if host.contains("dashscope") || host.contains("aliyuncs") {
        return Some(ThinkingControl::EnableThinking);
    }
    if host.contains("stepfun") {
        return Some(ThinkingControl::ReasoningEffort);
    }
    None
}

fn normalize_openai_model_id(model: &str) -> String {
    model
        .trim()
        .strip_prefix("openai/")
        .unwrap_or_else(|| model.trim())
        .to_ascii_lowercase()
}

/// OpenAI 官方 gpt-5 系列（gpt-5 / gpt-5-mini / gpt-5-nano / gpt-5.5 等）。
/// 模型名归一化规则与 `openai_chat_reasoning_effort` 保持一致。
pub(crate) fn openai_model_is_gpt5_family(model: &str) -> bool {
    normalize_openai_model_id(model).starts_with("gpt-5")
}

/// OpenAI 官方渠道下应省略自定义 `temperature` 的模型族。
/// gpt-5*（#857）与 gpt-6*（#1101，含 Astra/Sol/Luna）只接受服务端默认值。
/// API 模型 ID 如 `gpt-6-astra` 归一化后以 `gpt-6` 开头，一并覆盖。
pub(crate) fn openai_model_omits_custom_temperature(model: &str) -> bool {
    openai_model_is_gpt5_family(model) || normalize_openai_model_id(model).starts_with("gpt-6")
}

fn openai_model_matches_family(model: &str, family: &str) -> bool {
    model == family
        || model
            .strip_prefix(family)
            .is_some_and(|suffix| suffix.starts_with('-'))
}

fn openai_model_supports_none_reasoning_effort(model: &str) -> bool {
    if model.contains("-pro") {
        return false;
    }

    if model == "gpt-5.6" {
        return true;
    }

    [
        "gpt-5.4",
        "gpt-5.5",
        "gpt-5.6-sol",
        "gpt-5.6-terra",
        "gpt-5.6-luna",
        "gpt-6-sol",
        "gpt-6-luna",
    ]
    .iter()
    .any(|family| openai_model_matches_family(model, family))
}

fn openai_chat_reasoning_effort(model: &str, thinking_enabled: bool) -> Option<&'static str> {
    let normalized = normalize_openai_model_id(model);

    if normalized.starts_with("gpt-5-pro") {
        return Some("high");
    }

    if !thinking_enabled && openai_model_supports_none_reasoning_effort(&normalized) {
        return Some("none");
    }

    if normalized.starts_with("o1")
        || normalized.starts_with("o3")
        || normalized.starts_with("o4")
        || normalized.starts_with("gpt-5")
        || normalized.starts_with("gpt-6")
    {
        Some(if thinking_enabled { "medium" } else { "low" })
    } else {
        None
    }
}

pub(crate) fn extract_assistant_content(body: &str) -> Result<String, LLMError> {
    let content = extract_assistant_content_raw(body)?;
    Ok(clean_polish_output(&content))
}

pub(crate) fn extract_assistant_content_raw(body: &str) -> Result<String, LLMError> {
    let json: Value = serde_json::from_str(body)
        .map_err(|e| LLMError::ParseError(format!("not valid JSON: {}", e)))?;
    let choices = json
        .get("choices")
        .and_then(|v| v.as_array())
        .ok_or_else(|| LLMError::ParseError("missing choices array".into()))?;
    let first = choices
        .first()
        .ok_or_else(|| LLMError::ParseError("choices array is empty".into()))?;
    let content = first
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .ok_or_else(|| LLMError::ParseError("message.content is not a string".into()))?;
    Ok(content.to_string())
}

pub mod prompts {
    pub use crate::prompts::*;
}

#[cfg(test)]
#[path = "polish_tests.rs"]
mod tests;
