//! The language of what dioramad itself shows (the tray menu): the one the
//! user chose, else the system's. The texts are those of the UI's catalogs
//! (`apps/diorama-ui/locales`), embedded by build.rs.

use std::collections::HashMap;
use std::sync::OnceLock;

use diorama_platform::TrayLabels;
use serde_json::Value;

/// `[(tag, catalog)]`.
const FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/locales.rs"));

/// The tray menu's texts in `chosen` or the system's language.
pub fn tray_labels(chosen: Option<&str>) -> TrayLabels {
    static KNOWN: OnceLock<HashMap<&'static str, TrayLabels>> = OnceLock::new();
    static SYSTEM: OnceLock<Option<String>> = OnceLock::new();
    let known = KNOWN.get_or_init(|| {
        FILES
            .iter()
            .filter_map(|(tag, text)| Some((*tag, labels(&serde_json::from_str(text).ok()?))))
            .collect()
    });
    let tags: Vec<&str> = FILES.iter().map(|(tag, _)| *tag).collect();
    let system = SYSTEM.get_or_init(diorama_platform::ui_language).as_deref();
    [chosen, system]
        .into_iter()
        .flatten()
        .find_map(|wanted| match_language(wanted, &tags))
        .and_then(|tag| known.get(tag))
        .copied()
        .unwrap_or_default()
}

/// Made once per language, so that they can live as long as the program.
fn labels(catalog: &Value) -> TrayLabels {
    let text = |english: &'static str| -> &'static str {
        match catalog[english].as_str() {
            Some(found) if !found.is_empty() => Box::leak(found.to_owned().into_boxed_str()),
            _ => english,
        }
    };
    TrayLabels {
        open: text("Open Diorama"),
        next: text("Next wallpaper"),
        pause: text("Pause"),
        resume: text("Resume"),
        quit: text("Quit"),
    }
}

/// Of the languages `known`, the one for `wanted` (`zh-Hans-CN`,
/// `pt_BR.UTF-8`); as `matchLanguage` in the UI's i18n.js.
fn match_language<'a>(wanted: &str, known: &[&'a str]) -> Option<&'a str> {
    let tag = wanted
        .split(['.', '@'])
        .next()?
        .replace('_', "-")
        .to_lowercase();
    if tag.is_empty() {
        return None;
    }
    let all = || std::iter::once("en").chain(known.iter().copied());
    if let Some(exact) = all().find(|k| k.to_lowercase() == tag) {
        return Some(exact);
    }
    let mut parts = tag.split('-');
    let base = parts.next()?;
    let rest: Vec<&str> = parts.collect();
    if base == "zh" {
        // By script: Hong Kong, Macau and Taiwan write traditional characters.
        let traditional = rest.contains(&"hant")
            || !rest.contains(&"hans") && rest.iter().any(|r| ["tw", "hk", "mo"].contains(r));
        let same = if traditional {
            ["zh-tw", "zh-hant", "zh-hk"]
        } else {
            ["zh-cn", "zh-hans", "zh"]
        };
        return all().find(|k| same.contains(&k.to_lowercase().as_str()));
    }
    all()
        .find(|k| k.to_lowercase() == base)
        .or_else(|| all().find(|k| k.to_lowercase().split('-').next() == Some(base)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_matched_as_in_the_ui() {
        let cases = include_str!("../../diorama-ui/locales/tests/matching.json");
        let cases: Vec<(String, Vec<String>, Option<String>)> =
            serde_json::from_str(cases).unwrap();
        for (wanted, known, expected) in cases {
            let known: Vec<&str> = known.iter().map(String::as_str).collect();
            assert_eq!(
                match_language(&wanted, &known),
                expected.as_deref(),
                "{wanted}"
            );
        }
    }

    #[test]
    fn catalogs_are_read_and_gaps_stay_english() {
        for (tag, text) in FILES {
            assert!(serde_json::from_str::<Value>(text).is_ok(), "{tag}");
        }
        let l = labels(&serde_json::json!({"Quit": "退出", "Pause": ""}));
        assert_eq!((l.quit, l.pause, l.open), ("退出", "Pause", "Open Diorama"));
        assert_eq!(tray_labels(Some("en")).quit, "Quit");
    }
}
