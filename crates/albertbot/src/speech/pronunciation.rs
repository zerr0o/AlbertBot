//! Dictionnaire appliqué une fois, après les nombres et uniquement aux voix locales.
use std::borrow::Cow;

fn rules(text: &str) -> Option<Vec<(&str, &str)>> {
    if text.len() > 8192 { return None; }
    let mut list: Vec<(&str, &str)> = Vec::new();
    for line in text.split([';', '\n']).map(str::trim).filter(|s| !s.is_empty()) {
        let (key, value) = line.split_once('=')?;
        let (key, value) = (key.trim(), value.trim());
        if list.len() >= 64 || [key, value].iter().any(|s| {
            !s.chars().any(char::is_alphanumeric) || s.chars().count() > 64
                || s.contains(['=', '<', '>']) || s.chars().any(char::is_control)
        }) || list.iter().any(|(k, _)| k.eq_ignore_ascii_case(key)) { return None; }
        list.push((key, value));
    }
    list.sort_by_key(|(k, _)| std::cmp::Reverse(k.len()));
    Some(list)
}

pub(crate) fn validate(text: &str) -> bool { rules(text).is_some() }

fn word(c: char) -> bool { c.is_alphanumeric() || c == '_' }

pub(crate) fn apply<'a>(input: Cow<'a, str>, dictionary: &str, supertonic_fr: bool) -> Cow<'a, str> {
    if dictionary.is_empty() && !supertonic_fr { return input; }
    let mut entries = rules(dictionary).unwrap_or_default();
    // Liaison /z/ : variante orthographique, surchargeable par l'utilisateur.
    if supertonic_fr { entries.push(("dix-huit", "dizuit")); }
    let mut out = String::new();
    let mut last = 0;
    for (i, _) in input.char_indices() {
        if i < last || input[..i].ends_with(word) { continue; }
        let tail = &input[i..];
        if let Some(&(key, replacement)) = entries.iter().find(|(k, _)| {
            tail.get(..k.len()).is_some_and(|s| s.eq_ignore_ascii_case(k)) && !tail[k.len()..].starts_with(word)
        }) {
            out.push_str(&input[last..i]);
            out.push_str(replacement);
            last = i + key.len();
            if out.len() > input.len() * 3 + 256 { return input; }
        }
    }
    if last == 0 { return input; }
    out.push_str(&input[last..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overrides_are_bounded_and_not_recursive() {
        assert!(validate(""));
        assert!(!validate("a=b; A=c"));
        assert!(!validate("a= "));
        assert!(!validate("a=<tag>"));
        assert!(!validate(&format!("a={}", "x".repeat(65))));
        assert_eq!(apply("API et APIX, API test !".into(), "API=abc;abc=def\nAPI test=essai", false), "abc et APIX, essai !");
    }
    #[test]
    fn liaison_after_numbers_only_on_selected_engine() {
        let s = crate::speech::for_voice("18 h 45 ?", crate::i18n::Language::Fr);
        assert_eq!(apply(s.clone(), "", true), "dizuit heures quarante-cinq ?");
        assert_eq!(apply(s.clone(), "dix-huit=dix huit", true), "dix huit heures quarante-cinq ?");
        assert_eq!(apply(s.clone(), "", false), s);
    }
}
