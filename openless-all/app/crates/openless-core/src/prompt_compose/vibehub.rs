//! VibeHub topic, bilingual name, and local search keys from its public scenario.
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

const ROWS: &str = include_str!("../prompts/vibehub_catalog.tsv");
pub(super) const PLACEHOLDER: &str = "{{VIBEHUB_TERMS}}";
pub(super) const EMPTY_CATALOG_NOTE: &str = "（本次口述无匹配术语，按常规整理即可）";
const RELEVANT_CATALOG_MAX_ENTRIES: usize = 24;
const RELEVANT_CATALOG_MAX_CHARS: usize = 1200;

struct Catalog {
    topics: Vec<&'static str>,
    names: Vec<&'static str>,
    by_keyword: HashMap<&'static str, Vec<usize>>,
    by_name_keyword: HashMap<String, Vec<(usize, bool)>>,
    formatted: String,
}

fn tokenize_keywords(text: &str, mut on_token: impl FnMut(&str, bool)) {
    let mut previous: Option<char> = None;
    let mut latin = String::new();
    for ch in text.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_alphanumeric() {
            latin.push(ch.to_ascii_lowercase());
        } else if !latin.is_empty() {
            on_token(&latin, true);
            latin.clear();
        }
        if ('一'..='鿿').contains(&ch) {
            if let Some(first) = previous {
                let mut buf = [0; 8];
                let offset = first.encode_utf8(&mut buf).len();
                let end = offset + ch.encode_utf8(&mut buf[offset..]).len();
                if let Ok(bigram) = std::str::from_utf8(&buf[..end]) {
                    on_token(bigram, false);
                }
            }
            previous = Some(ch);
        } else {
            previous = None;
        }
    }
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let mut catalog = Catalog {
        topics: Vec::new(),
        names: Vec::new(),
        by_keyword: HashMap::new(),
        by_name_keyword: HashMap::new(),
        formatted: String::new(),
    };
    let mut last_topic = "";
    for row in ROWS.lines() {
        let mut fields = row.splitn(3, '\t');
        let topic = fields.next().unwrap();
        let name = fields.next().expect("term name");
        if topic != last_topic {
            if !catalog.formatted.is_empty() {
                catalog.formatted.push('\n');
            }
            catalog.formatted.push_str(topic);
            catalog.formatted.push('：');
            last_topic = topic;
        } else {
            catalog.formatted.push('；');
        }
        catalog.formatted.push_str(name);
        let index = catalog.names.len();
        catalog.topics.push(topic);
        catalog.names.push(name);
        for word in fields.next().expect("scenario keys").split_whitespace() {
            catalog.by_keyword.entry(word).or_default().push(index);
        }
        let mut seen_name_tokens = HashSet::new();
        tokenize_keywords(name, |token, is_ascii| {
            if seen_name_tokens.insert((token.to_owned(), is_ascii)) {
                catalog
                    .by_name_keyword
                    .entry(token.to_owned())
                    .or_default()
                    .push((index, is_ascii));
            }
        });
    }
    catalog
});

pub(super) fn names() -> &'static str {
    &CATALOG.formatted
}

pub(super) fn candidates(text: &str) -> Vec<&'static str> {
    let mut scores = vec![0usize; CATALOG.names.len()];
    let mut seen = HashSet::new();
    tokenize_keywords(text, |key, _| {
        if let Some((word, hits)) = CATALOG.by_keyword.get_key_value(key) {
            if seen.insert(*word) {
                for &i in hits {
                    scores[i] += 1;
                }
            }
        }
    });
    let best = scores.iter().copied().max().unwrap_or(0);
    let mut ranked: Vec<_> = scores
        .iter()
        .copied()
        .enumerate()
        .filter(|&(_, score)| score >= 3 && score * 2 >= best)
        .collect();
    ranked.sort_by_key(|&(_, score)| std::cmp::Reverse(score));
    ranked
        .iter()
        .take(3)
        .map(|&(i, _)| CATALOG.names[i])
        .collect()
}

pub(super) fn relevant_catalog(text: &str) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    let mut scores = vec![0usize; CATALOG.names.len()];
    let mut seen_scenario = HashSet::new();
    let mut seen_name = HashSet::new();
    tokenize_keywords(text, |token, is_ascii| {
        if let Some((word, hits)) = CATALOG.by_keyword.get_key_value(token) {
            if seen_scenario.insert(*word) {
                for &i in hits {
                    scores[i] += 1;
                }
            }
        }
        if let Some((word, hits)) = CATALOG.by_name_keyword.get_key_value(token) {
            if seen_name.insert((word.as_str(), is_ascii)) {
                let weight = if is_ascii { 2 } else { 1 };
                for &(i, entry_is_ascii) in hits {
                    if entry_is_ascii == is_ascii {
                        scores[i] += weight;
                    }
                }
            }
        }
    });

    let mut ranked: Vec<_> = scores
        .iter()
        .copied()
        .enumerate()
        .filter(|&(_, score)| score >= 2)
        .collect();
    if ranked.is_empty() {
        return String::new();
    }
    ranked.sort_by(|&(ia, sa), &(ib, sb)| sb.cmp(&sa).then_with(|| ia.cmp(&ib)));

    let mut selected = Vec::new();
    let mut seen_topics: HashSet<&'static str> = HashSet::new();
    let mut approx_chars = 0usize;
    for (index, _) in ranked.into_iter().take(RELEVANT_CATALOG_MAX_ENTRIES) {
        let topic = CATALOG.topics[index];
        let name = CATALOG.names[index];
        let extra = if seen_topics.contains(topic) {
            1 + name.chars().count()
        } else {
            (if selected.is_empty() { 0 } else { 1 })
                + topic.chars().count()
                + 1
                + name.chars().count()
        };
        if approx_chars + extra > RELEVANT_CATALOG_MAX_CHARS {
            break;
        }
        seen_topics.insert(topic);
        approx_chars += extra;
        selected.push(index);
    }
    if selected.is_empty() {
        return String::new();
    }

    // Group selected entries by topic while preserving topic discovery order.
    let mut grouped: Vec<(&'static str, Vec<&'static str>)> = Vec::new();
    for index in selected {
        let topic = CATALOG.topics[index];
        let name = CATALOG.names[index];
        if let Some((_, items)) = grouped.iter_mut().find(|(t, _)| *t == topic) {
            items.push(name);
        } else {
            grouped.push((topic, vec![name]));
        }
    }
    grouped
        .into_iter()
        .map(|(topic, items)| format!("{topic}：{}", items.join("；")))
        .collect::<Vec<_>>()
        .join("\n")
}
