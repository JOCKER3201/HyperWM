// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `extract_locale` is `pub` so the tests can reach it.

pub fn extract_locale(locale: &str) -> String {
    // localeStr is very arbitrary... from my testing, it can be:
    // en_US.UTF-8
    // LC_CTYPE=en_US
    // POSIX
    // *
    //
    // We only return e.g. en_US or pl_PL, or pl

    if locale == "POSIX" {
        return "en_US".to_string();
    }
    if locale == "*" {
        return "en_US".to_string();
    }

    let mut locale = locale.to_string();

    if let Some(pos) = locale.find("LC_MESSAGES=") {
        locale = locale[pos + 12..].to_string();
    } else if let Some(pos) = locale.find('=') {
        locale = locale[pos + 1..].to_string();
    }

    if let Some(pos) = locale.find('.') {
        locale.truncate(pos);
    }

    locale
}

pub struct I18nLocale {
    locale: String,
    raw_full_locale: String,
}

impl I18nLocale {
    /// Only the engine constructs locales.
    pub(crate) fn new(full_locale: String) -> Self {
        Self {
            locale: extract_locale(&full_locale),
            raw_full_locale: full_locale,
        }
    }

    pub fn locale(&self) -> String {
        self.locale.clone()
    }

    pub fn stem(&self) -> String {
        if let Some(pos) = self.locale.find('_') {
            return self.locale[..pos].to_string();
        }
        self.locale.clone()
    }

    pub fn full(&self) -> String {
        self.raw_full_locale.clone()
    }
}
