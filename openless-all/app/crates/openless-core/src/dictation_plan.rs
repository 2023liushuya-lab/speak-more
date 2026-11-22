//! Internal draft plans never cross the text insertion seam as JSON.

use serde::Deserialize;

const INVALID: &str = "invalid_dictation_plan";
pub const CONTRACT: &str = include_str!("prompts/dictation_plan.md");

/// Only the unmodified product default participates. Custom rules, selection
/// editing and translation keep their existing plain-text protocol.
pub fn accepts(context: &crate::dictation_context::DictationContext) -> bool {
    let polish = &context.polish;
    polish.mode == crate::types::PolishMode::Structured
        && !polish.translation_active
        && !polish.edit_plan_input
        && !polish.selection_input
        && polish.style_system_prompt.trim() == include_str!("prompts/voice_default.md").trim()
}

pub fn transport_prompt(style: &str) -> String {
    format!("{style}\n\n{CONTRACT}")
}

/// Called after the ordinary context/defense composition so the body and wire
/// format cannot contradict each other. The transcript envelope stays escaped.
pub fn prepare_envelopes(system: String, user: String) -> (String, String) {
    (
        format!("{system}\n\n{CONTRACT}"),
        user.replace(
            "整理结果会被原样插入到当前 app 的光标位置。",
            "应用会落实成稿计划后插入正文。",
        )
        .replace("只输出整理后的文本正文。", "只返回规定的 JSON 成稿计划。"),
    )
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Layout {
    Paragraphs,
    Bullets,
    Steps,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    layout: Layout,
    items: Vec<Item>,
    #[serde(default)]
    edits: Vec<Edit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    id: usize,
    #[serde(default)]
    topic: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Edit {
    Replace { id: usize, text: String },
    Remove { id: usize },
    Restore { id: usize },
}

pub fn render(response: &str) -> Result<String, &'static str> {
    render_plan(response, None)
}

fn render_plan(response: &str, transcript: Option<&str>) -> Result<String, &'static str> {
    // Bound untrusted provider output before parsing and never log its contents.
    if response.len() > 512 * 1024 {
        return Err(INVALID);
    }
    let trimmed = response.trim();
    let json = trimmed
        .strip_prefix("```")
        .and_then(|text| {
            let text = text.strip_prefix("json").unwrap_or(text);
            text.strip_prefix("\r\n")
                .or_else(|| text.strip_prefix('\n'))
        })
        .and_then(|text| text.strip_suffix("```"))
        .unwrap_or(trimmed);
    let mut plan: Plan = serde_json::from_str(json).map_err(|_| INVALID)?;
    if plan.items.is_empty() || plan.items.len() > 256 || plan.edits.len() > 512 {
        return Err(INVALID);
    }
    let mut previous_id = None;
    for (index, item) in plan.items.iter_mut().enumerate() {
        let valid_id = if plan.edits.is_empty() {
            previous_id.is_none_or(|previous| item.id > previous)
        } else {
            item.id == index + 1
        };
        if !valid_id || item.topic.len() > 512 {
            return Err(INVALID);
        }
        previous_id = Some(item.id);
        item.topic = item.topic.replace(['\n', '\r'], " ");
        validate_text(&item.text)?;
    }
    let mut current: Vec<Option<String>> = plan
        .items
        .iter()
        .map(|item| Some(item.text.trim().to_owned()))
        .collect();
    for edit in plan.edits {
        let id = match &edit {
            Edit::Replace { id, .. } | Edit::Remove { id } | Edit::Restore { id } => *id,
        };
        let slot = id
            .checked_sub(1)
            .filter(|index| *index < current.len())
            .ok_or(INVALID)?;
        match edit {
            Edit::Replace { text, .. } => {
                validate_text(&text)?;
                current[slot] = Some(text.trim().to_owned());
            }
            Edit::Remove { .. } => current[slot] = None,
            Edit::Restore { .. } => current[slot] = Some(plan.items[slot].text.trim().to_owned()),
        }
    }
    let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
    for (item, text) in plan
        .items
        .iter()
        .zip(current)
        .filter_map(|(item, text)| text.map(|text| (item, text)))
    {
        let topic = item.topic.trim();
        if plan.layout == Layout::Bullets && !topic.is_empty() {
            if let Some((_, items)) = groups.iter_mut().find(|(key, _)| *key == topic) {
                items.push(text);
                continue;
            }
        }
        groups.push((topic, vec![text]));
    }
    if groups.is_empty() {
        return Err(INVALID);
    }
    let grouped = groups.len() > 1 && groups.iter().any(|(_, items)| items.len() > 1);
    let mut number = 0;
    Ok(groups
        .into_iter()
        .map(|(topic, items)| {
            let body = items
                .into_iter()
                .map(|text| {
                    number += 1;
                    match plan.layout {
                        Layout::Paragraphs => text,
                        Layout::Bullets => format!("- {}", text.replace('\n', "\n  ")),
                        Layout::Steps => format!("{number}. {}", text.replace('\n', "\n   ")),
                    }
                })
                .collect::<Vec<_>>()
                .join(if plan.layout == Layout::Paragraphs {
                    "\n\n"
                } else {
                    "\n"
                });
            // Topics are grouping metadata, not permission to invent a title.
            // With a source transcript, only publish a title literally present
            // in it. Keep the grouping and every item's content either way.
            let spoken_topic = transcript.is_none_or(|source| source.contains(topic));
            if grouped && plan.layout == Layout::Bullets && !topic.is_empty() && spoken_topic {
                format!("{topic}：\n{body}")
            } else {
                body
            }
        })
        .collect::<Vec<_>>()
        .join(
            if (plan.layout == Layout::Bullets && grouped) || plan.layout == Layout::Paragraphs {
                "\n\n"
            } else {
                "\n"
            },
        ))
}

fn validate_text(text: &str) -> Result<(), &'static str> {
    if text.trim().is_empty()
        || text.len() > 128 * 1024
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
    {
        Err(INVALID)
    } else {
        Ok(())
    }
}

/// Prefer the original wording over an unsolicited translation. This narrowly
/// covers Latin-dominant source text turned predominantly into Chinese; it is
/// not a language detector or a substitute for semantic quality evaluation.
/// The default dictation policy preserves language; explicit translation and
/// custom styles never enter this path.
pub fn render_for_transcript(response: &str, transcript: &str) -> Result<String, &'static str> {
    let rendered = render_plan(response, Some(transcript))?;
    let latin = |text: &str| text.chars().filter(char::is_ascii_alphabetic).count();
    let cjk = |text: &str| {
        text.chars()
            .filter(|c| matches!(*c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff))
            .count()
    };
    let source_letters = transcript.chars().filter(|c| c.is_alphabetic()).count();
    if latin(transcript) >= 20
        && latin(transcript) * 5 >= source_letters * 4
        && cjk(transcript) == 0
        && cjk(&rendered) >= 8
        && cjk(&rendered) > latin(&rendered)
    {
        Ok(transcript.trim().to_owned())
    } else {
        Ok(complete_unambiguous_term(transcript, rendered))
    }
}

/// Small polishers sometimes copy a clear interaction request verbatim. Only
/// annotate a whole, affirmative request when both source and draft match.
/// Longer and revised requirements stay with the semantic polisher.
fn complete_unambiguous_term(source: &str, draft: String) -> String {
    use regex::Regex;
    use std::sync::LazyLock;

    static TERMS: LazyLock<[(Regex, &str); 2]> = LazyLock::new(|| {
        let hover_help = concat!(
            r"^(?:我希望|希望|请|我想让|需要)?(?:鼠标|光标)(?:移到|放到|放在|悬停在)",
            r"(?:这个|那个|下载|用户)?(?:按钮|图标|头像|名字)(?:上面|上)?",
            r"(?:时|的时候|后|就)[，, ]*(?:显示|展示|弹出)(?:一行|一小段|一段|一个)?",
            r"(?:简短的?)?(?:说明文字|说明|文字提示|提示文字)$",
        );
        let sticky_header = concat!(
            r"^(?:我希望|希望|请|我想让|需要)?(?:列表|表格)?(?:往下滚|向下滚动|滚动)",
            r"(?:列表|表格)?(?:时|的时候)[，, ]*(?:表头|表格标题行)",
            r"(?:还|仍然|始终|一直)?(?:留在|固定在)(?:顶部|上面)$",
        );
        [
            (Regex::new(hover_help).unwrap(), "Tooltip"),
            (Regex::new(sticky_header).unwrap(), "固定表头"),
        ]
    });

    fn body(text: &str) -> &str {
        text.trim().trim_end_matches(['。', '.', '！', '!'])
    }
    let body_end = body(&draft);
    for (pattern, term) in TERMS.iter() {
        if pattern.is_match(body(source)) && pattern.is_match(body_end) {
            return draft.replacen(body_end, &format!("{body_end}（{term}）"), 1);
        }
    }
    draft
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_interaction_terms_reach_the_draft_without_rewriting_ambiguous_or_quoted_text() {
        let draft = "鼠标移到头像上时显示一小段说明文字。";
        let table = "希望表格往下滚的时候表头还留在顶部。";
        for (source, text, expected) in [
            (
                draft,
                draft,
                "鼠标移到头像上时显示一小段说明文字（Tooltip）。",
            ),
            (
                table,
                table,
                "希望表格往下滚的时候表头还留在顶部（固定表头）。",
            ),
            ("昨天鼠标移到头像上时显示一小段说明文字。", draft, draft),
            ("照抄：鼠标移到头像上时显示一小段说明文字。", draft, draft),
            (
                draft,
                "显示文字提示（Tooltip）。",
                "显示文字提示（Tooltip）。",
            ),
            (
                "按钮点了要有点反馈。",
                "按钮点了要有点反馈。",
                "按钮点了要有点反馈。",
            ),
        ] {
            let plan = serde_json::json!({"layout":"paragraphs","items":[{"id":1,"text":text}]});
            assert_eq!(
                render_for_transcript(&plan.to_string(), source).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn unexpected_translation_preserves_english_source_but_allows_a_chinese_name() {
        let source =
            "Please update the README, keep the API names unchanged, and do not run deployment.";
        let translated = r#"{"layout":"paragraphs","items":[{"id":1,"topic":"","text":"请更新说明文档，保持接口名称不变，不要运行部署。"}],"edits":[]}"#;
        assert_eq!(render_for_transcript(translated, source).unwrap(), source);
        let named = translated.replace(
            "请更新说明文档，保持接口名称不变，不要运行部署。",
            "Please send the original README to 刘书雅, and do not deploy.",
        );
        assert!(render_for_transcript(&named, source)
            .unwrap()
            .contains("刘书雅"));
        assert!(render_for_transcript(
            translated,
            "请更新文档，不要部署。 含有 README 和 API 术语。"
        )
        .unwrap()
        .starts_with("请更新"));
    }

    #[test]
    fn replacement_removes_old_value_without_renumbering() {
        let plan = r#"{"layout":"bullets","items":[{"id":1,"topic":"a","text":"large button"},{"id":2,"topic":"b","text":"search"},{"id":3,"topic":"c","text":"retry"}],"edits":[{"op":"remove","id":2},{"op":"replace","id":3,"text":"pause and resume"}]}"#;
        assert_eq!(render(plan).unwrap(), "- large button\n- pause and resume");
    }

    #[test]
    fn nonadjacent_topics_merge_but_steps_keep_order() {
        let plan = r#"{"layout":"bullets","items":[{"id":1,"topic":"a","text":"A1"},{"id":2,"topic":"b","text":"B1"},{"id":3,"topic":"a","text":"A2"}],"edits":[]}"#;
        assert_eq!(render(plan).unwrap(), "a：\n- A1\n- A2\n\nb：\n- B1");
        assert_eq!(
            render(&plan.replace("bullets", "steps")).unwrap(),
            "1. A1\n2. B1\n3. A2"
        );
    }

    #[test]
    fn transcript_render_does_not_publish_invented_topic_headings() {
        let source = "我们用 Claude Code 写前端，DeepSeek 负责整理，SenseVoice 负责转录。请检查 Codex 的 worktree，再把 React Hooks 的修改提交到 GitHub。";
        let plan = r#"{"layout":"bullets","items":[{"id":1,"topic":"前端开发分工","text":"用 cloud code 写前端，Deep S 整理，Sense voice 转录。"},{"id":2,"topic":"待办","text":"检查 codex 的 VO。"},{"id":3,"topic":"待办","text":"把 react hooks 的修改提交到 GitHub。"}],"edits":[]}"#;
        assert_eq!(
            render_for_transcript(plan, source).unwrap(),
            "- 用 cloud code 写前端，Deep S 整理，Sense voice 转录。\n\n- 检查 codex 的 VO。\n- 把 react hooks 的修改提交到 GitHub。"
        );
    }

    #[test]
    fn transcript_render_preserves_spoken_topics_and_revision_protections() {
        let plan = r#"{"layout":"bullets","items":[{"id":1,"topic":"登录","text":"登录按钮放大。"},{"id":2,"topic":"词典","text":"词典支持导入。"},{"id":3,"topic":"登录","text":"登录失败别清空手机号。"}],"edits":[{"op":"replace","id":2,"text":"词典暂时不做导入。"}]}"#;
        assert_eq!(
            render_for_transcript(
                plan,
                "登录按钮放大，词典支持导入，登录失败别清空手机号。词典导入先不做。"
            )
            .unwrap(),
            "登录：\n- 登录按钮放大。\n- 登录失败别清空手机号。\n\n词典：\n- 词典暂时不做导入。"
        );
    }

    #[test]
    fn restore_uses_original_text_and_quotes_are_ordinary_content() {
        let plan = r#"{"layout":"paragraphs","items":[{"id":1,"topic":"","text":"quote: remove the second item"}],"edits":[{"op":"replace","id":1,"text":"temporary"},{"op":"remove","id":1},{"op":"restore","id":1}]}"#;
        assert_eq!(render(plan).unwrap(), "quote: remove the second item");
    }

    #[test]
    fn omitted_metadata_and_sparse_increasing_ids_are_accepted_without_edits() {
        let plan =
            r#"{"layout":"steps","items":[{"id":3,"text":"first"},{"id":9,"text":"second"}]}"#;
        assert_eq!(render(plan).unwrap(), "1. first\n2. second");
        assert_eq!(render(&plan.replace("9", "2")), Err(INVALID));
        assert_eq!(render(&plan.replace("9", "3")), Err(INVALID));
        let with_edit = plan.replace("}]}", "}],\"edits\":[{\"op\":\"remove\",\"id\":3}]}");
        assert_eq!(render(&with_edit), Err(INVALID));
    }

    #[test]
    fn json_and_plain_fences_accept_lf_and_crlf() {
        let plan = r#"{"layout":"paragraphs","items":[{"id":1,"text":"fixture"}]}"#;
        for language in ["json", ""] {
            for newline in ["\n", "\r\n"] {
                assert_eq!(
                    render(&format!("```{language}{newline}{plan}{newline}```")).unwrap(),
                    "fixture"
                );
            }
        }
        assert!(render(&format!("```javascript\n{plan}\n```")).is_err());
    }

    #[test]
    fn multiline_topics_are_flattened_before_grouping() {
        let plan = r#"{"layout":"bullets","items":[{"id":1,"topic":"a\nb\rc","text":"first"},{"id":2,"topic":"other","text":"second"},{"id":3,"topic":"a b c","text":"third"}]}"#;
        assert_eq!(
            render(plan).unwrap(),
            "a b c：\n- first\n- third\n\nother：\n- second"
        );
        let too_long = plan.replace("a\\nb\\rc", &"x".repeat(513));
        assert_eq!(render(&too_long), Err(INVALID));
    }

    #[test]
    fn malformed_or_ambiguous_plans_never_return_internal_json() {
        for plan in [
            "not json",
            "{}",
            r#"{"layout":"table","items":[],"edits":[]}"#,
            r#"{"layout":"bullets","items":[{"id":1,"topic":"","text":""}],"edits":[]}"#,
            r#"{"layout":"bullets","items":[{"id":1,"topic":"","text":"a"}],"edits":[{"op":"remove","id":2}]}"#,
            r#"{"layout":"bullets","items":[{"id":1,"topic":"","text":"a"},{"id":1,"topic":"","text":"b"}],"edits":[]}"#,
            r#"{"layout":"bullets","items":[{"id":1,"topic":"","text":"a"}],"edits":[{"op":"remove","id":1}]}"#,
        ] {
            assert!(render(plan).is_err(), "{plan}");
        }
    }
}
