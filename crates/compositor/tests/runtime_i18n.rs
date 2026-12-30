// HyperWM tests of src/i18n/engine.rs. Expected strings and counts are written
// out here, not produced by running the code under test.

use std::collections::{BTreeMap, HashMap};

use std::rc::Rc;

use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, flush_caches, set_populate_hook,
};
use hyperwm_compositor::i18n::engine::{
    Entry, I18nEngine, I18nKeys, TRANSLATIONS, Translation, i18n_engine,
};

fn vars(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// Number of entries registered per locale in the translation table (counted from the table).
const ENTRY_COUNTS: [(&str, usize); 40] = [
    ("be_BY", 26),
    ("bn_BD", 32),
    ("da_DK", 26),
    ("el_GR", 33),
    ("en_US", 36),
    ("as_IN", 26),
    ("de_DE", 26),
    ("de_CH", 26),
    ("pt_BR", 33),
    ("es", 26),
    ("fa_IR", 26),
    ("fi_FI", 26),
    ("fr_FR", 26),
    ("hi_IN", 26),
    ("id_ID", 26),
    ("hr_HR", 26),
    ("it_IT", 33),
    ("ja_JP", 34),
    ("lv_LV", 26),
    ("hu_HU", 26),
    ("ml_IN", 26),
    ("nb_NO", 26),
    ("ne_NP", 26),
    ("nl_NL", 26),
    ("pa_IN", 33),
    ("pl_PL", 34),
    ("pt_PT", 26),
    ("zh_CN", 32),
    ("zh_TW", 32),
    ("ar", 31),
    ("ro_RO", 32),
    ("ru_RU", 32),
    ("sl_SI", 25),
    ("sr_RS", 26),
    ("sr_RS@latin", 26),
    ("tr_TR", 26),
    ("tt_RU", 33),
    ("uk_UA", 26),
    ("vi_VN", 33),
    ("cs_CZ", 26),
];

#[test]
fn i18n_table_has_every_entry() {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for Entry { locale, .. } in TRANSLATIONS {
        *counts.entry(locale).or_default() += 1;
    }

    assert_eq!(counts.len(), ENTRY_COUNTS.len());
    for (locale, expected) in ENTRY_COUNTS {
        assert_eq!(counts.get(locale), Some(&expected), "entries of {locale}");
    }
    assert_eq!(TRANSLATIONS.len(), 1142);
}

#[test]
fn i18n_table_has_no_duplicate_entries() {
    let mut seen = std::collections::HashSet::new();
    for e in TRANSLATIONS {
        assert!(
            seen.insert((e.locale, e.key)),
            "{} {:?} twice",
            e.locale,
            e.key
        );
    }
}

#[test]
fn i18n_keys_are_the_36_in_order() {
    assert_eq!(I18nKeys::ALL.len(), 36);
    for (i, key) in I18nKeys::ALL.iter().enumerate() {
        assert_eq!(*key as usize, i);
    }
    assert_eq!(I18nKeys::ALL[0], I18nKeys::AnrTitle);
    assert_eq!(I18nKeys::ALL[35], I18nKeys::SafeModeButtonUnderstood);
    // TXT_KEY_NOTIF_NO_FP16 closes the notification block
    assert_eq!(I18nKeys::NotifNoFp16 as usize, 30);
}

#[test]
fn i18n_every_key_exists_in_the_fallback_locale() {
    let engine = i18n_engine();
    let v = vars(&[("count", "2")]);
    for key in I18nKeys::ALL {
        assert!(
            TRANSLATIONS
                .iter()
                .any(|e| e.locale == "en_US" && e.key == key)
        );
        assert!(
            !engine.localize_for_locale("en_US", key, &v).is_empty(),
            "{key:?} has no en_US text"
        );
    }
}

#[test]
fn i18n_every_entry_localizes_to_a_non_empty_string() {
    let engine = I18nEngine::new();
    let v = vars(&[("count", "3")]);
    for e in TRANSLATIONS {
        let text = engine.localize_for_locale(e.locale, e.key, &v);
        assert!(!text.is_empty(), "{} {:?}", e.locale, e.key);
        if let Translation::Text(t) = &e.translation {
            // texts without variables come back unchanged
            if !t.contains("{count}") {
                assert!(!text.contains("{count}"));
            }
        }
    }
}

#[test]
fn i18n_lookup_returns_the_registered_text() {
    let engine = i18n_engine();
    let none = HashMap::new();
    assert_eq!(
        engine.localize_for_locale("en_US", I18nKeys::AnrTitle, &none),
        "Application Not Responding"
    );
    assert_eq!(
        engine.localize_for_locale("en_US", I18nKeys::AnrOptionTerminate, &none),
        "Terminate"
    );
    assert_eq!(
        engine.localize_for_locale("de_DE", I18nKeys::AnrTitle, &none),
        "Anwendung Reagiert Nicht"
    );
    assert_eq!(
        engine.localize_for_locale("de_CH", I18nKeys::AnrTitle, &none),
        "Aawändig Reagiert Ned"
    );
    assert_eq!(
        engine.localize_for_locale("pt_BR", I18nKeys::AnrTitle, &none),
        "O aplicativo não está respondendo"
    );
    assert_eq!(
        engine.localize_for_locale("pt_PT", I18nKeys::AnrTitle, &none),
        "A aplicação não está a responder"
    );
    assert_eq!(
        engine.localize_for_locale("es", I18nKeys::AnrTitle, &none),
        "La aplicación no responde"
    );
    assert_eq!(
        engine.localize_for_locale("zh_CN", I18nKeys::AnrTitle, &none),
        "应用程序未响应"
    );
    assert_eq!(
        engine.localize_for_locale("zh_TW", I18nKeys::AnrTitle, &none),
        "應用程式沒有回應"
    );
    assert_eq!(
        engine.localize_for_locale("ar", I18nKeys::AnrTitle, &none),
        "التطبيق لا يستجيب"
    );
    assert_eq!(
        engine.localize_for_locale("sr_RS@latin", I18nKeys::AnrTitle, &none),
        "Aplikacija ne reaguje"
    );
    assert_eq!(
        engine.localize_for_locale("pl_PL", I18nKeys::AnrTitle, &none),
        "Aplikacja Nie Odpowiada"
    );
}

#[test]
fn i18n_variables_are_substituted() {
    let engine = i18n_engine();
    let text = engine.localize_for_locale(
        "en_US",
        I18nKeys::AnrContent,
        &vars(&[("title", "Files"), ("class", "org.example.files")]),
    );
    assert_eq!(
        text,
        "An application Files - org.example.files is not responding.\nWhat do you want to do with it?"
    );

    let text = engine.localize_for_locale(
        "en_US",
        I18nKeys::PermissionRequestScreencopy,
        &vars(&[("app", "recorder")]),
    );
    assert!(text.contains("<b>recorder</b>"));
    assert!(!text.contains("{app}"));
}

#[test]
fn i18n_unknown_locales_fall_back() {
    let engine = i18n_engine();
    let none = HashMap::new();
    // the fallback locale is en_US
    assert_eq!(
        engine.localize_for_locale("xx_YY", I18nKeys::AnrTitle, &none),
        "Application Not Responding"
    );
    assert_eq!(
        engine.localize_for_locale("C", I18nKeys::AnrTitle, &none),
        "Application Not Responding"
    );
    // lang_LANG: de_AT is not registered, de_DE is
    assert_eq!(
        engine.localize_for_locale("de_AT", I18nKeys::AnrTitle, &none),
        "Anwendung Reagiert Nicht"
    );
    // a bare language finds a locale with that stem
    assert_eq!(
        engine.localize_for_locale("pl", I18nKeys::AnrTitle, &none),
        "Aplikacja Nie Odpowiada"
    );
}

#[test]
fn i18n_localize_uses_some_locale_and_never_comes_back_empty() {
    // `general:locale` is unset here, so the system locale decides; the fallback guarantees text.
    let engine = i18n_engine();
    for key in I18nKeys::ALL {
        assert!(!engine.localize(key, &vars(&[("count", "1")])).is_empty());
    }
}

#[test]
fn i18n_plural_forms_en_us() {
    let engine = i18n_engine();
    let one = engine.localize_for_locale(
        "en_US",
        I18nKeys::NotifFailedAssets,
        &vars(&[("count", "1")]),
    );
    assert_eq!(
        one,
        "HyperWM failed to load 1 essential asset, blame your distro's packager for doing a bad job at packaging!"
    );
    let two = engine.localize_for_locale(
        "en_US",
        I18nKeys::NotifFailedAssets,
        &vars(&[("count", "2")]),
    );
    assert_eq!(
        two,
        "HyperWM failed to load 2 essential assets, blame your distro's packager for doing a bad job at packaging!"
    );
    // the singular branch is taken for a count of at most 1, so it also covers 0
    let zero = engine.localize_for_locale(
        "en_US",
        I18nKeys::NotifFailedAssets,
        &vars(&[("count", "0")]),
    );
    assert!(zero.contains("0 essential asset,"));
}

#[test]
fn i18n_plural_forms_czech_have_three_forms() {
    let engine = i18n_engine();
    let f = |n: &str| {
        engine.localize_for_locale("cs_CZ", I18nKeys::NotifFailedAssets, &vars(&[("count", n)]))
    };
    assert!(f("1").contains("1 nezbytnou součást."));
    assert!(f("3").contains("3 nezbytné součásti."));
    assert!(f("4").contains("4 nezbytné součásti."));
    assert!(f("5").contains("5 nezbytných součástí."));
}

#[test]
fn i18n_plural_forms_croatian_follow_the_conditions() {
    let engine = i18n_engine();
    let f = |n: &str| {
        engine.localize_for_locale("hr_HR", I18nKeys::NotifFailedAssets, &vars(&[("count", n)]))
    };
    // n % 10 <= 1 && n % 100 != 11: the first form
    assert!(f("1").contains("1 neophodnu komponentu"));
    assert!(f("21").contains("21 neophodnu komponentu"));
    assert!(f("10").contains("10 neophodnu komponentu"));
    // n % 10 <= 4 && n % 100 > 14: the second form (the conditions, as written)
    assert!(f("24").contains("24 neophodne komponente"));
    // everything else: the third
    assert!(f("11").contains("11 neophodnih komponenata"));
    assert!(f("3").contains("3 neophodnih komponenata"));
    assert!(f("5").contains("5 neophodnih komponenata"));
}

#[test]
fn i18n_plural_forms_polish_deprecated_options() {
    let engine = i18n_engine();
    let f = |n: &str| {
        engine.localize_for_locale(
            "pl_PL",
            I18nKeys::NotifDeprecatedConfigOpts,
            &vars(&[("count", n)]),
        )
    };
    assert_eq!(
        f("1"),
        "1 przestarzała opcja konfiguracji jest w użyciu. Sprawdź hyperctl deprecated-config po więcej informacji."
    );
    assert_eq!(
        f("3"),
        "3 przestarzałe opcje konfiguracji są w użyciu. Sprawdź hyperctl deprecated-config po więcej informacji."
    );
    assert_eq!(
        f("22"),
        "22 przestarzałe opcje konfiguracji są w użyciu. Sprawdź hyperctl deprecated-config po więcej informacji."
    );
    assert_eq!(
        f("5"),
        "5 przestarzałych opcji konfiguracji jest w użyciu. Sprawdź hyperctl deprecated-config po więcej informacji."
    );
    // 12..14 are excluded from the second form
    assert_eq!(
        f("12"),
        "12 przestarzałych opcji konfiguracji jest w użyciu. Sprawdź hyperctl deprecated-config po więcej informacji."
    );
}

#[test]
fn i18n_plural_forms_polish_failed_assets_only_one_is_singular() {
    let engine = i18n_engine();
    let f = |n: &str| {
        engine.localize_for_locale("pl_PL", I18nKeys::NotifFailedAssets, &vars(&[("count", n)]))
    };
    assert!(f("1").contains("1 kluczowego zasobu"));
    // the Polish singular branch needs a count of exactly 1, so 0 takes the plural
    assert!(f("0").contains("0 kluczowych zasobów"));
}

#[test]
#[should_panic]
fn i18n_plural_function_panics_without_count() {
    // a missing `count` variable is a panic
    let engine = i18n_engine();
    let _ = engine.localize_for_locale("en_US", I18nKeys::NotifFailedAssets, &HashMap::new());
}

#[test]
fn i18n_localize_prefers_the_configured_locale() {
    let engine = i18n_engine();
    let none = HashMap::new();
    let slot = ConfigSlot::shared(ConfigData::String("de_DE".to_string()), true);
    let served = slot.clone();
    set_populate_hook(Some(Rc::new(move |name: &str| {
        (name == "general:locale").then(|| served.clone())
    })));
    flush_caches();

    // `general:locale` set: that locale
    assert_eq!(
        engine.localize(I18nKeys::AnrTitle, &none),
        "Anwendung Reagiert Nicht"
    );

    slot.set_data(ConfigData::String("pl_PL".to_string()));
    assert_eq!(
        engine.localize(I18nKeys::AnrTitle, &none),
        "Aplikacja Nie Odpowiada"
    );

    // empty: the system locale, which falls back to text in any case
    slot.set_data(ConfigData::String(String::new()));
    assert!(!engine.localize(I18nKeys::AnrTitle, &none).is_empty());

    set_populate_hook(None);
    flush_caches();
}
