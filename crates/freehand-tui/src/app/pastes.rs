//! `ui.Interactive.expand_pastes`: put each collapsed paste's body back where its token stands.

/// A single left-to-right pass over the original input: a matched token is replaced by its body and scanning resumes
/// after the token in the *original* text, so a body that itself contains `[Pasted text #n …]` is neither re-expanded
/// (no duplicates) nor able to spin the loop forever.
pub(super) fn expand_pastes(text: &str, pastes: &std::collections::BTreeMap<usize, String>) -> String {
    let tokens: Vec<(String, String, &str)> = pastes
        .iter()
        .map(|(n, body)| {
            let lines = body.trim_end_matches(char::from(10)).matches(char::from(10)).count() + 1;
            (
                format!("[Pasted text #{n} +{lines} lines]"),
                format!("[Pasted text #{n}"),
                body.as_str(),
            )
        })
        .collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0usize;
    while at < text.len() {
        let rest = &text[at..];
        let mut matched: Option<(usize, &str)> = None;
        // Exact tokens take precedence over the lenient placeholder form.
        for (token, _prefix, body) in &tokens {
            if rest.starts_with(token.as_str()) {
                matched = Some((token.len(), body));
                break;
            }
        }
        if matched.is_none() {
            for (_token, prefix, body) in &tokens {
                if rest.starts_with(prefix.as_str()) {
                    // Never let `#1` swallow the start of `#12`.
                    let after = rest[prefix.len()..].chars().next();
                    if after.is_some_and(|ch| ch.is_ascii_digit()) {
                        continue;
                    }
                    // The person typed inside the placeholder: keep the body rather than send the literal token.
                    // The closing bracket must exist within the original string; otherwise stop and leave the rest.
                    if let Some(close) = rest.find(']') {
                        matched = Some((close + 1, body));
                    } else {
                        out.push_str(rest);
                        return out;
                    }
                    break;
                }
            }
        }
        if let Some((len, body)) = matched {
            out.push_str(body);
            at += len;
        } else {
            let ch = rest.chars().next().expect("a non-empty remainder has a character");
            out.push(ch);
            at += ch.len_utf8();
        }
    }
    out
}
