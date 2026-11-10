//! Bounded temporary recognition hints; never rewrites the user's dictionary.
use super::super::DictionaryHotword;
use unicode_normalization::UnicodeNormalization;

const MAX_WORDS: usize = 128;
const MAX_WORD_BYTES: usize = 30;
const MAX_ENCODED_BYTES: usize = 3_000;

pub(super) fn temporary_hotwords(words: &[DictionaryHotword]) -> Option<String> {
    let mut selected = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut encoded_bytes = 0;
    for word in words {
        if !word.enabled || word.phrase.chars().any(char::is_control) {
            continue;
        }
        // Tencent's temporary list forbids spaces. A compact recognition alias
        // preserves all letters; the original spelling still reaches polishing.
        let phrase: String = word.phrase.nfc().filter(|ch| !ch.is_whitespace()).collect();
        if phrase.is_empty()
            || phrase.len() > MAX_WORD_BYTES
            || phrase
                .chars()
                .any(|ch| matches!(ch, ',' | '|' | '&' | '=' | '?' | '%' | '\\' | '/'))
            || !seen.insert(phrase.to_ascii_lowercase())
        {
            continue;
        }
        // A modest hint, rather than super-hotword/forced homophone replacement.
        let hint = format!("{phrase}|5");
        let cost = super::url_encode(&hint).len() + usize::from(!selected.is_empty()) * 3;
        if encoded_bytes + cost > MAX_ENCODED_BYTES {
            continue;
        }
        selected.push(hint);
        encoded_bytes += cost;
        if selected.len() == MAX_WORDS {
            break;
        }
    }
    (!selected.is_empty()).then(|| selected.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn enabled(phrase: impl Into<String>) -> DictionaryHotword {
        DictionaryHotword {
            phrase: phrase.into(),
            enabled: true,
        }
    }

    #[test]
    fn temporary_hints_skip_disabled_invalid_and_duplicate_entries() {
        let words = vec![
            enabled(" Claude Code "),
            enabled("ClaudeCode"),
            enabled("claudecode"),
            enabled("晴舟"),
            enabled("C++"),
            enabled("词|100"),
            enabled("a,b"),
            enabled("a&secretid=other"),
            enabled("private\ntext"),
            enabled(" "),
            enabled("甲".repeat(11)),
            DictionaryHotword {
                phrase: "Disabled".into(),
                enabled: false,
            },
        ];
        assert_eq!(
            temporary_hotwords(&words).as_deref(),
            Some("ClaudeCode|5,晴舟|5,C++|5")
        );
        assert!(temporary_hotwords(&[enabled("|100")]).is_none());
        assert!(temporary_hotwords(&[]).is_none());
    }

    #[test]
    fn temporary_hints_have_word_count_and_wire_size_bounds() {
        let words: Vec<_> = (0..150).map(|i| enabled(format!("word{i}"))).collect();
        let hints = temporary_hotwords(&words).unwrap();
        assert_eq!(hints.split(',').count(), 128);
        let words: Vec<_> = (0..128)
            .map(|i| enabled(format!("长名称用于边界校验{i}")))
            .collect();
        let hints = temporary_hotwords(&words).unwrap();
        assert!(super::super::url_encode(&hints).len() <= MAX_ENCODED_BYTES);
        assert!(hints.split(',').all(|item| item.ends_with("|5")));
    }
}
