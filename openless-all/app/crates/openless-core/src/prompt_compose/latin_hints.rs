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
            if (3..=MAX_BYTES).contains(&token.len()) && seen.insert(token.clone()) {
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
        // Narrow ASR confusions, activated only by an existing dictionary entry.
        // Avoid broad phonetic guessing (and plural/prefix expansion of short words).
        let aliases: &[&[u8]] = match canonical.as_slice() {
            b"github" => &[b"gtop"],
            b"typeless" => &[b"choless"],
            b"tauri" => &[b"tory"],
            b"macos" => &[b"mos"],
            b"websocket" => &[b"wevesocket"],
            _ => &[],
        };
        if aliases.contains(&token.as_slice()) && *remaining > 0 {
            *remaining -= 1;
            return true;
        }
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
        // Short technical names need a strong anchor and at most two edits.
        // Never recall a word just because ASR appended a plural/name suffix.
        if (5..=7).contains(&canonical.len())
            && token.len() >= 5
            && !token.starts_with(&canonical)
            && ((canonical.first() == token.first() && canonical.last() == token.last())
                || (canonical.len() >= 6
                    && (canonical[..3] == token[..3]
                        || canonical[canonical.len() - 3..] == token[token.len() - 3..])))
            && *remaining > 0
        {
            *remaining -= 1;
            return within_distance(&canonical, token, 2);
        }
        // Keep the established conservative rule for longer words and acronyms.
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
    fn anchored_short_names_and_explicit_phonetic_aliases() {
        for (word, input) in [
            ("GitHub", "gtop"),
            ("GitHub", "git hub"),
            ("Typeless", "choless"),
            ("Typeless", "type less"),
            ("Tauri", "tory"),
            ("Codex", "codeux"),
            ("Claude Code", "cloud code"),
            ("DeepSeek", "deepse the"),
            ("DeepSeek", "deep s"),
            ("WebSocket", "weve socket"),
            ("useEffect", "use effect"),
            ("worktree", "work tree"),
            ("macOS", "m OS"),
            ("token", "tooken"),
            ("merge", "merdge"),
        ] {
            assert!(matches(word, &windows(input), &mut 512), "{word}: {input}");
        }
        for (word, input) in [
            ("React", "Reacts"),
            ("GitHub", "GitHubber"),
            ("Tauri", "story"),
            ("Codex", "codes"),
            ("GitHub", "gtop@example.com"),
            ("macOS", "/tmp/m OS"),
            ("API", "ATI"),
            ("Typeless", "hopeless"),
        ] {
            assert!(!matches(word, &windows(input), &mut 512), "{word}: {input}");
        }
    }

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
