//! VibeHub topic, bilingual name, and local search keys from its public scenario.
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

const ROWS: &str = include_str!("../prompts/vibehub_catalog.tsv");
pub(super) const PLACEHOLDER: &str = "{{VIBEHUB_TERMS}}";

struct Catalog {
    names: Vec<&'static str>,
    by_keyword: HashMap<&'static str, Vec<usize>>,
    formatted: String,
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let mut catalog = Catalog {
        names: Vec::new(),
        by_keyword: HashMap::new(),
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
        catalog.names.push(name);
        for word in fields.next().expect("scenario keys").split_whitespace() {
            catalog.by_keyword.entry(word).or_default().push(index);
        }
    }
    catalog
});

pub(super) fn names() -> &'static str {
    &CATALOG.formatted
}

pub(super) fn candidates(text: &str) -> Vec<&'static str> {
    let mut scores = vec![0usize; CATALOG.names.len()];
    let mut seen = HashSet::new();
    let mut record = |key: &str| {
        if let Some((word, hits)) = CATALOG.by_keyword.get_key_value(key) {
            if seen.insert(*word) {
                for &i in hits {
                    scores[i] += 1;
                }
            }
        }
    };
    let mut previous: Option<char> = None;
    let mut latin = String::new();
    for ch in text.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_alphanumeric() {
            latin.push(ch.to_ascii_lowercase());
        } else if !latin.is_empty() {
            record(&latin);
            latin.clear();
        }
        if ('一'..='鿿').contains(&ch) {
            if let Some(first) = previous {
                let mut buf = [0; 8];
                let offset = first.encode_utf8(&mut buf).len();
                let end = offset + ch.encode_utf8(&mut buf[offset..]).len();
                record(std::str::from_utf8(&buf[..end]).unwrap());
            }
            previous = Some(ch);
        } else {
            previous = None;
        }
    }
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
