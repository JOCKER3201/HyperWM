// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::i18n::{I18nEngine, TranslationVarMap};

const TXT_KEY_HELLO: u64 = 0;
const TXT_KEY_I_HAVE_APPLES: u64 = 1;
const TXT_KEY_FALLBACK: u64 = 2;

fn vars(pairs: &[(&str, &str)]) -> TranslationVarMap {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn count(m: &TranslationVarMap) -> i32 {
    m["count"].parse().unwrap()
}

#[test]
fn i18n_engine() {
    let engine = I18nEngine::new();
    let none = TranslationVarMap::new();

    engine.set_fallback_locale("en_US");

    engine.register_entry("en_US", TXT_KEY_HELLO, "Hello World!".to_string());
    engine.register_entry_fn("en_US", TXT_KEY_I_HAVE_APPLES, |m| {
        if count(m) == 1 {
            "I have {count} apple.".to_string()
        } else {
            "I have {count} apples.".to_string()
        }
    });
    engine.register_entry("en_US", TXT_KEY_FALLBACK, "Fallback string!".to_string());

    engine.register_entry("pl_PL", TXT_KEY_HELLO, "Witaj świecie!".to_string());
    engine.register_entry_fn("pl_PL", TXT_KEY_I_HAVE_APPLES, |m| {
        let count = count(m);
        if count == 1 {
            "Mam {count} jabłko.".to_string()
        } else if count < 5 {
            "Mam {count} jabłka.".to_string()
        } else {
            "Mam {count} jabłek.".to_string()
        }
    });

    engine.register_entry(
        "es_XX",
        TXT_KEY_FALLBACK,
        "I don't speak spanish".to_string(),
    );
    engine.register_entry(
        "es_ES",
        TXT_KEY_FALLBACK,
        "I don't speak spanish here either".to_string(),
    );
    engine.register_entry(
        "ts_TST",
        TXT_KEY_FALLBACK,
        "Hello {var1} world {var2}".to_string(),
    );

    engine.register_entry("am", TXT_KEY_FALLBACK, "Amongus!".to_string());

    assert_eq!(
        engine.localize_entry("en_US", TXT_KEY_HELLO, &none),
        "Hello World!"
    );
    assert_eq!(
        engine.localize_entry("pl_PL", TXT_KEY_HELLO, &none),
        "Witaj świecie!"
    );
    assert_eq!(
        engine.localize_entry("de_DE", TXT_KEY_HELLO, &none),
        "Hello World!"
    );

    let n = |c: &str| vars(&[("count", c)]);

    assert_eq!(
        engine.localize_entry("en_US", TXT_KEY_I_HAVE_APPLES, &n("1")),
        "I have 1 apple."
    );
    assert_eq!(
        engine.localize_entry("en_US", TXT_KEY_I_HAVE_APPLES, &n("2")),
        "I have 2 apples."
    );

    assert_eq!(
        engine.localize_entry("pl_PL", TXT_KEY_I_HAVE_APPLES, &n("1")),
        "Mam 1 jabłko."
    );
    assert_eq!(
        engine.localize_entry("pl_PL", TXT_KEY_I_HAVE_APPLES, &n("2")),
        "Mam 2 jabłka."
    );
    assert_eq!(
        engine.localize_entry("pl_PL", TXT_KEY_I_HAVE_APPLES, &n("5")),
        "Mam 5 jabłek."
    );

    assert_eq!(
        engine.localize_entry("pl", TXT_KEY_I_HAVE_APPLES, &n("5")),
        "Mam 5 jabłek."
    );

    assert_eq!(
        engine.localize_entry("pl_XX", TXT_KEY_I_HAVE_APPLES, &n("5")),
        "Mam 5 jabłek."
    );
    assert_eq!(
        engine.localize_entry("en_XX", TXT_KEY_I_HAVE_APPLES, &n("2")),
        "I have 2 apples."
    );

    assert_eq!(
        engine.localize_entry("es_YY", TXT_KEY_FALLBACK, &none),
        "I don't speak spanish here either"
    );
    assert_eq!(
        engine.localize_entry("es_XX", TXT_KEY_FALLBACK, &none),
        "I don't speak spanish"
    );

    assert_eq!(
        engine.localize_entry("pl_PL", TXT_KEY_FALLBACK, &none),
        "Fallback string!"
    );

    assert_eq!(
        engine.localize_entry("am_AM", TXT_KEY_FALLBACK, &none),
        "Amongus!"
    );

    // test weird translations
    engine.register_entry("ts", TXT_KEY_HELLO, "count}".to_string());
    assert_eq!(
        engine.localize_entry("ts", TXT_KEY_HELLO, &n("1")),
        "count}"
    );

    engine.register_entry("ts", TXT_KEY_HELLO, "{count".to_string());
    assert_eq!(
        engine.localize_entry("ts", TXT_KEY_HELLO, &n("1")),
        "{count"
    );

    assert_eq!(
        engine.localize_entry("ts", 42069 /* invalid key */, &n("1")),
        ""
    );

    assert_eq!(
        engine.localize_entry(
            "ts_TST",
            TXT_KEY_FALLBACK,
            &vars(&[("var1", "hi"), ("var2", "!")])
        ),
        "Hello hi world !"
    );
    // Order shouldn't matter
    assert_eq!(
        engine.localize_entry(
            "ts_TST",
            TXT_KEY_FALLBACK,
            &vars(&[("var2", "!"), ("var1", "hi")])
        ),
        "Hello hi world !"
    );
}
