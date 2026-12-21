//! Translations: Dynamazo's strings in `assets/i18n/{en,es,de}.json`, on top of the shared strings of
//! `azo_ui::i18n`. English is the fallback for a missing key.

pub const STRINGS: azo_ui::i18n::Strings = azo_ui::i18n::Strings {
    en: include_str!("../../../assets/i18n/en.json"),
    es: include_str!("../../../assets/i18n/es.json"),
    de: include_str!("../../../assets/i18n/de.json"),
};

/// Selects the language (`en`, `es`, `de`). Call once at start; later calls are ignored.
pub fn init(code: &str) {
    azo_ui::i18n::init(code, STRINGS);
}

/// The text for `key` in the current language. Before [`init`] (tests): English.
pub fn tr(key: &str) -> &str {
    azo_ui::i18n::init("en", STRINGS);
    azo_ui::i18n::tr(key)
}

/// `tr(key)` with `{0}`, `{1}`, … replaced by `args`.
pub fn trf(key: &str, args: &[&dyn std::fmt::Display]) -> String {
    azo_ui::i18n::init("en", STRINGS);
    azo_ui::i18n::trf(key, args)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every key used in the source exists, and the three language files have the same keys.
    #[test]
    fn all_keys_are_translated() {
        let dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src"));
        let problems = azo_ui::i18n::check_strings(STRINGS, dir);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    /// Keys built at run time (the menu choices, slider names) exist in all three files.
    #[test]
    fn built_keys_are_translated() {
        let files = [STRINGS.en, STRINGS.es, STRINGS.de].map(azo_ui::i18n::parse);
        let mut keys: Vec<String> = crate::panel::built_keys();
        keys.extend(crate::left::built_keys());
        keys.sort();
        for k in keys {
            for (code, f) in ["en", "es", "de"].iter().zip(&files) {
                assert!(f.contains_key(&k), "{code}: {k}");
            }
        }
    }
}
