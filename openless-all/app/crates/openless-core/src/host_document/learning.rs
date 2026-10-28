//! Conservative automatic word collection; never installs global replacements.
use super::{EditPair, LearnedRule};
pub fn learning_contains_sensitive_context(edit: &EditPair) -> bool {
    let surrounding = format!(
        "{}{}{}{}",
        edit.before, edit.source, edit.target, edit.after
    )
    .to_lowercase();
    [
        "password",
        "passwd",
        "secret",
        "token",
        "api key",
        "api_key",
        "apikey",
        "bearer ",
        "sk-",
        "ghp_",
        "github_pat_",
        "密码",
        "密钥",
        "验证码",
        "身份证",
        "银行卡",
        "手机号",
        "邮箱",
        "www.",
        "://",
        "@",
    ]
    .iter()
    .any(|marker| surrounding.contains(marker))
}
pub fn automatic_learning_is_safe(edit: &EditPair, rule: &LearnedRule) -> bool {
    if learning_contains_sensitive_context(edit)
        || rule
            .pattern
            .chars()
            .count()
            .min(rule.replacement.chars().count())
            < 2
        || rule
            .pattern
            .chars()
            .count()
            .max(rule.replacement.chars().count())
            > 32
        || edit.source.split_whitespace().count() > 1
        || edit.target.split_whitespace().count() > 1
    {
        return false;
    }
    let a = rule.pattern.to_lowercase();
    let b = rule.replacement.to_lowercase();
    let identifier = |s: &str| {
        s.chars().any(|c| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    };
    if identifier(&a) && identifier(&b) {
        if a.chars().filter(char::is_ascii_digit).collect::<String>()
            != b.chars().filter(char::is_ascii_digit).collect::<String>()
        {
            return false;
        }
        let max_distance = (a.len().max(b.len()) / 4).max(1);
        return distance(&a, &b) <= max_distance;
    }
    let han = |c: char| matches!(c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff);
    let old: Vec<_> = a.chars().collect();
    let new: Vec<_> = b.chars().collect();
    let semantic_words = [
        "不", "没", "必须", "可以", "可能", "应该", "昨天", "今天", "明天", "之前", "之后", "现在",
    ];
    old.len() >= 2
        && old.len() <= 6
        && old.len() == new.len()
        && old.iter().chain(&new).all(|c| han(*c))
        && old.iter().zip(&new).filter(|(a, b)| a != b).count() == 1
        && !semantic_words
            .iter()
            .any(|word| a.contains(word) || b.contains(word))
}
fn distance(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.bytes().enumerate() {
        let previous = row.clone();
        row[0] = i + 1;
        for (j, y) in b.bytes().enumerate() {
            row[j + 1] = (previous[j + 1] + 1)
                .min(row[j] + 1)
                .min(previous[j] + usize::from(x != y));
        }
    }
    row[b.len()]
}
#[cfg(test)]
mod tests {
    use super::*;
    fn candidate(old: &str, new: &str) -> (EditPair, LearnedRule) {
        (
            EditPair {
                source: old.into(),
                target: new.into(),
                before: String::new(),
                after: String::new(),
            },
            LearnedRule {
                pattern: old.into(),
                replacement: new.into(),
            },
        )
    }
    #[test]
    fn word_spelling_and_cjk_typos_are_eligible() {
        for (a, b) in [("codx", "Codex"), ("ZIP", "VIP"), ("转路", "转录")] {
            let (e, r) = candidate(a, b);
            assert!(automatic_learning_is_safe(&e, &r));
        }
    }
    #[test]
    fn rewrites_numbers_negation_and_sensitive_values_are_not_auto_saved() {
        for (a, b) in [
            ("喜欢", "讨厌"),
            ("昨天", "今天"),
            ("可以用", "不可以用"),
            ("我想先做登录", "先别做这个了"),
            ("first phrase", "second phrase"),
            ("123", "124"),
            ("GPT4", "GPT5"),
            ("codx", "sk-secret"),
        ] {
            let (e, r) = candidate(a, b);
            assert!(!automatic_learning_is_safe(&e, &r));
        }
        let (mut edit, rule) = candidate("codx", "Codex");
        edit.before = "API Key: ".into();
        assert!(learning_contains_sensitive_context(&edit));
        assert!(!automatic_learning_is_safe(&edit, &rule));
    }
}
