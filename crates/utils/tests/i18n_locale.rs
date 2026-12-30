// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::i18n::extract_locale;

#[test]
fn i18n_locale() {
    assert_eq!(extract_locale("pl_PL.UTF-8"), "pl_PL");
    assert_eq!(extract_locale("POSIX"), "en_US");
    assert_eq!(extract_locale("*"), "en_US");
    assert_eq!(extract_locale("LC_CTYPE=pl_PL.UTF-8"), "pl_PL");
}
