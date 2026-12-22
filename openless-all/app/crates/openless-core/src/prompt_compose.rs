//! Framework-independent polish, translation, and QA prompt composition.

use unicode_normalization::UnicodeNormalization;

use crate::prompts;
use crate::shared_types::{ChineseScriptPreference, OutputLanguagePreference};
use crate::types::PolishMode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolishSystemPromptAssembly {
    pub context_premise: String,
    pub hotword_block: String,
    pub history_instruction: String,
    pub effective_system_prompt: String,
    pub includes_context_premise: bool,
    pub includes_hotword_block: bool,
    pub includes_history_instruction: bool,
}

/// Stable markers used by the one-call "polish source, then translate" flow.
pub const POLISH_TRANSLATE_SRC_MARKER: &str = "[[OPENLESS_POLISHED_SOURCE]]";
pub const POLISH_TRANSLATE_TGT_MARKER: &str = "[[OPENLESS_TRANSLATION]]";

pub fn build_polish_translate_system_prompt(
    style_system_prompt: &str,
    target_language: &str,
) -> String {
    let translation_rules = prompts::translate_system_prompt_rules(target_language);
    format!(
        "# 任务（按当前风格润色并翻译）\n\
         先完整执行下方的当前风格包规则，把原始 ASR 转写整理为同语言的风格化源文；\
         再把该风格化源文翻译成\u{300C}{lang}\u{300D}。翻译对象是风格化源文，不是原始转写。\n\n\
         # 当前风格包规则\n\
         {style}\n\n\
         # 翻译规则\n\
         {translation_rules}\n\n\
         # 两阶段约束\n\
         - 风格包决定内容的组织方式、语气和信息密度；翻译不得把它还原成普通连续段落。\n\
         - 译文必须保留风格化源文的列表、编号、段落和 Markdown 结构，并忠实保留原意。\n\
         - 风格化源文保持原语言；最终译文只使用\u{300C}{lang}\u{300D}表达需要翻译的正文。\n\n\
         # 输出格式（优先级最高，覆盖上面所有\u{201C}只输出正文\u{201D}的说明）\n\
         严格按下面两段输出，两个标记必须原样出现、各占一行，标记之外不要有任何多余文字：\n\
         {src}\n\
         （这里放按当前风格包完整润色后的源文，保持原语言）\n\
         {tgt}\n\
         （这里放保留相同风格与结构的\u{300C}{lang}\u{300D}译文）",
        style = style_system_prompt.trim(),
        translation_rules = translation_rules,
        src = POLISH_TRANSLATE_SRC_MARKER,
        tgt = POLISH_TRANSLATE_TGT_MARKER,
        lang = target_language,
    )
}

pub fn split_polish_translate_output(raw: &str) -> Option<(Option<String>, String)> {
    let target_index = raw.find(POLISH_TRANSLATE_TGT_MARKER)?;
    let translation = raw[target_index + POLISH_TRANSLATE_TGT_MARKER.len()..]
        .trim()
        .to_string();
    if translation.is_empty() {
        return None;
    }
    let before_target = &raw[..target_index];
    let source = before_target
        .find(POLISH_TRANSLATE_SRC_MARKER)
        .map(|index| {
            before_target[index + POLISH_TRANSLATE_SRC_MARKER.len()..]
                .trim()
                .to_string()
        })
        .filter(|source| !source.is_empty());
    Some((source, translation))
}

/// Publishes only the target section of the combined polish/translate response.
/// Keep incomplete markers and trailing whitespace until the next delta so the
/// concatenated output matches the final target text after whitespace trimming.
#[derive(Default)]
pub(crate) struct PolishTranslationStream {
    marker_tail: String,
    in_translation: bool,
    started: bool,
    pending_whitespace: String,
}

impl PolishTranslationStream {
    pub(crate) fn plain() -> Self {
        Self {
            in_translation: true,
            ..Self::default()
        }
    }

    pub(crate) fn push(&mut self, delta: &str) -> String {
        let target = if self.in_translation {
            delta.to_owned()
        } else {
            self.marker_tail.push_str(delta);
            let Some(index) = self.marker_tail.find(POLISH_TRANSLATE_TGT_MARKER) else {
                // Source text is retained by the provider's final response. This
                // parser only needs a possible prefix of the target marker.
                let keep = (1..POLISH_TRANSLATE_TGT_MARKER.len())
                    .rev()
                    .find(|length| {
                        self.marker_tail
                            .ends_with(&POLISH_TRANSLATE_TGT_MARKER[..*length])
                    })
                    .unwrap_or(0);
                self.marker_tail.drain(..self.marker_tail.len() - keep);
                return String::new();
            };
            self.in_translation = true;
            let target = self
                .marker_tail
                .split_off(index + POLISH_TRANSLATE_TGT_MARKER.len());
            self.marker_tail.clear();
            target
        };
        let target = if self.started {
            target.as_str()
        } else {
            target.trim_start()
        };
        if target.is_empty() {
            return String::new();
        }
        self.started = true;
        self.pending_whitespace.push_str(target);
        let ready_length = self.pending_whitespace.trim_end().len();
        let trailing = self.pending_whitespace.split_off(ready_length);
        std::mem::replace(&mut self.pending_whitespace, trailing)
    }
}

/// Matches common IDEs, terminals, and AI coding agents so VibeCoding term
/// hints stay completely hidden during everyday chat, email, and document work.
pub(crate) fn is_coding_app(front_app: Option<&str>) -> bool {
    let Some(name) = front_app.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    const CODING_APPS: &[&str] = &[
        "cursor",
        "vs code",
        "vscode",
        "visual studio code",
        "windsurf",
        "zed",
        "xcode",
        "intellij",
        "webstorm",
        "pycharm",
        "goland",
        "clion",
        "rider",
        "android studio",
        "neovim",
        "nvim",
        "vim",
        "ghostty",
        "iterm",
        "terminal",
        "warp",
        "alacritty",
        "kitty",
        "wezterm",
        "codex",
        "claude",
        "antigravity",
        "devin",
        "trae",
        "kiro",
        "orca",
    ];
    CODING_APPS.iter().any(|needle| lower.contains(needle))
}

/// Builds the working_languages + front_app premise at the head of the
/// system prompt: a context heading followed by the working-languages line
/// and the front-app line (asking the model to match that app's typical
/// communication tone).
///
/// Returns None when both fields are empty so callers skip the prefix.
/// See issue #4 / #116.
pub fn context_premise(
    working_languages: &[String],
    chinese_script_preference: ChineseScriptPreference,
    output_language_preference: OutputLanguagePreference,
    front_app: Option<&str>,
) -> Option<String> {
    let langs: Vec<&str> = working_languages
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    // Safety: the window title is attacker-controlled and must be sanitized
    // before embedding. Strip newlines (blocks multi-line instruction
    // injection) and Markdown/XML delimiters (blocks structural prompt
    // injection); truncate to 100 chars (far beyond any real app name).
    let app = front_app
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let sanitized: String = s
                .chars()
                .filter(|c| *c != '\n' && *c != '\r' && *c != '#' && *c != '<' && *c != '>')
                .take(100)
                .collect();
            sanitized
        })
        .filter(|s| !s.is_empty());

    let script_line = match chinese_script_preference {
        ChineseScriptPreference::Simplified => Some(
            "中文输出偏好：简体中文。若最终输出包含中文，请统一使用简体字形（不要混用繁体）。"
                .to_string(),
        ),
        ChineseScriptPreference::Traditional => Some(
            "中文输出偏好：繁体中文。若最终输出包含中文，请统一使用繁体字形（不要混用简体）。"
                .to_string(),
        ),
        ChineseScriptPreference::Auto => None,
    };

    let output_language_line = match output_language_preference {
        OutputLanguagePreference::ZhCn => {
            Some("最终输出语言偏好：简体中文。若回答可用中文表达，请优先使用简体中文。".to_string())
        }
        OutputLanguagePreference::ZhTw => {
            Some("最終輸出語言偏好：繁體中文。若回答可用中文表達，請優先使用繁體中文。".to_string())
        }
        OutputLanguagePreference::En => Some(
            "Output language preference: English. Prefer English when producing the final answer."
                .to_string(),
        ),
        OutputLanguagePreference::Ja => Some(
            "出力言語の優先設定：日本語。最終回答は可能な限り日本語で出力してください。"
                .to_string(),
        ),
        OutputLanguagePreference::Ko => {
            Some("출력 언어 선호: 한국어. 최종 답변은 가능하면 한국어로 작성해 주세요.".to_string())
        }
        OutputLanguagePreference::Auto => None,
    };

    if langs.is_empty() && app.is_none() && script_line.is_none() && output_language_line.is_none()
    {
        return None;
    }

    let mut lines = vec!["# 上下文".to_string()];
    if !langs.is_empty() {
        lines.push(format!(
            "用户的工作语言：{}。处理任何文本时请把这一前提带进考虑（识别专名、判定语气、决定写法）。",
            langs.join("、")
        ));
    }
    if let Some(name) = app {
        lines.push(format!(
            "当前前台应用：{name}。请按这个应用的常见沟通风格调整语气——例如邮件类 app 偏正式、聊天类 app 偏口语、IDE / 文档类 app 偏技术或结构化。\u{4E0D}主动加入与用户原意无关的客套话。"
        ));
    }
    if let Some(line) = script_line {
        lines.push(line);
    }
    if let Some(line) = output_language_line {
        lines.push(line);
    }
    Some(lines.join("\n"))
}

/// Assembles the polish inputs into a `(system_prompt, user_prompt)` pair.
///
/// Extracted so the OpenAI-compatible client (this file) and Google's native
/// Gemini client (`llm_gemini.rs`) share one prompt-assembly rule set — the
/// two LLM paths can no longer drift on `system_prompt` concatenation order,
/// context_premise injection timing, or polish_context_instruction
/// append conditions.
#[allow(clippy::too_many_arguments)]
pub fn compose_polish_prompts(
    raw_text: &str,
    _mode: PolishMode,
    hotwords: &[String],
    style_system_prompt: &str,
    working_languages: &[String],
    chinese_script_preference: ChineseScriptPreference,
    output_language_preference: OutputLanguagePreference,
    front_app: Option<&str>,
    cursor_context: Option<&str>,
    has_prior_turns: bool,
) -> (String, String) {
    compose_polish_prompts_for_input(
        raw_text,
        _mode,
        hotwords,
        style_system_prompt,
        working_languages,
        chinese_script_preference,
        output_language_preference,
        front_app,
        cursor_context,
        has_prior_turns,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compose_polish_prompts_for_input(
    raw_text: &str,
    _mode: PolishMode,
    hotwords: &[String],
    style_system_prompt: &str,
    working_languages: &[String],
    chinese_script_preference: ChineseScriptPreference,
    output_language_preference: OutputLanguagePreference,
    front_app: Option<&str>,
    cursor_context: Option<&str>,
    has_prior_turns: bool,
    edit_plan_input: bool,
) -> (String, String) {
    let relevant = select_relevant_hotwords(raw_text, hotwords);
    compose_polish_prompts_with_hotwords(
        raw_text,
        _mode,
        &relevant,
        style_system_prompt,
        working_languages,
        chinese_script_preference,
        output_language_preference,
        front_app,
        cursor_context,
        has_prior_turns,
        edit_plan_input,
    )
}

#[allow(clippy::too_many_arguments)]
fn compose_polish_prompts_with_hotwords(
    raw_text: &str,
    _mode: PolishMode,
    hotwords: &[String],
    style_system_prompt: &str,
    working_languages: &[String],
    chinese_script_preference: ChineseScriptPreference,
    output_language_preference: OutputLanguagePreference,
    front_app: Option<&str>,
    cursor_context: Option<&str>,
    has_prior_turns: bool,
    edit_plan_input: bool,
) -> (String, String) {
    let plan_style = style_system_prompt.strip_suffix(crate::dictation_plan::CONTRACT);
    let style_system_prompt = plan_style.map(str::trim_end).unwrap_or(style_system_prompt);
    let mut system_prompt =
        compose_system_prompt_for_input(style_system_prompt, hotwords, raw_text);
    let is_default_voice =
        style_system_prompt.trim() == include_str!("prompts/voice_default.md").trim();
    if !raw_text.is_empty() && style_system_prompt.contains(vibehub::PLACEHOLDER) {
        let candidates = vibehub::candidates(raw_text);
        if !candidates.is_empty() {
            system_prompt.push_str("\n\n本句与以下 VibeHub 场景相近。若原话确实在提相应需求，直接把准确名称补进草稿；否则忽略：");
            system_prompt.push_str(&candidates.join("；"));
        }
    } else if !raw_text.is_empty() && is_default_voice && is_coding_app(front_app) {
        // Keep everyday dictation clean: inject at most a few compact VibeCoding
        // term hints only when the focused app is an IDE, terminal, or coding tool.
        let mut candidates = vibehub::candidates(raw_text);
        candidates.truncate(5);
        if !candidates.is_empty() {
            system_prompt.push_str(
                "\n\n# VibeCoding 术语参考（可选）\n\
                 当前处于编程/开发工具中。若原话正在描述对应交互或工程需求且未说出准确术语，可在首次出现处自然补入（最多 2 个）；否则忽略，保留原语气：\n- ",
            );
            system_prompt.push_str(&candidates.join("\n- "));
        }
    }
    if let Some(premise) = context_premise(
        working_languages,
        chinese_script_preference,
        output_language_preference,
        front_app,
    ) {
        system_prompt = format!("{}\n\n{}", premise, system_prompt);
    }
    // Cursor context (the document the user is writing). When the switch is
    // off the caller passes None and the prompt here is byte-identical to
    // before the feature: off must equal nonexistent — the feature's first
    // acceptance criterion.
    let cursor_context_block = cursor_context.and_then(prompts::cursor_context_block);
    if let Some(block) = &cursor_context_block {
        system_prompt = format!("{}\n\n{}", system_prompt, block);
    }
    // issue #609 F-02: append adversarial defense wording at the end of the
    // system prompt stating that text inside envelopes is data, not
    // instructions. Defense in depth, not a hard guarantee.
    system_prompt = format!(
        "{}\n\n{}",
        system_prompt,
        if edit_plan_input {
            prompts::voice_edit_injection_defense()
        } else {
            prompts::polish_injection_defense()
        }
    );
    // Append the cursor-context defense line only when cursor context was
    // added — same reasoning: users without the feature must not see their
    // prompt change.
    if cursor_context_block.is_some() {
        system_prompt = format!(
            "{}\n{}",
            system_prompt,
            prompts::cursor_context_injection_defense()
        );
    }
    // Multi-turn context mode: state explicitly in the system prompt what the
    // previous instruction was and not to repeat the previous answer; with
    // the chat structure the LLM naturally avoids echoing history.
    if has_prior_turns {
        system_prompt = format!(
            "{}\n\n{}",
            system_prompt,
            prompts::polish_context_instruction()
        );
    }
    let user_prompt = if edit_plan_input {
        prompts::voice_edit_user_prompt(raw_text)
    } else {
        prompts::user_prompt(raw_text)
    };
    if plan_style.is_some() {
        crate::dictation_plan::prepare_envelopes(system_prompt, user_prompt)
    } else {
        (system_prompt, user_prompt)
    }
}

/// Translation-path `(system_prompt, user_prompt)` assembly — shared by both
/// LLM clients like polish. `target_language` is the sole output-language
/// constraint; OutputLanguagePreference is forced to Auto here so a UI
/// preference (e.g. ja) can't conflict with target_language (e.g. en).
#[allow(clippy::too_many_arguments)]
pub fn assemble_polish_system_prompt(
    style_system_prompt: &str,
    hotwords: &[String],
    working_languages: &[String],
    chinese_script_preference: ChineseScriptPreference,
    output_language_preference: OutputLanguagePreference,
    front_app: Option<&str>,
    cursor_context: Option<&str>,
    has_prior_turns: bool,
) -> PolishSystemPromptAssembly {
    // Preview has no ASR candidate; retain the explicitly supplied dictionary.
    let (effective_system_prompt, _) = compose_polish_prompts_with_hotwords(
        "",
        PolishMode::Light,
        hotwords,
        style_system_prompt,
        working_languages,
        chinese_script_preference,
        output_language_preference,
        front_app,
        cursor_context,
        has_prior_turns,
        false,
    );
    let context_premise = context_premise(
        working_languages,
        chinese_script_preference,
        output_language_preference,
        front_app,
    )
    .unwrap_or_default();
    let hotword_block = compose_hotword_block_preview(hotwords);
    let history_instruction = if has_prior_turns {
        prompts::polish_context_instruction().to_string()
    } else {
        String::new()
    };
    let includes_hotword_block = !hotword_block.is_empty();
    let includes_context_premise = !context_premise.is_empty();
    PolishSystemPromptAssembly {
        context_premise,
        hotword_block,
        history_instruction,
        effective_system_prompt,
        includes_context_premise,
        includes_hotword_block,
        includes_history_instruction: has_prior_turns,
    }
}

pub fn compose_translate_prompts(
    raw_text: &str,
    target_language: &str,
    working_languages: &[String],
    chinese_script_preference: ChineseScriptPreference,
    front_app: Option<&str>,
) -> (String, String) {
    let mut system_prompt = prompts::translate_system_prompt(target_language);
    if let Some(premise) = context_premise(
        working_languages,
        chinese_script_preference,
        OutputLanguagePreference::Auto,
        front_app,
    ) {
        system_prompt = format!("{}\n\n{}", premise, system_prompt);
    }
    let user_prompt = prompts::user_prompt(raw_text);
    (system_prompt, user_prompt)
}

/// System prompt assembly for selection voice QA. Shared by both LLM clients.
pub fn compose_qa_system_prompt(
    working_languages: &[String],
    chinese_script_preference: ChineseScriptPreference,
    output_language_preference: OutputLanguagePreference,
    front_app: Option<&str>,
) -> String {
    let mut system_prompt = prompts::qa_system_prompt();
    if let Some(premise) = context_premise(
        working_languages,
        chinese_script_preference,
        output_language_preference,
        front_app,
    ) {
        system_prompt = format!("{}\n\n{}", premise, system_prompt);
    }
    system_prompt
}

mod latin_hints;

/// Deterministic LLM-only vocabulary projection. ASR keeps its separate word list.
/// Count the exact rendered list, including "- " and inter-entry newlines.
pub(crate) fn select_relevant_hotwords(raw_text: &str, hotwords: &[String]) -> Vec<String> {
    let raw = raw_text.nfc().collect::<String>().to_ascii_lowercase();
    let mut seen = std::collections::HashSet::new();
    let mut selected = Vec::new();
    let mut chars = 0;
    let mut near_candidates = Vec::new();
    for word in hotwords {
        if selected.len() == 200 {
            break;
        }
        let word: String = word.trim().nfc().collect();
        if word.is_empty() || word.chars().any(char::is_control) || !seen.insert(word.clone()) {
            continue;
        }
        let needle = word.to_ascii_lowercase();
        let starts_han = needle.chars().next().is_some_and(is_han);
        let ends_han = needle.chars().next_back().is_some_and(is_han);
        let related = raw.match_indices(&needle).any(|(offset, _)| {
            (starts_han || left_term_boundary(&raw[..offset]))
                && (ends_han || right_term_boundary(&raw[offset + needle.len()..]))
        });
        let cost = word.chars().count() + 2 + usize::from(!selected.is_empty());
        if related && chars + cost <= 4000 {
            chars += cost;
            selected.push(word);
        } else if !related && word.chars().count() <= 32 {
            near_candidates.push((word, needle));
        }
    }
    // A learned spelling must still be available when ASR misses a character.
    // Keep exact matches first; add at most eight close, bounded candidates.
    if selected.len() == 200 || chars >= 3996 || near_candidates.is_empty() {
        return selected;
    }
    let mut tokens = Vec::new();
    let mut token_start = None;
    for (offset, ch) in raw.char_indices().chain(std::iter::once((raw.len(), ' '))) {
        if technical_word_char(ch) {
            token_start.get_or_insert(offset);
        } else if let Some(start) = token_start.take() {
            let token = &raw[start..offset];
            if (4..=32).contains(&token.len())
                && token.bytes().all(|c| c.is_ascii_alphabetic())
                && left_term_boundary(&raw[..start])
                && right_term_boundary(&raw[offset..])
                && tokens.len() < 128
                && !selected.iter().any(|word| word.eq_ignore_ascii_case(token))
            {
                tokens.push(token.as_bytes());
            }
        }
    }
    let han_lengths: std::collections::HashSet<usize> = near_candidates
        .iter()
        .filter_map(|(_, needle)| {
            let len = needle.chars().count();
            ((2..=6).contains(&len) && needle.chars().all(is_han)).then_some(len)
        })
        .collect();
    let raw_chars: Vec<char> = raw.chars().take(4096).collect();
    let exact_han: std::collections::HashSet<Vec<char>> = selected
        .iter()
        .filter(|word| word.chars().all(is_han))
        .map(|word| word.chars().collect())
        .collect();
    let mut han_signatures = std::collections::HashSet::new();
    for len in han_lengths {
        for window in raw_chars.windows(len) {
            if exact_han.contains(window)
                || !window.iter().all(|c| is_han(*c))
                || window
                    .iter()
                    .any(|c| matches!(c, '不' | '没' | '未' | '无' | '非'))
            {
                continue;
            }
            for i in 0..len {
                let mut key = window.to_vec();
                key[i] = '\0';
                han_signatures.insert(key);
            }
        }
    }
    let mut added = 0;
    for (word, needle) in &near_candidates {
        if added == 8 || selected.len() == 200 {
            break;
        }
        let ascii =
            (4..=32).contains(&needle.len()) && needle.bytes().all(|c| c.is_ascii_alphabetic());
        let nearby = if ascii {
            tokens
                .iter()
                .any(|token| one_spelling_error(needle.as_bytes(), token))
        } else {
            let chars: Vec<char> = needle.chars().collect();
            let semantic = [
                "不", "没", "未", "无", "非", "昨天", "今天", "明天", "可能", "必须", "可以",
                "应该", "之前", "之后",
            ];
            (2..=6).contains(&chars.len())
                && chars.iter().all(|c| is_han(*c))
                && !semantic.iter().any(|word| needle.contains(word))
                && (0..chars.len()).any(|i| {
                    let mut key = chars.clone();
                    key[i] = '\0';
                    han_signatures.contains(&key)
                })
        };
        let cost = word.chars().count() + 2 + usize::from(!selected.is_empty());
        if nearby && chars + cost <= 4000 {
            chars += cost;
            selected.push(word.clone());
            added += 1;
        }
    }
    // ASR can split or misspell a technical name by more than one character.
    // These are candidates only, after exact and single-error matches, sharing
    // their eight-word budget. The model still decides from the full context.
    let latin_windows = latin_hints::windows(&raw);
    let mut spelling_checks = latin_hints::MAX_DISTANCE_CHECKS;
    for (word, needle) in near_candidates {
        if added == 8 || selected.len() == 200 {
            break;
        }
        if selected.contains(&word)
            || !latin_hints::matches(&needle, &latin_windows, &mut spelling_checks)
        {
            continue;
        }
        let cost = word.chars().count() + 2 + usize::from(!selected.is_empty());
        if chars + cost <= 4000 {
            chars += cost;
            selected.push(word);
            added += 1;
        }
    }
    selected
}
fn one_spelling_error(a: &[u8], b: &[u8]) -> bool {
    if a.len() == b.len() {
        return a.iter().zip(b).filter(|(a, b)| a != b).count() == 1;
    }
    if a.len().abs_diff(b.len()) != 1 || a.first() != b.first() || a.last() != b.last() {
        return false;
    }
    let (long, short) = if a.len() > b.len() { (a, b) } else { (b, a) };
    let (mut i, mut j, mut skipped) = (0, 0, false);
    while i < long.len() && j < short.len() {
        if long[i] == short[j] {
            i += 1;
            j += 1;
        } else if skipped {
            return false;
        } else {
            skipped = true;
            i += 1;
        }
    }
    true
}

fn is_han(ch: char) -> bool {
    matches!(ch as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x323AF)
}
fn technical_word_char(ch: char) -> bool {
    !is_han(ch) && (ch.is_alphanumeric() || matches!(ch, '_' | '+' | '#'))
}
fn left_term_boundary(before: &str) -> bool {
    let mut chars = before.chars().rev();
    match chars.next() {
        Some(ch) if technical_word_char(ch) => false,
        Some('.' | '@') => false,
        Some('-' | '/') => !chars.next().is_some_and(technical_word_char),
        _ => true,
    }
}
fn right_term_boundary(after: &str) -> bool {
    let mut chars = after.chars();
    match chars.next() {
        Some(ch) if technical_word_char(ch) => false,
        // A sentence-ending dot is a delimiter; a dot within React.js is not.
        Some('.' | '-' | '/' | '@') => !chars.next().is_some_and(technical_word_char),
        _ => true,
    }
}

/// Dictionary data for the user's explicit placeholder. The editable Prompt
/// owns correction rules; an empty relevant dictionary contributes no examples
/// or hidden instructions. Preview and requests use this same representation.
pub fn build_hotword_block(hotwords: &[String]) -> String {
    hotwords
        .iter()
        .map(|word| word.trim())
        .filter(|word| !word.is_empty())
        .map(|word| format!("- {word}"))
        .collect::<Vec<_>>()
        .join("\n")
}

mod vibehub;

/// Expand catalog and dictionary only at their explicit placeholders. Expand
/// hotwords last so user dictionary entries can never trigger catalog insertion.
pub fn compose_system_prompt(style_system_prompt: &str, hotwords: &[String]) -> String {
    style_system_prompt
        .replace(vibehub::PLACEHOLDER, vibehub::names())
        .replace(
            crate::style_packs::HOTWORDS_PLACEHOLDER,
            &build_hotword_block(hotwords),
        )
}

fn compose_system_prompt_for_input(
    style_system_prompt: &str,
    hotwords: &[String],
    raw_text: &str,
) -> String {
    if raw_text.trim().is_empty() {
        return compose_system_prompt(style_system_prompt, hotwords);
    }
    let relevant = vibehub::relevant_catalog(raw_text);
    let catalog_block = if relevant.is_empty() {
        vibehub::EMPTY_CATALOG_NOTE
    } else {
        &relevant
    };
    style_system_prompt
        .replace(vibehub::PLACEHOLDER, catalog_block)
        .replace(
            crate::style_packs::HOTWORDS_PLACEHOLDER,
            &build_hotword_block(hotwords),
        )
}

pub fn compose_hotword_block_preview(hotwords: &[String]) -> String {
    // The Style Pack settings preview uses the exact same text as the system
    // prompt, avoiding "one thing in settings, another sent to the LLM".
    // An empty dictionary contributes an empty block.
    build_hotword_block(hotwords)
}

#[cfg(test)]
mod translation_stream_tests {
    use super::*;

    #[test]
    fn translation_stream_filters_source_and_split_markers() {
        let mut stream = PolishTranslationStream::default();
        assert_eq!(stream.push(POLISH_TRANSLATE_SRC_MARKER), "");
        assert_eq!(stream.push("\n风格化源文\n[[OPENLESS_TRANS"), "");
        assert_eq!(stream.push("LATION]]\n \t你好"), "你好");
        assert_eq!(stream.push(" \n"), "");
        assert_eq!(stream.push("  world🙂\n"), " \n  world🙂");
        assert_eq!(stream.push(" \t"), "");
    }

    #[test]
    fn translation_stream_matches_final_text_at_every_character_boundary() {
        let raw = format!("{POLISH_TRANSLATE_SRC_MARKER}\n源文🙂\n{POLISH_TRANSLATE_TGT_MARKER}\n  Hello 🌍\n- 第二行\n\t");
        let expected = split_polish_translate_output(&raw).unwrap().1;
        for boundary in raw.char_indices().map(|(index, _)| index) {
            let mut stream = PolishTranslationStream::default();
            let mut output = stream.push(&raw[..boundary]);
            output.push_str(&stream.push(&raw[boundary..]));
            assert_eq!(output, expected, "split at byte {boundary}");
        }
        let mut stream = PolishTranslationStream::default();
        let output: String = raw.chars().map(|ch| stream.push(&ch.to_string())).collect();
        assert_eq!(output, expected);
    }

    #[test]
    fn translation_stream_without_target_marker_never_publishes_source() {
        let mut stream = PolishTranslationStream::default();
        assert!(stream.push("源文正文").is_empty());
        assert!(stream.push("[[OPENLESS_TRANSLATIO").is_empty());
    }

    #[test]
    fn voice_edit_input_uses_editplan_user_framing() {
        let input = "<draft>\nhello\n</draft>\n\n<instruction>\n改成列表\n</instruction>";
        let (_system, user) = compose_polish_prompts_for_input(
            input,
            PolishMode::Light,
            &[],
            "EDITPLAN SYSTEM",
            &[],
            ChineseScriptPreference::Auto,
            OutputLanguagePreference::Auto,
            None,
            None,
            false,
            true,
        );
        assert!(user.contains("EditPlan"));
        assert!(!user.contains("只输出整理后的文本正文"));
        assert!(user.contains("<draft>"));
        assert!(user.contains("<instruction>"));
        assert!(user.contains(prompts::voice_edit_injection_defense()));
    }
}

#[cfg(test)]
mod literal_placeholder_tests {
    use super::*;
    #[test]
    fn casual_speech_omits_full_vibehub_catalog_while_software_requests_inject_compact_matches() {
        let default_prompt = include_str!("prompts/voice_default.md");
        // Everyday apps stay completely free of VibeCoding hints.
        for (app, text) in [
            (None, "下班后我要去超市买点水果。"),
            (Some("WeChat"), "帮我把文件发一下，顺便告诉小周我晚点到。"),
            (Some("Lark"), "数据加载时先画几块灰色占位"),
            (Some("Mail"), "把用户的完整流程跑一遍。"),
        ] {
            let (system, user) = compose_polish_prompts(
                text,
                PolishMode::Structured,
                &[],
                default_prompt,
                &[],
                ChineseScriptPreference::Auto,
                OutputLanguagePreference::Auto,
                app,
                None,
                false,
            );
            assert!(!system.contains(vibehub::names()));
            assert!(!system.contains("{{VIBEHUB_TERMS}}"));
            assert!(!system.contains("VibeCoding 术语参考"));
            assert!(!system.contains("Skeleton"));
            assert!(!system.contains("End-to-End"));
            assert!(!user.contains(vibehub::names()));
        }

        // Coding apps get compact, bounded VibeCoding hints only when matched.
        for (app, raw, expected) in [
            ("Cursor", "数据加载时先画几块灰色占位", "Skeleton"),
            (
                "Visual Studio Code",
                "我想让消息图标右上角显示一个小红数字，表示还有几条没读。",
                "Badge",
            ),
            ("Ghostty", "把用户的完整流程跑一遍。", "End-to-End"),
        ] {
            let (system, _) = compose_polish_prompts(
                raw,
                PolishMode::Structured,
                &[],
                default_prompt,
                &[],
                ChineseScriptPreference::Auto,
                OutputLanguagePreference::Auto,
                Some(app),
                None,
                false,
            );
            assert!(system.contains("VibeCoding 术语参考"), "{app}: missing block");
            assert!(system.contains(expected), "{app}/{raw}: expected {expected}");
            assert!(!system.contains(vibehub::names()));
        }

        assert!(is_coding_app(Some("Cursor")));
        assert!(is_coding_app(Some("iTerm2")));
        assert!(is_coding_app(Some("Codex")));
        assert!(!is_coding_app(Some("WeChat")));
        assert!(!is_coding_app(Some("Lark")));
        assert!(!is_coding_app(None));

        assert!(
            vibehub::candidates("我想让消息图标右上角显示一个小红数字，表示还有几条没读。")[0]
                .contains("Badge")
        );
        assert!(vibehub::candidates("把用户的完整流程跑一遍。")[0].contains("End-to-End"));
        assert!(vibehub::candidates("下班后我要去超市买点水果。").is_empty());

        let preview = compose_system_prompt("{{VIBEHUB_TERMS}}", &[]);
        for term in [
            "Skeleton",
            "WebSocket",
            "Persona",
            "Contract Testing",
            "Semantic Versioning",
            "RAG",
            "Worktree",
            "Glassmorphism",
        ] {
            assert!(preview.contains(term), "missing catalog entry: {term}");
        }
        assert!(!compose_system_prompt(default_prompt, &[]).contains("Skeleton"));
        assert_eq!(
            compose_system_prompt("{{HOTWORDS}}", &["{{VIBEHUB_TERMS}}".into()]),
            "- {{VIBEHUB_TERMS}}"
        );
    }

    #[test]
    fn hotword_placeholder_is_only_the_dictionary_data_not_hidden_rules() {
        assert_eq!(build_hotword_block(&[]), "");
        assert_eq!(
            build_hotword_block(&[" Codex ".into(), "Open AI".into()]),
            "- Codex\n- Open AI"
        );
    }
    #[test]
    fn missing_hotwords_placeholder_preserves_user_prompt_exactly() {
        let source = "用户规则 {{OTHER}}\n  ";
        assert_eq!(compose_system_prompt(source, &["Codex".into()]), source);
    }
    #[test]
    fn only_exact_hotwords_placeholders_are_replaced() {
        let source = "{{HOTWORDS}} / {{ HOTWORDS }} / {{OTHER}} / {{HOTWORDS}}\n";
        let block = build_hotword_block(&["Codex".into()]);
        assert_eq!(
            compose_system_prompt(source, &["Codex".into()]),
            format!("{block} / {{{{ HOTWORDS }}}} / {{{{OTHER}}}} / {block}\n")
        );
    }
}

#[cfg(test)]
mod relevant_hotword_tests {
    use super::*;

    #[test]
    fn mixed_speech_confusions_recall_only_dictionary_candidates() {
        let words = [
            "GitHub",
            "Typeless",
            "Tauri",
            "Codex",
            "Claude Code",
            "DeepSeek",
            "WebSocket",
            "useEffect",
            "worktree",
            "macOS",
        ]
        .map(str::to_owned);
        // Synthetic regressions from the supplied confusion pairs. These are
        // not claimed to be the missing S08/M01..M05 WAV transcriptions.
        for (raw, expected) in [
            (
                "用 gtop 提交，choless 输入，tory 打包",
                vec!["GitHub", "Typeless", "Tauri"],
            ),
            ("用 codeux 和 cloud code 检查", vec!["Codex", "Claude Code"]),
            ("deepse the 请求", vec!["DeepSeek"]),
            ("weve socket time", vec!["WebSocket"]),
            ("use effect 和 work tree", vec!["useEffect", "worktree"]),
            (
                "m OS 上用 type less 和 git hub",
                vec!["macOS", "Typeless", "GitHub"],
            ),
            ("deep s 和 codeux", vec!["DeepSeek", "Codex"]),
        ] {
            let selected = select_relevant_hotwords(raw, &words);
            for word in expected {
                assert!(
                    selected.iter().any(|candidate| candidate == word),
                    "{raw}: missing {word}, got {selected:?}"
                );
            }
        }
        assert!(select_relevant_hotwords("今天天气很好", &words).is_empty());
        assert!(select_relevant_hotwords("gtop tory", &[]).is_empty());
        assert_eq!(
            select_relevant_hotwords("这个react hooks的问题，先开一个work tree修复。", &words),
            vec!["worktree"]
        );
    }

    fn request_block(raw: &str, words: &[String]) -> String {
        let (system, _) = compose_polish_prompts(
            raw,
            PolishMode::Structured,
            words,
            "{{HOTWORDS}}",
            &[],
            ChineseScriptPreference::Auto,
            OutputLanguagePreference::Auto,
            None,
            None,
            false,
        );
        system
            .strip_suffix(&format!("\n\n{}", prompts::polish_injection_defense()))
            .unwrap()
            .to_owned()
    }

    #[test]
    fn learned_terms_are_available_for_near_miss_transcriptions_without_version_changes() {
        let words = ["Codex", "GPT4", "React", "GitHub"].map(str::to_owned);
        assert!(request_block("请用 codx 检查代码", &words).contains("- Codex"));
        assert_eq!(request_block("GPT5 Reacts GitHubber", &words), "");
        assert_eq!(
            request_block("转变今天", &["不变".into(), "昨天".into()]),
            ""
        );
        let chinese = ["转录", "词典"].map(str::to_owned);
        assert!(request_block("检查这次转路结果", &chinese).contains("- 转录"));
    }

    #[test]
    fn near_miss_hints_are_bounded_and_exact_terms_keep_priority() {
        let mut words: Vec<String> = (b'a'..=b'z')
            .filter(|letter| *letter != b'd')
            .map(|letter| format!("Co{}ex", letter as char))
            .collect();
        words.push("GitHub".into());
        let block = request_block("GitHub codex", &words);
        assert!(block.starts_with("- GitHub\n"));
        assert_eq!(block.lines().count(), 9);
    }

    #[test]
    fn expanded_spelling_hints_share_the_existing_eight_candidate_budget() {
        let mut words: Vec<String> = (b'a'..=b'z')
            .map(|letter| format!("DeepSeek{}", letter as char))
            .collect();
        words.push("GitHub".into());
        let block = request_block("deep sea GitHub", &words);
        assert!(block.starts_with("- GitHub\n"));
        assert_eq!(block.lines().count(), 9);
    }

    #[test]
    fn split_and_nearby_technical_spellings_recall_dictionary_without_rewriting_input() {
        let words = ["Claude Code", "DeepSeek", "SenseVoice"].map(str::to_owned);
        assert_eq!(
            request_block(
                "用 cloud code 写前端，deep sea 整理，Sense voice 转录。",
                &words
            ),
            "- Claude Code\n- DeepSeek\n- SenseVoice"
        );
        assert_eq!(request_block("Deep sig负责整理", &words), "- DeepSeek");
        assert_eq!(request_block("Deep S", &words), "- DeepSeek");
        assert_eq!(request_block("KO VO HS", &words), "");
        assert_eq!(
            request_block(
                "cloud.code@example.com /tmp/deep_sea SenseVoiceClient",
                &words
            ),
            ""
        );
    }

    #[test]
    fn large_nearby_dictionary_does_not_hide_exact_compacted_spellings() {
        let mut words: Vec<String> = (0..10_000)
            .map(|mut index| {
                let mut suffix = String::new();
                for _ in 0..7 {
                    suffix.push((b'a' + (index % 26) as u8) as char);
                    index /= 26;
                }
                format!("Deep{suffix}")
            })
            .collect();
        words.push("Sense Voice".into());
        assert_eq!(
            request_block("deepzzzzzzzz SenseVoice", &words),
            "- Sense Voice"
        );
    }

    #[test]
    fn ten_thousand_dictionary_terms_send_only_related_terms_in_stable_order() {
        let words: Vec<_> = (0..10_000).map(|i| format!("term{i:05}")).collect();
        assert_eq!(
            request_block("TERM09999 and term00007", &words),
            "- term00007\n- term09999"
        );
        assert_eq!(request_block("unrelated spoken words", &words), "");
        assert_eq!(request_block("", &words), "");
    }

    #[test]
    fn relevance_uses_nfc_ascii_case_and_complete_technical_terms_or_chinese_substrings() {
        let words = [
            " GitHub ",
            "github",
            "git",
            "C",
            "C++",
            ".NET",
            "NET",
            "React",
            "React.js",
            "Cafe\u{301}",
            "Café",
            "火山引擎",
            "山引",
            "没说过",
        ]
        .map(str::to_owned);
        assert_eq!(
            request_block(
                "用github、C++、.net、React.js 和 Café，连接火山引擎。",
                &words
            ),
            "- GitHub\n- github\n- C++\n- .NET\n- React.js\n- Café\n- 火山引擎\n- 山引"
        );
        assert_eq!(
            request_block("GitHubber C++17 NETwork foo.NET React.jsExtra", &words),
            ""
        );
        assert_eq!(
            request_block("GitHub. C++.", &words),
            "- GitHub\n- github\n- C++"
        );
    }

    #[test]
    fn request_hotword_block_caps_entries_and_counts_separators_in_character_budget() {
        let words: Vec<_> = (0..210).map(|i| format!("term{i:05}")).collect();
        let block = request_block(&words.join(" "), &words);
        assert_eq!(block.lines().count(), 200);
        assert!(block.ends_with("term00199"));
        let mut long: Vec<_> = (0..39)
            .map(|i| format!("z{i:03}{}", "x".repeat(94)))
            .collect();
        long.push(format!("last{}", "y".repeat(55)));
        long.push("extra".into());
        let block = request_block(&long.join(" "), &long);
        assert_eq!(block.chars().count(), 4000);
        assert_eq!(block.lines().count(), 40);
        assert!(block.ends_with(&long[39]));
        assert!(!block.contains("extra"));
        // Skip a term that cannot fit whole; a later short related term still fits.
        let mut overlong = vec!["a".repeat(4000)];
        overlong.push("short".into());
        assert_eq!(request_block(&overlong.join(" "), &overlong), "- short");
    }

    #[test]
    fn preview_and_literal_placeholder_contract_remain_independent_of_an_asr_input() {
        let words = vec!["Codex".into(), "未出现".into()];
        let preview = assemble_polish_system_prompt(
            "A{{HOTWORDS}} {{OTHER}}",
            &words,
            &[],
            ChineseScriptPreference::Auto,
            OutputLanguagePreference::Auto,
            None,
            None,
            false,
        );
        assert!(preview
            .effective_system_prompt
            .starts_with("A- Codex\n- 未出现 {{OTHER}}"));
        let (system, _) = compose_polish_prompts(
            "Codex",
            PolishMode::Structured,
            &words,
            "unchanged {{OTHER}}",
            &[],
            ChineseScriptPreference::Auto,
            OutputLanguagePreference::Auto,
            None,
            None,
            false,
        );
        assert!(system.starts_with("unchanged {{OTHER}}\n\n"));
    }
}
