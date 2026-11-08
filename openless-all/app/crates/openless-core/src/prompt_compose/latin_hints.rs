//! Small spelling candidates for dictionary projection, never text replacement.
const MAX_PIECES: usize = 128;
const MAX_CANDIDATES: usize = 128;
const MAX_BYTES: usize = 32;
pub(super) const MAX_DISTANCE_CHECKS: usize = 512;

pub(super) fn windows(raw: &str) -> Vec<Vec<u8>> {
    let mut pieces = Vec::new();
    let mut start = None;
    for (offset, ch) in raw.char_indices().chain(std::iter::once((raw.len(), ' '))) {
        if ch.is_ascii_alphabetic() {
            start.get_or_insert(offset);
        } else if let Some(begin) = start.take() {
            pieces.push((begin, offset));
            if pieces.len() == MAX_PIECES {
                break;
            }
        }
    }
    let mut candidates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (index, &(begin, _)) in pieces.iter().enumerate() {
        for end_index in index..(index + 3).min(pieces.len()) {
            if end_index > index
                && !raw[pieces[end_index - 1].1..pieces[end_index].0]
                    .chars()
                    .all(|ch| matches!(ch, ' ' | '\t'))
            {
                break;
            }
            let end = pieces[end_index].1;
            if !super::left_term_boundary(&raw[..begin]) || !super::right_term_boundary(&raw[end..])
            {
                continue;
            }
            let token: Vec<_> = raw[begin..end]
                .bytes()
                .filter(|byte| byte.is_ascii_alphabetic())
                .map(|byte| byte.to_ascii_lowercase())
                .collect();
            if (4..=MAX_BYTES).contains(&token.len()) && seen.insert(token.clone()) {
                candidates.push(token);
                if candidates.len() == MAX_CANDIDATES {
                    return candidates;
                }
            }
        }
    }
    candidates
}

pub(super) fn matches(word: &str, candidates: &[Vec<u8>], remaining: &mut usize) -> bool {
    if !word
        .bytes()
        .all(|byte| byte.is_ascii_alphabetic() || matches!(byte, b' ' | b'\t'))
    {
        return false;
    }
    let canonical: Vec<_> = word
        .bytes()
        .filter(|byte| byte.is_ascii_alphabetic())
        .map(|byte| byte.to_ascii_lowercase())
        .collect();
    if !(4..=MAX_BYTES).contains(&canonical.len()) {
        return false;
    }
    if candidates.iter().any(|token| canonical == *token) {
        return true;
    }
    candidates.iter().any(|token| {
        // Recall a bounded trailing-syllable truncation, including split ASR words.
        if canonical.len() >= 7
            && token.len() >= 5
            && canonical.len() >= token.len()
            && canonical.len() - token.len() <= 3
            && canonical.starts_with(token)
            && *remaining > 0
        {
            *remaining -= 1;
            return true;
        }
        // Do not guess short acronyms with edit-distance matching.
        if canonical.len().min(token.len()) < 7
            || canonical.len().max(token.len()) < 8
            || canonical[..2] != token[..2]
            || *remaining == 0
        {
            return false;
        }
        let limit = if canonical[..4] == token[..4] { 3 } else { 2 };
        *remaining -= 1;
        within_distance(&canonical, token, limit)
    })
}

fn within_distance(a: &[u8], b: &[u8], limit: usize) -> bool {
    if a.len().abs_diff(b.len()) > limit {
        return false;
    }
    let mut previous = [0; MAX_BYTES + 1];
    for (index, value) in previous.iter_mut().enumerate() {
        *value = index;
    }
    for (index, left) in a.iter().enumerate() {
        let mut current = [limit + 1; MAX_BYTES + 1];
        current[0] = index + 1;
        for column in 1..=b.len() {
            current[column] = (current[column - 1] + 1)
                .min(previous[column] + 1)
                .min(previous[column - 1] + usize::from(*left != b[column - 1]));
        }
        if current[..=b.len()].iter().all(|distance| *distance > limit) {
            return false;
        }
        previous = current;
    }
    previous[b.len()] <= limit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailing_truncation_is_bounded_and_consumes_budget() {
        let mut remaining = 1;
        assert!(matches("DeepSeek", &windows("Deep S"), &mut remaining));
        assert_eq!(remaining, 0);
        assert!(!matches("DeepSeek", &windows("Deep S"), &mut remaining));
        for (word, input) in [
            ("DeepSeek", "Deep"),
            ("DeepSeeks", "Deep S"),
            ("Codex", "Codexx"),
            ("DeepSeek", "deepsx"),
        ] {
            assert!(!matches(word, &windows(input), &mut 1));
        }
    }
}
