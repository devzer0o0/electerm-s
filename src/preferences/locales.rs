//! Static UI labels only. Never pass user-supplied terminal text, bookmark
//! names, paths or theme names through a locale dictionary.
use std::{cell::Cell, collections::HashMap, sync::LazyLock};

pub(super) const LANGUAGES: &[(&str, &str)] = &[
    ("en_us", "English"),
    ("zh_cn", "简体中文"),
    ("zh_tw", "繁體中文"),
    ("es_es", "Español"),
    ("fr_fr", "Français"),
    ("ar_ar", "العربية"),
    ("pt_br", "Português do Brasil"),
    ("ru_ru", "Русский"),
    ("id_id", "Bahasa Indonesia"),
    ("de_de", "Deutsch"),
    ("ja_jp", "日本語"),
    ("tr_tr", "Türkçe"),
    ("ko_kr", "한국어"),
    ("pl_pl", "Polski"),
    ("hu_hu", "Magyar"),
    ("uk_ua", "Українська"),
];

static LABELS: LazyLock<HashMap<&'static str, Vec<&'static str>>> = LazyLock::new(|| {
    include_str!("locales.tsv")
        .lines()
        .skip(1)
        .map(|line| {
            let values: Vec<_> = line.split('\t').collect();
            (values[1], values)
        })
        .collect()
});

thread_local! { static LANGUAGE:Cell<usize>=const {Cell::new(1)}; }

pub(super) fn set(id: &str) {
    LANGUAGE.set(LANGUAGES.iter().position(|v| v.0 == id).unwrap_or(1));
}

pub fn tr(text: &str) -> &str {
    let index = LANGUAGE.get();
    if index == 1 {
        return text;
    }
    LABELS
        .get(text)
        .and_then(|items| items.get(index))
        .copied()
        .unwrap_or(text)
}

#[test]
fn fallback_and_locale_order() {
    let header = include_str!("locales.tsv").lines().next().unwrap();
    assert!(LANGUAGES.iter().map(|o| o.0).eq(header.split('\t')));
    set("en_us");
    assert_eq!(tr("通用"), "General");
    set("unknown");
    assert_eq!(tr("通用"), "通用");
}
