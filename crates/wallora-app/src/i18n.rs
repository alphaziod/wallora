//! The interface in English: French is the source language, every user-visible text goes through
//! `tr` (or `trf` when it holds values), and `i18n/en.json` holds the English texts.
//!
//! The language is read once at start (`settings::language()`): a change made in the Settings
//! window shows at the next start of the app.

use std::collections::HashMap;
use std::sync::OnceLock;

const EN: &str = include_str!("../i18n/en.json");

/// The English texts, by French text.
fn catalogue() -> &'static HashMap<String, String> {
    static CATALOGUE: OnceLock<HashMap<String, String>> = OnceLock::new();
    CATALOGUE.get_or_init(|| serde_json::from_str(EN).unwrap_or_default())
}

// Isolate bilingual tests from the other tests, which assert on French source strings.
#[cfg(test)]
thread_local! { static TEST_ENGLISH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[cfg(test)]
pub fn both_languages(test: impl Fn()) {
    for english in [false, true] {
        TEST_ENGLISH.set(english);
        test();
    }
    TEST_ENGLISH.set(false);
}

/// Whether the interface is shown in English.
pub fn english() -> bool {
    #[cfg(test)]
    {
        TEST_ENGLISH.get()
    }
    #[cfg(not(test))]
    {
        static ENGLISH: OnceLock<bool> = OnceLock::new();
        *ENGLISH.get_or_init(|| crate::settings::language() == "en")
    }
}

/// `fr` itself in French, else its English text, else `fr` itself.
pub fn tr(fr: &str) -> String {
    if !english() {
        return fr.to_owned();
    }
    catalogue().get(fr).cloned().unwrap_or_else(|| fr.to_owned())
}

/// `fr` with its `{0}`, `{1}`… placeholders filled by `args`, in English when there is a text
/// for it: the numbered placeholders let English put the values in another order.
pub fn trf(fr: &str, args: &[&str]) -> String {
    let pattern = if english() { catalogue().get(fr).map(String::as_str).unwrap_or(fr) } else { fr };
    fill(pattern, args)
}

/// Whether `fr` has an English text: the texts that come from the other crates are not
/// given to `tr` as a literal, so the tests check them here.
#[cfg(test)]
pub fn has_english(fr: &str) -> bool {
    catalogue().contains_key(fr)
}

fn fill(pattern: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push('{');
            rest = after;
            continue;
        };
        match after[..close].parse::<usize>().ok().and_then(|i| args.get(i)) {
            Some(arg) => out.push_str(arg),
            None => {
                out.push('{');
                out.push_str(&after[..close]);
                out.push('}');
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// The `{0}`, `{1}`… placeholders of `text`, in order of appearance.
#[cfg(test)]
fn placeholders(text: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else { break };
        if let Ok(i) = after[..close].parse::<usize>() {
            out.push(i);
        }
        rest = &after[close + 1..];
    }
    out
}

#[cfg(test)]
fn is_ident(c: Option<&char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || *c == '_')
}

/// The string literal starting at `start`, unescaped, and where it ends.
#[cfg(test)]
fn parse_literal(b: &[char], start: usize) -> Option<(String, usize)> {
    if b.get(start) == Some(&'r') {
        let mut i = start + 1;
        let mut hashes = 0;
        while b.get(i) == Some(&'#') {
            hashes += 1;
            i += 1;
        }
        if b.get(i) != Some(&'"') {
            return None;
        }
        i += 1;
        let mut text = String::new();
        while i < b.len() {
            if b[i] == '"' {
                let mut h = 0;
                while h < hashes && b.get(i + 1 + h) == Some(&'#') {
                    h += 1;
                }
                if h == hashes {
                    return Some((text, i + 1 + hashes));
                }
            }
            text.push(b[i]);
            i += 1;
        }
        return None;
    }
    if b.get(start) != Some(&'"') {
        return None;
    }
    let mut text = String::new();
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            '"' => return Some((text, i + 1)),
            '\\' => {
                i += 1;
                match b.get(i) {
                    Some('n') => {
                        text.push('\n');
                        i += 1;
                    }
                    Some('t') => {
                        text.push('\t');
                        i += 1;
                    }
                    Some('r') => {
                        text.push('\r');
                        i += 1;
                    }
                    Some('0') => {
                        text.push('\0');
                        i += 1;
                    }
                    Some('\\') => {
                        text.push('\\');
                        i += 1;
                    }
                    Some('"') => {
                        text.push('"');
                        i += 1;
                    }
                    Some('\'') => {
                        text.push('\'');
                        i += 1;
                    }
                    Some('u') => {
                        if b.get(i + 1) == Some(&'{') {
                            let mut j = i + 2;
                            let mut hex = String::new();
                            while j < b.len() && b[j] != '}' {
                                hex.push(b[j]);
                                j += 1;
                            }
                            if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                                text.push(c);
                            }
                            i = j + 1;
                        } else {
                            i += 1;
                        }
                    }
                    // A backslash at the end of a line: the line and the spaces of the next one
                    // are not part of the text.
                    Some('\n') => {
                        i += 1;
                        while matches!(b.get(i), Some(' ') | Some('\t') | Some('\r') | Some('\n')) {
                            i += 1;
                        }
                    }
                    Some(c) => {
                        text.push(*c);
                        i += 1;
                    }
                    None => return None,
                }
            }
            c => {
                text.push(c);
                i += 1;
            }
        }
    }
    None
}

/// Where a comment or a character literal starting at `i` ends, when there is one.
#[cfg(test)]
fn skip_comment_or_char(b: &[char], i: usize) -> Option<usize> {
    match (b.get(i), b.get(i + 1)) {
        (Some('/'), Some('/')) => {
            let mut j = i;
            while j < b.len() && b[j] != '\n' {
                j += 1;
            }
            Some(j)
        }
        (Some('/'), Some('*')) => {
            let mut j = i + 2;
            while j + 1 < b.len() && !(b[j] == '*' && b[j + 1] == '/') {
                j += 1;
            }
            Some((j + 2).min(b.len()))
        }
        (Some('\''), Some('\\')) => {
            let mut j = i + 2;
            if b.get(j) == Some(&'u') && b.get(j + 1) == Some(&'{') {
                while j < b.len() && b[j] != '}' {
                    j += 1;
                }
            }
            j += 1;
            (b.get(j) == Some(&'\'')).then_some(j + 1)
        }
        (Some('\''), Some(_)) if b.get(i + 2) == Some(&'\'') => Some(i + 3),
        _ => None,
    }
}

/// Every string literal of `src`.
#[cfg(test)]
fn literals(src: &str) -> Vec<String> {
    let b: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if let Some(next) = skip_comment_or_char(&b, i) {
            i = next;
            continue;
        }
        if let Some((text, next)) = parse_literal(&b, i) {
            out.push(text);
            i = next;
            continue;
        }
        i += 1;
    }
    out
}

/// The literals given to `tr(` and `trf(` in `src`.
#[cfg(test)]
fn translated(src: &str) -> Vec<String> {
    let b: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if let Some(next) = skip_comment_or_char(&b, i) {
            i = next;
            continue;
        }
        if let Some((_, next)) = parse_literal(&b, i) {
            i = next;
            continue;
        }
        let opens = (b[i] == 't' && b.get(i + 1) == Some(&'r') && b.get(i + 2) == Some(&'(') && !is_ident(b.get(i.wrapping_sub(1))))
            .then_some(3)
            .or_else(|| (b[i] == 't' && b.get(i + 1) == Some(&'r') && b.get(i + 2) == Some(&'f') && b.get(i + 3) == Some(&'(') && !is_ident(b.get(i.wrapping_sub(1)))).then_some(4));
        if let Some(after) = opens {
            let mut j = i + after;
            while matches!(b.get(j), Some(' ') | Some('\n') | Some('\t')) {
                j += 1;
            }
            if let Some((text, next)) = parse_literal(&b, j) {
                out.push(text);
                i = next;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// The sources of the crate, without the tests of each file: the interface is what comes before.
#[cfg(test)]
fn sources(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).expect("readable src") {
        let path = entry.expect("entry").path();
        if path.is_dir() && !path.is_symlink() {
            out.extend(sources(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(without_tests(&std::fs::read_to_string(&path).expect("readable source")));
        }
    }
    out
}

/// `text` without its `#[cfg(test)]` modules, however many there are.
#[cfg(test)]
fn without_tests(text: &str) -> String {
    const MARK: &str = "#[cfg(test)]";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(MARK) {
        out.push_str(&rest[..at]);
        let after = &rest[at..];
        // The module starts at the next `{`, and ends at the brace that closes it.
        let end = after.find('{').and_then(|open| {
            let mut depth = 0usize;
            after[open..]
                .char_indices()
                .find(|&(_, c)| {
                    match c {
                        '{' => depth += 1,
                        '}' => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                    depth == 0
                })
                .map(|(i, _)| open + i + 1)
        });
        match end {
            Some(end) => rest = &after[end..],
            // No closing brace: the rest is kept rather than dropped.
            None => {
                out.push_str(MARK);
                rest = &after[MARK.len()..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_sources() -> Vec<String> {
        sources(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"))
    }

    /// The other crates of the workspace: some of their French texts are shown as they are.
    fn other_sources() -> Vec<String> {
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut out = Vec::new();
        for entry in std::fs::read_dir(crates).expect("readable crates") {
            let path = entry.expect("entry").path();
            let src = path.join("src");
            if src.is_dir() && path.file_name().is_some_and(|name| name != "wallora-app") {
                out.extend(sources(&src));
            }
        }
        out
    }

    #[test]
    fn every_translated_text_has_an_english_one() {
        let mut missing: Vec<String> = Vec::new();
        for src in app_sources() {
            for text in translated(&src) {
                if !catalogue().contains_key(&text) {
                    missing.push(text);
                }
            }
        }
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "no English text for: {missing:#?}");
    }

    #[test]
    fn no_text_is_translated_for_nothing() {
        let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
        for src in app_sources().into_iter().chain(other_sources()) {
            used.extend(literals(&src));
        }
        let dead: Vec<&String> = catalogue().keys().filter(|k| !used.contains(*k)).collect();
        assert!(dead.is_empty(), "en.json entries used nowhere: {dead:#?}");
    }

    #[test]
    fn english_texts_keep_the_placeholders() {
        for (fr, en) in catalogue() {
            assert_eq!(placeholders(fr), placeholders(en), "placeholders differ for {fr:?}");
        }
    }

    #[test]
    fn english_texts_are_not_empty() {
        for (fr, en) in catalogue() {
            assert!(!en.trim().is_empty(), "empty English text for {fr:?}");
        }
    }

    #[test]
    fn fill_puts_the_values_where_they_belong() {
        assert_eq!(fill("{0} fonds sur {1}", &["3", "12"]), "3 fonds sur 12");
        assert_eq!(fill("page {1} sur {0}", &["3", "12"]), "page 12 sur 3");
        assert_eq!(fill("nothing to fill", &[]), "nothing to fill");
    }
}
