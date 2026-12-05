use rust_embed::RustEmbed;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};
use tracing::warn;

#[derive(RustEmbed)]
#[folder = "../lang/"]
struct EmbeddedLang;

#[derive(Debug, Clone)]
pub struct I18n {
    language: String,
    translations: BTreeMap<String, String>,
    english: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageInfo {
    pub code: String,
    pub name: String,
    pub native_name: String,
}

impl I18n {
    pub fn load(language: &str, override_dir: Option<&Path>) -> Self {
        let english = load_language("en", override_dir).unwrap_or_default();
        let translations = if language == "en" {
            english.clone()
        } else {
            load_language(language, override_dir).unwrap_or_default()
        };
        Self {
            language: if translations.is_empty() {
                "en".into()
            } else {
                language.into()
            },
            translations,
            english,
        }
    }

    pub fn resolve_language(cli: Option<&str>, config_language: Option<&str>) -> String {
        cli.map(str::to_owned)
            .or_else(|| std::env::var("GUIHUB_LANG").ok())
            .or_else(|| config_language.map(str::to_owned))
            .or_else(|| std::env::var("LC_ALL").ok())
            .or_else(|| std::env::var("LANG").ok())
            .map(|s| normalize_locale(&s))
            .unwrap_or_else(|| "en".into())
    }

    pub fn language(&self) -> &str {
        &self.language
    }

    pub fn translate(&self, key: &str) -> String {
        self.translate_with(key, &[])
    }

    pub fn translate_with(&self, key: &str, values: &[(&str, &str)]) -> String {
        let template = self.translations.get(key).or_else(|| self.english.get(key));
        let Some(template) = template else {
            warn!(translation_key = key, "translation key is missing");
            return key.to_owned();
        };
        let mut result = template.clone();
        for (name, value) in values {
            result = result.replace(&format!("{{{name}}}"), value);
        }
        result
    }

    pub fn available(override_dir: Option<&Path>) -> Vec<LanguageInfo> {
        let mut codes = BTreeMap::<String, ()>::new();
        for file in EmbeddedLang::iter() {
            if let Some(code) = file.as_ref().strip_suffix(".json") {
                codes.insert(code.to_owned(), ());
            }
        }
        if let Some(directory) = override_dir {
            if let Ok(entries) = fs::read_dir(directory) {
                for entry in entries.flatten() {
                    if let Some(name) = entry.path().file_stem().and_then(|n| n.to_str()) {
                        codes.insert(name.to_owned(), ());
                    }
                }
            }
        }
        codes
            .into_keys()
            .filter_map(|code| {
                let map = load_language(&code, override_dir)?;
                Some(LanguageInfo {
                    code,
                    name: map
                        .get("_meta.name")
                        .cloned()
                        .unwrap_or_else(|| "Unknown".into()),
                    native_name: map
                        .get("_meta.native_name")
                        .cloned()
                        .unwrap_or_else(|| "Unknown".into()),
                })
            })
            .collect()
    }
}

fn normalize_locale(locale: &str) -> String {
    let normalized = locale
        .split(['.', '@'])
        .next()
        .unwrap_or(locale)
        .replace('-', "_")
        .to_ascii_lowercase();
    if normalized.starts_with("pt_br") {
        "pt-BR".into()
    } else if normalized.starts_with("zh_cn") {
        "zh-CN".into()
    } else {
        normalized.split('_').next().unwrap_or("en").to_owned()
    }
}

fn load_language(code: &str, override_dir: Option<&Path>) -> Option<BTreeMap<String, String>> {
    let user_override = override_dir
        .map(|dir| dir.join(format!("{code}.json")))
        .filter(|path| path.is_file())
        .and_then(|path| {
            fs::read_to_string(path)
                .ok()
                .and_then(|text| flatten_json(serde_json::from_str(&text).ok()?))
                .or_else(|| {
                    warn!(
                        language = code,
                        "invalid user language file; using embedded translation"
                    );
                    None
                })
        });
    let embedded = EmbeddedLang::get(&format!("{code}.json")).and_then(|file| {
        let value: Value = serde_json::from_slice(file.data.as_ref()).ok()?;
        flatten_json(value)
    });
    match (embedded, user_override) {
        (Some(mut base), Some(override_map)) => {
            base.extend(override_map);
            Some(base)
        }
        (Some(base), None) => Some(base),
        (None, Some(override_map)) => Some(override_map),
        (None, None) => None,
    }
}

fn flatten_json(value: Value) -> Option<BTreeMap<String, String>> {
    let mut flat = BTreeMap::new();
    fn visit(prefix: &str, value: &Value, output: &mut BTreeMap<String, String>) {
        match value {
            Value::Object(object) => {
                for (key, value) in object {
                    let path = if prefix.is_empty() {
                        key.clone()
                    } else {
                        format!("{prefix}.{key}")
                    };
                    visit(&path, value, output);
                }
            }
            Value::String(text) => {
                output.insert(prefix.to_owned(), text.clone());
            }
            _ => {}
        }
    }
    if !value.is_object() {
        return None;
    }
    visit("", &value, &mut flat);
    Some(flat)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translation_resolves_and_falls_back() {
        let i18n = I18n::load("ru", None);
        assert_eq!(i18n.translate("app.title"), "GuiHub");
        assert_eq!(i18n.translate("unknown.example"), "unknown.example");
    }
    #[test]
    fn placeholders_are_substituted() {
        let i18n = I18n::load("en", None);
        assert!(i18n
            .translate_with("git.missing", &[("minimum", "2.30")])
            .contains("2.30"));
    }
    #[test]
    fn locale_normalization() {
        assert_eq!(normalize_locale("ru_RU.UTF-8"), "ru");
        assert_eq!(normalize_locale("pt_BR.UTF-8"), "pt-BR");
    }

    #[test]
    fn partial_user_language_uses_english_fallback() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("xx.json"),
            r#"{"_meta":{"code":"xx"},"app":{"title":"GuiHub Custom"}}"#,
        )
        .unwrap();
        let i18n = I18n::load("xx", Some(dir.path()));
        assert_eq!(i18n.translate("app.title"), "GuiHub Custom");
        assert_eq!(i18n.translate("tabs.repos"), "Repositories");
    }

    #[test]
    fn english_and_russian_have_matching_keys_and_placeholders() {
        let english = load_language("en", None).unwrap();
        let russian = load_language("ru", None).unwrap();
        assert_eq!(
            english.keys().collect::<Vec<_>>(),
            russian.keys().collect::<Vec<_>>()
        );
        for (key, source) in english {
            assert!(!source.is_empty(), "empty English value for {key}");
            let translated = &russian[&key];
            assert_eq!(
                placeholders(&source),
                placeholders(translated),
                "placeholder mismatch in {key}"
            );
        }
    }

    fn placeholders(text: &str) -> Vec<String> {
        let mut result = Vec::new();
        let mut rest = text;
        while let Some(start) = rest.find('{') {
            let after = &rest[start + 1..];
            let Some(end) = after.find('}') else {
                break;
            };
            result.push(after[..end].to_owned());
            rest = &after[end + 1..];
        }
        result.sort();
        result
    }
}
