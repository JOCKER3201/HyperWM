//! Translation engine and locale parsing.

pub mod i18n_engine;
pub mod i18n_locale;

pub use i18n_engine::{I18nEngine, TranslationFn, TranslationVarMap};
pub use i18n_locale::{I18nLocale, extract_locale};
