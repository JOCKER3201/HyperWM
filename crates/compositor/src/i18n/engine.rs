// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: runtime. `TRANSLATIONS` is the table of every translation entry
// (1142 of them, 40 locales, 36 keys).
//
// `I18nKeys` lists the keys; `ALL` lists them in table order.
// The entries are the static table `TRANSLATIONS` (`Entry { locale, key, translation }`), registered in a loop; a `Translation::Func` picks a plural form (its strings are `&'static str`).
// The engine's state is the fields `utils_engine` and `locale_str` of the one engine `i18n_engine()` hands out.
// The `count` variable is parsed with `stoi(&vars["count"]).unwrap()`: a missing variable or a non-number panics.
// A `general:locale` that is not populated yet (no configuration manager, as in unit tests) counts as empty, so the system locale is used.
// The default for the variables of `localize(key, vars)` is written at the call sites; `localize_for_locale` is its last step, for callers and tests that pick the locale.

use hyperwm_utils::i18n::i18n_engine::{I18nEngine as UtilsI18nEngine, TranslationVarMap};
use hyperwm_utils::memory::{Object, Sp, make_shared};
use hyperwm_utils::string::stoi;

use crate::config::config_value::ConfigValue;

/// The keys of the translatable texts.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum I18nKeys {
    AnrTitle,
    AnrContent,
    AnrOptionTerminate,
    AnrOptionWait,
    AnrPropUnknown,
    PermissionRequestUnknown,
    PermissionRequestScreencopy,
    PermissionRequestCursorPos,
    PermissionRequestPlugin,
    PermissionRequestKeyboard,
    PermissionRequestInputCapture,
    PermissionUnknownName,
    PermissionTitle,
    PermissionPersistenceHint,
    PermissionAllow,
    PermissionAllowAndRemember,
    PermissionAllowOnce,
    PermissionDeny,
    PermissionUnknownWaylandApp,
    NotifExternalXdgDesktop,
    NotifNoDialogHelper,
    NotifFailedAssets,
    NotifInvalidMonitorLayout,
    NotifMonitorModeFail,
    NotifMonitorAutoScale,
    NotifFailedToLoadPlugin,
    NotifCmReloadFailed,
    NotifWideColorNot10b,
    NotifNoWatchdog,
    NotifDeprecatedConfigOpts,
    NotifNoFp16,
    SafeModeTitle,
    SafeModeDescription,
    SafeModeButtonOpenCrashReportDir,
    SafeModeButtonLoadConfig,
    SafeModeButtonUnderstood,
}

impl I18nKeys {
    /// Every key, in table order.
    pub const ALL: [I18nKeys; 36] = [
        I18nKeys::AnrTitle,
        I18nKeys::AnrContent,
        I18nKeys::AnrOptionTerminate,
        I18nKeys::AnrOptionWait,
        I18nKeys::AnrPropUnknown,
        I18nKeys::PermissionRequestUnknown,
        I18nKeys::PermissionRequestScreencopy,
        I18nKeys::PermissionRequestCursorPos,
        I18nKeys::PermissionRequestPlugin,
        I18nKeys::PermissionRequestKeyboard,
        I18nKeys::PermissionRequestInputCapture,
        I18nKeys::PermissionUnknownName,
        I18nKeys::PermissionTitle,
        I18nKeys::PermissionPersistenceHint,
        I18nKeys::PermissionAllow,
        I18nKeys::PermissionAllowAndRemember,
        I18nKeys::PermissionAllowOnce,
        I18nKeys::PermissionDeny,
        I18nKeys::PermissionUnknownWaylandApp,
        I18nKeys::NotifExternalXdgDesktop,
        I18nKeys::NotifNoDialogHelper,
        I18nKeys::NotifFailedAssets,
        I18nKeys::NotifInvalidMonitorLayout,
        I18nKeys::NotifMonitorModeFail,
        I18nKeys::NotifMonitorAutoScale,
        I18nKeys::NotifFailedToLoadPlugin,
        I18nKeys::NotifCmReloadFailed,
        I18nKeys::NotifWideColorNot10b,
        I18nKeys::NotifNoWatchdog,
        I18nKeys::NotifDeprecatedConfigOpts,
        I18nKeys::NotifNoFp16,
        I18nKeys::SafeModeTitle,
        I18nKeys::SafeModeDescription,
        I18nKeys::SafeModeButtonOpenCrashReportDir,
        I18nKeys::SafeModeButtonLoadConfig,
        I18nKeys::SafeModeButtonUnderstood,
    ];
}

/// The text of one translation entry.
pub enum Translation {
    Text(&'static str),
    Func(fn(&TranslationVarMap) -> &'static str),
}

/// One translation of a key for a locale.
pub struct Entry {
    pub locale: &'static str,
    pub key: I18nKeys,
    pub translation: Translation,
}

/// The translation engine: it localizes a key for the configured locale.
pub struct I18nEngine {
    utils_engine: UtilsI18nEngine,
    locale_str: String,
}

impl Object for I18nEngine {}
hyperwm_utils::impl_castable!(I18nEngine);

thread_local! {
    static ENGINE: Sp<I18nEngine> = make_shared(I18nEngine::new());
}

pub fn i18n_engine() -> Sp<I18nEngine> {
    ENGINE.with(|e| e.clone())
}

impl Default for I18nEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl I18nEngine {
    /// Creates a new instance.
    pub fn new() -> I18nEngine {
        let utils_engine = UtilsI18nEngine::new();
        utils_engine.set_fallback_locale("en_US");
        let locale_str = utils_engine.get_system_locale().locale();

        for entry in TRANSLATIONS {
            match &entry.translation {
                Translation::Text(text) => {
                    utils_engine.register_entry(entry.locale, entry.key as u64, (*text).to_string())
                }
                Translation::Func(f) => {
                    let f = *f;
                    utils_engine.register_entry_fn(entry.locale, entry.key as u64, move |vars| {
                        f(vars).to_string()
                    })
                }
            }
        }

        I18nEngine {
            utils_engine,
            locale_str,
        }
    }

    /// `localize`.
    pub fn localize(&self, key: I18nKeys, vars: &TranslationVarMap) -> String {
        thread_local! {
            static CONFIG_LOCALE: ConfigValue<String> = ConfigValue::new("general:locale");
        }
        let config_locale = CONFIG_LOCALE.with(|c| if c.good() { c.get() } else { String::new() });
        let locale = if !config_locale.is_empty() {
            config_locale
        } else {
            self.locale_str.clone()
        };
        self.localize_for_locale(&locale, key, vars)
    }

    pub fn localize_for_locale(
        &self,
        locale: &str,
        key: I18nKeys,
        vars: &TranslationVarMap,
    ) -> String {
        self.utils_engine.localize_entry(locale, key as u64, vars)
    }
}

/// Every translation entry of the engine.
pub static TRANSLATIONS: &[Entry] = &[
    Entry {
        locale: "be_BY",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Праграма не адказвае"),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Праграма {title} - {class} не адказвае.\nШто хочаце з ёй зрабіць?",
        ),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Прымусова спыніць"),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Пачакаць"),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(невядома)"),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("Праграма <b>{app}</b> запытвае невядомы дазвол."),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Праграма <b>{app}</b> спрабуе здымаць экран.\n\nЦі хочаце дазволіць?",
        ),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Праграма <b>{app}</b> спрабуе загрузіць плагін: <b>{plugin}</b>.\n\nХочаце дазволіць?",
        ),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Выяўленая новая клавіятура: <b>{keyboard}</b>.\n\nХочаце дазволіць яе выкарыстанне?",
        ),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(невядома)"),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Запыт дазволу"),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Падказка: вы можаце задаць пастаянныя правілы для гэтага ў файле канфігурацыі HyperWM.",
        ),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Дазволіць"),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Дазволіць і запомніць"),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Дазволіць аднойчы"),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Забараніць"),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text(
            "Невядомая праграма (Ідэнтыфікатар кліента wayland {wayland_id})",
        ),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Выглядае, што вашая пераменная асяроддзя XDG_CURRENT_DESKTOP зададзеная звонку, цяперашняе значэнне: {value}.\nГэта можа выклікаць праблемы, калі гэта не зроблена наўмысна.",
        ),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "У вашай сістэме не ўсталяваны hyperwm-dialog, што выкарыстоўваецца для некаторых дыялогавых вокнаў. Разгледзьце ўсталёўку пакета.",
        ),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM не змог загрузіць {count} важны рэсурс, вінавацьце ў гэтым адказнага за зборку пакетаў для свайго дыстрыбутыва!";
            }
            "HyperWM не змог загрузіць {count} важных рэсурсаў, вінавацьце ў гэтым адказнага за зборку пакетаў для свайго дыстрыбутыва!"
        }),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Макет манітораў наладжаны некарэктна. Манітор {name} накладаецца на іншы(я) манітор(ы).\nДля падрабязнасцей звярніцеся да Wiki (Старонка Monitors). Гэта <b>абавязкова</b> створыць праблемы.",
        ),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Манітор {name} не змог наладзіць ніводны з запатрабаваных рэжымаў, аварыйна ўжыты рэжым {mode}.",
        ),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Няверна зададзены маштаб для манітора {name}: {scale}, ужываецца прапанаваны маштаб: {fixed_scale}",
        ),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Не атрымалася загрузіць плагін {name}: {error}"),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Не атрымалася перазагрузіць шэйдар CM, аварыйна ўжываецца rgba/rgbx.",
        ),
    },
    Entry {
        locale: "be_BY",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Манітор {name}: пашыраны каляровы дыяпазон уключаны, але экран не ў рэжыме 10-біт.",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("অ্যাপ্লিকেশন সাড়া দিচ্ছে না"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "অ্যাপ্লিকেশন {title} - {class} সাড়া দিচ্ছে না।\nআপনি এটি নিয়ে কি করতে চান?",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("বন্ধ করুন"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("অপেক্ষা করুন"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(অজানা)"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("একটি অ্যাপ্লিকেশন <b>{app}</b> একটি অজানা অনুমতির অনুরোধ করছে।"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "একটি অ্যাপ্লিকেশন <b>{app}</b> আপনার স্ক্রিন রেকর্ড করার চেষ্টা করছে।\n\nআপনি কি এটি অনুমতি দিতে চান?",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "একটি অ্যাপ্লিকেশন <b>{app}</b> একটি প্লাগইন লোড করার চেষ্টা করছে: <b>{plugin}</b>।\n\nআপনি কি এটি অনুমতি দিতে চান?",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "একটি নতুন কীবোর্ড সনাক্ত করা হয়েছে: <b>{keyboard}</b>।\n\nআপনি কি এটি কাজ করতে অনুমতি দিতে চান?",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(অজানা)"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("অনুমতির অনুরোধ"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "টিপ: আপনি HyperWM কনফিগারেশন ফাইলে এর জন্য স্থায়ী নিয়ম সেট করতে পারেন।",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("অনুমতি দিন"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("অনুমতি দিন এবং মনে রাখুন"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("একবার অনুমতি দিন"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("প্রত্যাখ্যান করুন"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("অজানা অ্যাপ্লিকেশন (wayland ক্লায়েন্ট ID {wayland_id})"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "আপনার XDG_CURRENT_DESKTOP পরিবেশ পরিবর্তনশীল বাহ্যিকভাবে পরিচালিত হচ্ছে বলে মনে হচ্ছে, বর্তমান মান: {value}।\nএটি সমস্যা সৃষ্টি করতে পারে যদি না এটি ইচ্ছাকৃত হয়।",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "আপনার সিস্টেমে hyperwm-dialog ইনস্টল নেই যা কিছু ডায়ালগের জন্য ব্যবহৃত হয়। এটি ইনস্টল করার কথা বিবেচনা করুন।",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM {count}টি প্রয়োজনীয় সম্পদ লোড করতে ব্যর্থ হয়েছে, খারাপ প্যাকেজিং কাজের জন্য আপনার ডিস্ট্রো প্যাকেজারদের দোষ দিন!";
            }
            "HyperWM {count}টি প্রয়োজনীয় সম্পদ লোড করতে ব্যর্থ হয়েছে, খারাপ প্যাকেজিং কাজের জন্য আপনার ডিস্ট্রো প্যাকেজারদের দোষ দিন!"
        }),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "আপনার মনিটর লেআউট ভুলভাবে কনফিগার করা হয়েছে। মনিটর {name} লেআউটে অন্য মনিটর(গুলি) এর সাথে ওভারল্যাপ করছে।\nবিস্তারিত জানতে wiki (Monitors page) দেখুন। এটি <b>অবশ্যই</b> সমস্যা সৃষ্টি করবে।",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "মনিটর {name} কোনো অনুরোধকৃত মোড সেট করতে পারেনি, মোড {mode} এ ফিরে যাচ্ছে।",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "মনিটর {name} এর জন্য অবৈধ স্কেল পাঠানো হয়েছে: {scale}, প্রস্তাবিত স্কেল ব্যবহার করা হচ্ছে: {fixed_scale}",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("প্লাগইন {name} লোড করতে ব্যর্থ: {error}"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("CM শেডার পুনরায় লোড করতে ব্যর্থ, rgba/rgbx এ ফিরে যাচ্ছে।"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "মনিটর {name}: ওয়াইড কালার গ্যামুট সক্রিয় কিন্তু স্ক্রিন 10-বিট মোডে নেই।",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "HyperWM start-hyperwm ছাড়া চালু করা হয়েছে। এটি অত্যন্ত সুপারিশকৃত নয় যদি না আপনি ডিবাগিং পরিবেশে থাকেন।",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("নিরাপদ মোড"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "HyperWM নিরাপদ মোডে চালু করা হয়েছে, যার মানে আপনার শেষ সেশন ক্র্যাশ হয়েছিল।\nনিরাপদ মোড আপনার কনফিগ লোড হওয়া থেকে প্রতিরোধ করে। আপনি এই পরিবেশে সমস্যা সমাধান করতে পারেন, অথবা নিচের বাটন দিয়ে আপনার কনফিগ লোড করতে পারেন।\nডিফল্ট কীবাইন্ড প্রযোজ্য: kitty এর জন্য SUPER+Q, মৌলিক রানারের জন্য SUPER+R, প্রস্থান করতে SUPER+M।\nHyperWM পুনরায় চালু করলে আবার স্বাভাবিক মোডে চালু হবে।",
        ),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("কনফিগ লোড করুন"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("ক্র্যাশ রিপোর্ট ডিরেক্টরি খুলুন"),
    },
    Entry {
        locale: "bn_BD",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("ঠিক আছে, এটি বন্ধ করুন"),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Applikationen Svarer Ikke"),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "En applikation {title} - {class} svarer ikke.\nHvad vil du gøre ved det?",
        ),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Luk"),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Vent"),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(ukendt)"),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "En applikation <b>{app}</b> forespørger en ukendt rettighed.",
        ),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "En applikation <b>{app}</b> forsøger at optage din skærm.\n\nVil du tillade dette?",
        ),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "En applikation <b>{app}</b> forsøger at indlæse et plugin: <b>{plugin}</b>.\n\nVil du tillade dette?",
        ),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Et nyt tastatur er fundet: <b>{keyboard}</b>.\n\nVil du tillade den at fungere?",
        ),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(ukendt)"),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Anmodning om tilladelse"),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Tip: Du kan indstille vedvarende regler for disse i HyperWM-konfigurationsfilen.",
        ),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Tillad"),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Tillad og husk"),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Tillad én gang"),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Nægt"),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Ukendt applikation (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Dit XDG_CURRENT_DESKTOP miljø ser ud til at være administreret externt, og den nuværende værdi er {value}.\nDette kan forårsage problemer, medmindre det er bevidst.",
        ),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Dit system har ikke hyperwm-dialog installeret. Dette er en runtime-afhængighed for nogle dialoger. Overvej at installere den.",
        ),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM kunne ikke indlæse {count} essentiale aktiver, skyd skylden på din distributions pakker for et dårligt stykke arbejde af pakningen!";
            }
            "HyperWM kunne ikke indlæse {count} essentiale aktiver, skyd skylden på din distributions pakker for et dårligt stykke arbejde af pakningen!"
        }),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Dit skærmlayout har en ukorrekt opsætning. Skærm {name} overlapper med andre skærm(e) i layoutet.\nLæs venligst wiki'en (Monitors page) for mere. Dette <b>vil</b> skabe problemer.",
        ),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Skærm {name} kunne ikke indlæse nogen af de ønskede tilstande, vender tilbage til tilstand {mode}.",
        ),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Ugyldig skalering sendt til skærm {name}: {scale}, bruger foreslået skalering: {fixed_scale}",
        ),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Kunne ikke indlæse plugin {name}: {error}"),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Genindlæsning af CM-shader mislykkedes, går tilbage til rgba/rgbx.",
        ),
    },
    Entry {
        locale: "da_DK",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Skærm {name}: wide color gamut er aktiveret men skærmen er ikke i 10-bit tilstand.",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Η εφαρμογή δεν αποκρίνεται"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Η εφαρμογή {title} - {class} δεν αποκρίνεται.\nΤι θέλετε να κάνετε;",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Τερματισμός"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Αναμονή"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(άγνωστο)"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("Μια εφαρμογή <b>{app}</b> ζητά μια άγνωστη άδεια."),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Μια εφαρμογή <b>{app}</b> προσπαθεί να καταγράψει την οθόνη σας.\n\nΘέλετε να το επιτρέψετε;",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::PermissionRequestCursorPos,
        translation: Translation::Text(
            "Μια εφαρμογή <b>{app}</b> προσπαθεί να καταγράψει τη θέση του δρομέα σας.\n\nΘέλετε να το επιτρέψετε;",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Μια εφαρμογή <b>{app}</b> προσπαθεί να φορτώσει ένα πρόσθετο: <b>{plugin}</b>.\n\nΘέλετε να το επιτρέψετε;",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Εντοπίστηκε νέο πληκτρολόγιο: <b>{keyboard}</b>.\n\nΘέλετε να επιτρέψετε τη λειτουργία του;",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(άγνωστο)"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Αίτημα άδειας"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Συμβουλή: μπορείτε να ορίσετε μόνιμους κανόνες γι' αυτά στο αρχείο ρυθμίσεων του HyperWM.",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Αποδοχή"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Αποδοχή και απομνημόνευση"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Αποδοχή μία φορά"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Απόρριψη"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text(
            "Άγνωστη εφαρμογή (αναγνωριστικό wayland πελάτη {wayland_id})",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Η μεταβλητή περιβάλλοντος XDG_CURRENT_DESKTOP φαίνεται να διαχειρίζεται εξωτερικά, με τρέχουσα τιμή: {value}.\nΑυτό μπορεί να προκαλέσει προβλήματα αν δεν είναι σκόπιμο.",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Το σύστημά σας δεν έχει εγκατεστημένο το hyperwm-dialog, το οποίο χρησιμοποιείται για ορισμένα παράθυρα διαλόγου. Σκεφτείτε να το εγκαταστήσετε.",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "Το HyperWM απέτυχε να φορτώσει {count} απαραίτητο πόρο, φταίει ο συντηρητής πακέτων της διανομής σας!";
            }
            "Το HyperWM απέτυχε να φορτώσει {count} απαραίτητους πόρους, φταίει ο συντηρητής πακέτων της διανομής σας!"
        }),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Η διάταξη των οθονών σας είναι εσφαλμένη. Η οθόνη {name} επικαλύπτεται με άλλη(ες) οθόνη(ες) στη διάταξη.\nΔείτε το wiki (σελίδα Monitors) για περισσότερα. Αυτό <b>θα</b> προκαλέσει προβλήματα.",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Η οθόνη {name} απέτυχε να ορίσει οποιαδήποτε ζητούμενη λειτουργία, επιστροφή στη λειτουργία {mode}.",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Μη έγκυρη κλίμακα για την οθόνη {name}: {scale}, χρησιμοποιείται η προτεινόμενη κλίμακα: {fixed_scale}",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Αποτυχία φόρτωσης πρόσθετου {name}: {error}"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Η επαναφόρτωση του CM shader απέτυχε, επιστροφή σε rgba/rgbx.",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Οθόνη {name}: η ευρεία γκάμα χρωμάτων είναι ενεργοποιημένη αλλά η οθόνη δεν βρίσκεται σε λειτουργία 10-bit.",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "Το HyperWM εκκινήθηκε χωρίς το start-hyperwm. Αυτό δεν συνιστάται εκτός αν βρίσκεστε σε περιβάλλον αποσφαλμάτωσης.",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("Ασφαλής λειτουργία"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "Το HyperWM εκκινήθηκε σε ασφαλή λειτουργία, που σημαίνει ότι η τελευταία σας συνεδρία κατέρρευσε.\nΗ ασφαλής λειτουργία αποτρέπει τη φόρτωση των ρυθμίσεών σας. Μπορείτε να αντιμετωπίσετε προβλήματα σε αυτό το περιβάλλον ή να φορτώσετε τις ρυθμίσεις σας με το παρακάτω κουμπί.\nΙσχύουν οι προεπιλεγμένες συντομεύσεις: SUPER+Q για kitty, SUPER+R για βασικό εκκινητή, SUPER+M για έξοδο.\nΗ επανεκκίνηση του HyperWM θα γίνει σε κανονική λειτουργία.",
        ),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("Φόρτωση ρυθμίσεων"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("Άνοιγμα φακέλου αναφορών κατάρρευσης"),
    },
    Entry {
        locale: "el_GR",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("Εντάξει, κλείσιμο"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Application Not Responding"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "An application {title} - {class} is not responding.\nWhat do you want to do with it?",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Terminate"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Wait"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(unknown)"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "An application <b>{app}</b> is requesting an unknown permission.",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "An application <b>{app}</b> is trying to capture your screen.\n\nDo you want to allow it to?",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionRequestCursorPos,
        translation: Translation::Text(
            "An application <b>{app}</b> is trying to capture your cursor position.\n\nDo you want to allow it to?",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "An application <b>{app}</b> is trying to load a plugin: <b>{plugin}</b>.\n\nDo you want to allow it to?",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "A new keyboard has been detected: <b>{keyboard}</b>.\n\nDo you want to allow it to operate?",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionRequestInputCapture,
        translation: Translation::Text(
            "An application <b>{app}</b> is trying to capture your inputs.\n\nDo you want to allow it to do so?",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(unknown)"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Permission request"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Hint: you can set persistent rules for these in the HyperWM config file.",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Allow"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Allow and remember"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Allow once"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Deny"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Unknown application (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Your XDG_CURRENT_DESKTOP environment seems to be managed externally, and the current value is {value}.\nThis might cause issues unless it's intentional.",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Your system does not have hyperwm-dialog installed. This is a runtime dependency for some dialogs. Consider installing it.",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM failed to load {count} essential asset, blame your distro's packager for doing a bad job at packaging!";
            }
            "HyperWM failed to load {count} essential assets, blame your distro's packager for doing a bad job at packaging!"
        }),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Your monitor layout is set up incorrectly. Monitor {name} overlaps with other monitor(s) in the layout.\nPlease see the wiki (Monitors page) for more. This <b>will</b> cause issues.",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Monitor {name} failed to set any requested modes, falling back to mode {mode}.",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Invalid scale passed to monitor {name}: {scale}, using suggested scale: {fixed_scale}",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Failed to load plugin {name}: {error}"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("CM shader reload failed, falling back to rgba/rgbx."),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitor {name}: wide color gamut is enabled but the display is not in 10-bit mode.",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "HyperWM was started without start-hyperwm. This is strongly discouraged unless you are in a debugging environment.",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::NotifDeprecatedConfigOpts,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "You are using {count} deprecated config option. Run hyperctl deprecated-config to see more information.";
            }
            "You are using {count} deprecated config options. Run hyperctl deprecated-config to see more information."
        }),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::NotifNoFp16,
        translation: Translation::Text(
            "Your GPU does not support rendering to FP16 buffers, some effects and CM settings might be unavailable.",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("Safe Mode"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "HyperWM has been launched in safe mode, which means your last session crashed.\nSafe mode prevents your config from being loaded. You can troubleshoot in this environment, or load your config with the button below.\nDefault keybinds apply: SUPER+Q for kitty, SUPER+R for a basic runner, SUPER+M to exit.\nRestarting HyperWM will launch in normal mode again.",
        ),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("Load config"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("Open crash report directory"),
    },
    Entry {
        locale: "en_US",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("Ok, close this"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("এপ্লিকেচনে উত্তৰ দিয়া নাই"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "এপ্লিকেচন {title} - {class}-এ উত্তৰ দিয়া নাই।\nআপুনি এয়াৰ লগত কি কৰিব বিচাৰে?",
        ),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("সমাপ্ত কৰক"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("অপেক্ষা কৰক"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(অজ্ঞাত)"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("এপ্লিকেচন <b>{app}</b>-এ এটা অজ্ঞাত অনুমতি বিচাৰিছে।"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "এটা এপ্লিকেচন <b>{app}</b>-এ আপোনাৰ স্ক্ৰীণ কেপচাৰ কৰিবলৈ চেষ্টা কৰিছে।\n\nআপুনি ইয়াক অনুমতি দিব বিচাৰেনে?",
        ),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "এপ্লিকেচন <b>{app}</b>-এ এটা প্লাগিন লোড কৰিবলৈ চেষ্টা কৰিছে: <b>{plugin}</b>।\n\nআপুনি ইয়াক অনুমতি দিব বিচাৰেনে?",
        ),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "এটা নতুন কিবৰ্ড ধৰা পৰিছে: <b>{keyboard}</b>।\n\nআপুনি ইয়াক চলাবলৈ অনুমতি দিব বিচাৰেনে?",
        ),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(অজ্ঞাত)"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("অনুমতিৰ অনুৰোধ"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "ইঙ্গিত: আপুনি হাইপাৰলেণ্ড কনফিগ ফাইলত এইবোৰৰ বাবে স্থায়ী নিয়ম স্থাপন কৰিব পাৰে।",
        ),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("অনুমতি দিয়ক"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("অনুমতি দি মনত ৰাখক"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("এবাৰ অনুমতি দিয়ক"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("অস্বীকাৰ কৰক"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("অজ্ঞাত এপ্লিকেচন (ৱেইলেণ্ড ক্লায়েণ্ট আইডি {wayland_id})"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "আপোনাৰ XDG_CURRENT_DESKTOP পৰিৱেশটো বাহ্যিকভাৱে পৰিচালিত হোৱা যেন লাগিছে, আৰু বৰ্তমানৰ মান হৈছে {value}।\nযদি ই ইচ্ছাকৃতভাৱে নহয়, তেনে হলে সমস্যাৰ সৃষ্টি হ'ব পাৰে।",
        ),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "আপোনাৰ চিষ্টেমত hyperwm-dialog ইনষ্টল কৰা নাই। কিছুমান ডাইলগৰ বাবে ই এটা ৰানটাইম নিৰ্ভৰশীলতা। ইয়াক ইনষ্টল কৰাৰ কথা চিন্তা কৰক।",
        ),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Text(
            "হাইপাৰলেণ্ড {count}-টা প্ৰয়োজনীয় সম্পদ লোড কৰাত অসফল হৈছে, বেয়া পেকজিং কৰাৰ বাবে আপোনাৰ ডিষ্ট্ৰ'ৰ পেকেজাৰক দোষাৰোপ কৰক!",
        ),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "আপোনাৰ মনিটৰৰ লেআউট ভুলকৈ ছেট কৰা হৈছে। মনিটৰ {name} লেআউটত আন মনিটৰ(সমূহ)ৰ সৈতে ওপৰা-উপৰি হৈ আছে।\nঅধিক তথ্যৰ বাবে অনুগ্ৰহ কৰি ৱিকি (মনিটৰ পৃষ্ঠা) চাওক। ই <b>সমস্যাৰ</b> সৃষ্টি কৰিব।",
        ),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "মনিটৰ {name}-এ কোনো অনুৰোধ কৰা মোড ছেট কৰাত অসফল হৈছে, মোড {mode}-লৈ ঘূৰি আহিছে।",
        ),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "মনিটৰ {name}: {scale}-লৈ অবৈধ মাপন দিয়া হৈছে, পৰামৰ্শ দিয়া মাপন ব্যৱহাৰ কৰা যাব: {fixed_scale}",
        ),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("প্লাগিন {name} লোড কৰাত অসফল হৈছে: {error}"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("CM শ্বেডাৰ ৰিলোড কৰাত অসফল হৈছে, rgba/rgbx-লৈ ঘূৰি আহিছে।"),
    },
    Entry {
        locale: "as_IN",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text("প্ৰসাৰিত ৰঙৰ বৰ্গ সক্ষম কৰা হৈছে কিন্তু ডিচপ্লে 10-বিট মোডত নাই।"),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Anwendung Reagiert Nicht"),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Eine Anwendung {title} - {class} reagiert nicht.\nWas möchten Sie damit tun?",
        ),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Beenden"),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Warten"),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(unbekannt)"),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "Eine Anwendung <b>{app}</b> fordert eine unbekannte Berechtigung an.",
        ),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Eine Anwendung <b>{app}</b> versucht Ihren Bildschrim aufzunehmen.\n\nMöchten Sie dies erlauben?",
        ),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Eine Anwendung <b>{app}</b> versucht ein Plugin zu laden: <b>{plugin}</b>.\n\nMöchten Sie dies erlauben?",
        ),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Eine neue Tastatur wurde erkannt: <b>{keyboard}</b>.\n\nMöchten Sie diese in Betrieb nehmen?",
        ),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(unbekannt)"),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Berechtigungsanfrage"),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Tip: Sie können dafür permanente Regeln in der HyperWM-Konfigurationsdatei festlegen.",
        ),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Erlauben"),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Erlauben und merken"),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Einmal erlauben"),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Verweigern"),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Unbekannte Anwendung (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Ihre XDG_CURRENT_DESKTOP umgebung scheint extern gemanagt zu werden, und der aktuelle Wert ist {value}.\nDies könnte zu Problemen führen sofern es nicht absichtlich so ist.",
        ),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Ihr System hat hyperwm-dialog nicht installiert. Dies ist eine Laufzeitabhängigkeit für einige Dialoge. Es ist empfohlen diese zu installieren.",
        ),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM konnte {count} essentielle Ressource nicht laden, geben Sie dem Packager ihrer Distribution die Schuld für ein schlechtes Package!";
            }
            "HyperWM konnte {count} essentielle Ressroucen nicht laden, geben Sie dem Packager ihrer Distribution die Schuld für ein schlechtes Package!"
        }),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Ihr Bildschirmlayout ist fehlerhaft aufgesetzt. Der Bildschirm {name} überlappt mit anderen Bildschirm(en) im Layout.\nBitte siehe im Wiki (Monitors Seite) für mehr Informationen. Dies <b>wird</b> zu Problemen führen.",
        ),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Bildschirm {name} konnte keinen der angeforderten Modi setzen fällt auf den Modus {mode} zurück.",
        ),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Ungültiger Skalierungsfaktor {scale} für Bildschirm {name}, es wird der empfohlene Faktor {fixed_scale} verwendet.",
        ),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Plugin {name} konnte nicht geladen werden: {error}"),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "CM shader konnte nicht neu geladen werden und es wird auf rgba/rgbx zurückgefallen.",
        ),
    },
    Entry {
        locale: "de_DE",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Bildschirm {name}: wide color gamut ist aktiviert aber der Bildschirm ist nicht im 10-bit Modus.",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Aawändig Reagiert Ned"),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "En Aawändig {title} - {class} reagiert ned.\nWas wend Sie demet mache?",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Beände"),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Warte"),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(onbekannt)"),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "En Aawändig <b>{app}</b> fordert en onbekannti Berächtigong aa.",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "En Aawändig <b>{app}</b> versuecht Ehre Beldscherm uufznäh.\n\nWend Sie das erlaube?",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "En Aawändig <b>{app}</b> versuecht es Plugin z'lade: <b>{plugin}</b>.\n\nWend Sie das erlaube?",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "En neui Tastatur esch erkönne worde: <b>{keyboard}</b>.\n\nWend sie die in Betreb nä?",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(onbekannt)"),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Berächtigongsaafrog"),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Tip: Sie chönd permanenti Regle deför i ehrere HyperWM-Konfigurationsdatei festlegge.",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Erlaube"),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Erlaube ond merke"),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Einisch erlaube"),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Verweigere"),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Onbekannti Aawändig (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Ehri XDG_CURRENT_DESKTOP omgäbig schiint extern gmanagt z'wärde, ond de aktuelli Wärt esch {value}.\nDas chönnt zo Problem füehre sofärn das ned absechtlech so esch.",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Ehres System hed hyperwm-dialog ned installiert. Das esch en Laufziitabhängigkeit för es paar Dialog. Es werd empfohle sie z'installiere.",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Text(
            "HyperWM hed {count} essentielli Ressource ned chönne lade, gäbed Sie im Packager vo ehrere Distribution schold för es schlächts Package!",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Ehres Beldschermlayout esch fählerhaft uufgsetzt. De Beldscherm {name} öberlappt met andere Beldscherm(e) im Layout.\nBitte lueged sie im Wiki (Monitors Siite) för meh Informatione. Das <b>werd</b> zo Problem füehre.",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "De Beldscherm {name} hed keine vode aagforderete Modi chönne setze, ond fallt uf de Modus {mode} zrogg.",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Ongöltige Skalierigsfaktor {scale} för de Beldscherm {name}, es werd de empfohleni Faktor {fixed_scale} verwändet.",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("S Plugin {name} hed ned chönne glade wärde: {error}"),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "CM shader hed ned chönne neu glade wärde, es werd uf rgba/rgbx zrogggfalle.",
        ),
    },
    Entry {
        locale: "de_CH",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Beldscherm {name}: wide color gamut esch aktiviert aber de Beldscherm esch ned im 10-bit Modus.",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("O aplicativo não está respondendo"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "O aplicativo {title} - {class} não está respondendo.\nO que você deseja fazer?",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Encerrar"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Esperar"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(Desconhecido)"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "O aplicativo <b>{app}</b> está pedindo uma permissão desconhecida.",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "O aplicativo <b>{app}</b> está tentando capturar sua tela.\n\nVocê deseja permitir?",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::PermissionRequestCursorPos,
        translation: Translation::Text(
            "O aplicativo <b>{app}</b> está tentando capturar a posição de seu cursor. \n\nVocê deseja permitir?",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "O aplicativo <b>{app}</b> está tentando carregar um plugin: <b>{plugin}</b>.\n\nVocê deseja permitir?",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Um novo teclado foi detectado: <b>{keyboard}</b>.\n\nVocê deseja permitir seu uso?",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(Desconhecido)"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Solicitação de permissão"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Dica: você pode definir regras persistentes para essas permissões no arquivo de configuração do HyperWM",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Permitir"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Permitir e lembrar"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Permitir uma vez"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Negar"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Aplicativo desconhecido (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Seu XDG_CURRENT_DESKTOP parece estar sendo gerenciado externamente, e atualmente é {value}.\nIsso pode causar problemas caso não seja intencional.",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Seu sistema não possui hyperwm-dialog instalado. Essa é uma dependência de execução para alguns diálogos. Considere instalá-lo.",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "O HyperWM falhou ao carregar {count} recurso essencial, culpe o empacotador da sua distro por fazer um péssimo trabalho!";
            }
            "O HyperWM falhou ao carregar {count} recursos essenciais, culpe o empacotador da sua distro por fazer um péssimo trabalho!"
        }),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Sua disposição de monitores está configurada incorretamente. O monitor {name} se sobrepõe a outro(s) monitor(es) na disposição.\nPor favor consulte a wiki (Monitors page) para mais informações. Isso <b>vai</b> causar problemas.",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "O monitor {name} falhou em definir qualquer um dos modos solicitados, voltando ao modo {mode}.",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Um fator de escala inválido foi passado para o monitor {name}: {scale}, usando o fator sugerido: {fixed_scale}",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Falha ao carregar o plugin {name}: {error}"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("Falha ao carregar o shader CM, voltando para rgba/rgbx."),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitor {name}: o modo de gama de cores amplo está ativado, mas a tela não está configurada para 10 bits.",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "HyperWM foi iniciado sem o comando start-hyperwm. Isso é altamente desaconselhável a menos que você esteja em um ambiente de depuração.",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("Modo seguro"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "HyperWM foi iniciado em modo seguro, o que significa que a sua última sessão falhou.\nO modo seguro impede que suas configurações sejam carregadas. Você pode solucionar esse problema neste ambiente ou carregar suas configurações com o botão abaixo. \nEsse ambiente usa os atalhos padrão: SUPER+Q para abrir kitty, SUPER+R para abrir o inicializador básico e SUPER+M para sair do HyperWM. \nReiniciar o HyperWM fará com que ele seja iniciado no modo normal novamente.",
        ),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("Carregar configurações"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("Abrir diretório de relatórios de falhas"),
    },
    Entry {
        locale: "pt_BR",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("Entendi, fechar"),
    },
    Entry {
        locale: "es",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("La aplicación no responde"),
    },
    Entry {
        locale: "es",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "La aplicación {title} - {class} no responde.\n¿Qué deseas hacer?",
        ),
    },
    Entry {
        locale: "es",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Forzar cierre"),
    },
    Entry {
        locale: "es",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Esperar"),
    },
    Entry {
        locale: "es",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(desconocido)"),
    },
    Entry {
        locale: "es",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "Una aplicación <b>{app}</b> está solicitando un permiso desconocido.",
        ),
    },
    Entry {
        locale: "es",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Una aplicación <b>{app}</b> está intentando capturar la pantalla.\n\n¿Deseas permitirlo?",
        ),
    },
    Entry {
        locale: "es",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Una aplicación <b>{app}</b> está intentando cargar un plugin: <b>{plugin}</b>.\n\n¿Deseas permitirlo?",
        ),
    },
    Entry {
        locale: "es",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Se ha detectado un nuevo teclado: <b>{keyboard}</b>.\n\n¿Deseas permitir su uso?",
        ),
    },
    Entry {
        locale: "es",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(desconocido)"),
    },
    Entry {
        locale: "es",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Solicitud de permiso"),
    },
    Entry {
        locale: "es",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Sugerencia: puedes establecer reglas persistentes para estos permisos en el archivo de configuración de HyperWM.",
        ),
    },
    Entry {
        locale: "es",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Permitir"),
    },
    Entry {
        locale: "es",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Permitir y recordar"),
    },
    Entry {
        locale: "es",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Permitir una vez"),
    },
    Entry {
        locale: "es",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Denegar"),
    },
    Entry {
        locale: "es",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text(
            "Aplicación desconocida (ID de cliente de Wayland: {wayland_id})",
        ),
    },
    Entry {
        locale: "es",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "La variable de entorno XDG_CURRENT_DESKTOP parece gestionarse externamente; su valor actual es {value}.\nEsto podría causar problemas a menos que sea intencional.",
        ),
    },
    Entry {
        locale: "es",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Tu sistema no tiene instalado 'hyperwm-dialog'. Es una dependencia en tiempo de ejecución para algunos diálogos. Considera instalarlo.",
        ),
    },
    Entry {
        locale: "es",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "No se pudo cargar {count} recurso esencial. Contacta al empaquetador de tu distribución.";
            }
            "No se pudieron cargar {count} recursos esenciales. Contacta al empaquetador de tu distribución."
        }),
    },
    Entry {
        locale: "es",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "La configuración de tus monitores no es correcta. El monitor {name} se superpone con otros monitores en la disposición. Consulta la wiki (página Monitors, en inglés) para más información. Esto <b>provocará</b> problemas.",
        ),
    },
    Entry {
        locale: "es",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "El monitor {name} no pudo configurar ninguno de los modos solicitados y ha vuelto al modo {mode}.",
        ),
    },
    Entry {
        locale: "es",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Se pasó una escala no válida al monitor {name}: {scale}; se usará la escala sugerida: {fixed_scale}",
        ),
    },
    Entry {
        locale: "es",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Error al cargar el plugin {name}: {error}"),
    },
    Entry {
        locale: "es",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("Error al recargar el shader CM; volviendo a rgba/rgbx."),
    },
    Entry {
        locale: "es",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitor {name}: la gama de color amplia está habilitada, pero la pantalla no está en modo de 10 bits.",
        ),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("برنامه پاسخ نمی‌دهد"),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "برنامه {title} - {class} پاسخی نمی‌دهد.\nمی‌خواهید چه کاری انجام شود؟",
        ),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("بستن برنامه"),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("صبر کنید"),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(نامشخص)"),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("برنامه <b>{app}</b> در حال درخواست یک مجوز ناشناخته است."),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "برنامه <b>{app}</b> می‌خواهد صفحه‌نمایش شما را ضبط کند.\n\nآیا اجازه می‌دهید؟",
        ),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "برنامه <b>{app}</b> می‌خواهد پلاگین <b>{plugin}</b> را بارگذاری کند.\n\nآیا اجازه می‌دهید پلاگین بارگذاری شود؟",
        ),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "یک کیبورد جدید شناسایی شد: <b>{keyboard}</b>.\n\nآیا اجازه استفاده از آن را صادر می‌کنید؟",
        ),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(نامشخص)"),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("درخواست مجوز"),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "نکته: می‌توانید قوانین دائمی مرتبط را در فایل تنظیمات هایپرلند تعریف کنید.",
        ),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("اجازه"),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("اجازه و ذخیره"),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("اجازه یک‌بار"),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("عدم اجازه"),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("برنامه ناشناخته (شناسه Wayland: {wayland_id})"),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "متغیر XDG_CURRENT_DESKTOP توسط محیطی خارجی تنظیم شده است و مقدار فعلی آن {value} است.\nاگر این کار عمدی نباشد ممکن است باعث ایجاد مشکل شود.",
        ),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "بستهٔ hyperwm-dialog در سیستم نصب نیست. این بسته برای برخی از پنجره‌ها و دیالوگ‌ها لازم است. نصب آن پیشنهاد می‌شود.",
        ),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "هایپرلند نتوانست یک فایل ضروری را بارگذاری کند؛ ممکن است بسته‌بندی توزیع مشکل داشته باشد.";
            }
            "هایپرلند نتوانست {count} فایل ضروری را بارگذاری کند؛ ممکن است بسته‌بندی توزیع مشکل داشته باشد."
        }),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "چیدمان مانیتورها صحیح نیست. مانیتور {name} با یک یا چند مانیتور دیگر تداخل دارد.\nبرای اطلاعات بیشتر به صفحهٔ مانیتورها در ویکی مراجعه کنید. این موضوع <b>حتماً</b> باعث مشکل می‌شود.",
        ),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "مانیتور {name} نتوانست هیچ‌کدام از حالت‌های درخواستی را اعمال کند؛ بازگشت به حالت {mode}.",
        ),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "مقیاس واردشده برای مانیتور {name} نامعتبر است: {scale}. مقیاس پیشنهادی اعمال شد: {fixed_scale}",
        ),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("بارگذاری پلاگین {name} با خطا روبه‌رو شد: {error}"),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "بارگذاری دوبارهٔ شیدر CM ناموفق بود؛ از حالت rgba/rgbx استفاده شد.",
        ),
    },
    Entry {
        locale: "fa_IR",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "مانیتور {name}: گسترهٔ رنگ وسیع فعال است اما نمایشگر در حالت ۱۰ بیتی نیست.",
        ),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Sovellus ei vastaa"),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Sovellus {title} - {class} ei vastaa.\nMitä haluat tehdä sille?",
        ),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Lopeta"),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Odota"),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(tuntematon)"),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("Sovellus <b>{app}</b> pyytää tuntematonta käyttöoikeutta."),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Sovellus <b>{app}</b> yrittää nauhoittaa näyttöäsi.\n\nHaluatko sallia nauhoituksen?",
        ),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Sovellus <b>{app}</b> yrittää ladata laajennusta: <b>{plugin}</b>.\n\nHaluatko sallia latauksen?",
        ),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Uusi näppäimistö havaittu: <b>{keyboard}</b>.\n\nHaluatko sallia sen toiminnan?",
        ),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(tuntematon)"),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Käyttöoikeuspyyntö"),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Vihje: voit asettaa nämä säännöt pysyvästi HyperWM konfiguraatio tiedostossa.",
        ),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Salli"),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Salli ja muista"),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Salli kerran"),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Kiellä"),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Tuntematon sovellus (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "XDG_CURRENT_DESKTOP ympäristösi näyttäisi olevan ulkoisesti hallittu, ja sen nykyinen arvo on {value}.\nTämä voi aiheuttaa ongelmia, jos sitä ei ole tehty tarkoituksella.",
        ),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Paketti hyperwm-dialog ei ole asennettuna järjestelmääsi. Jotkin dialogit tarvitsevat sitä. Harkitse sen asentamista.",
        ),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM epäonnistui olennaisen resurssin ({count}) latauksessa. Tämä johtuu todennäköisesti jakelusi virheellisestä pakkauksesta.";
            }
            "HyperWM epäonnistui olennaisten resurssien ({count}) latauksessa. Tämä johtuu todennäköisesti jakelusi virheellisestä pakkauksesta."
        }),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Näyttöjesi asettelu on virheellinen. Näyttö {name} on muiden näyttöjen päällä.\nLisätietoja löydät wikistä (Monitors sivu). Tämä <b>tulee aiheuttamaan</b> ongelmia.",
        ),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Näyttö {name} epäonnistui pyydetyn tilan asettamisessa, palataan tilaan {mode}.",
        ),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Näytölle {name} asetettu skaalaus: {scale} on virheellinen, asetetaan suositeltu skaalaus: {fixed_scale}.",
        ),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Laajennuksen {name} lataus epäonnistui: {error}"),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "CM varjostimen uudelleenlataus epäonnistui, palataan takaisin rgba/rgbx tilaan.",
        ),
    },
    Entry {
        locale: "fi_FI",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Näyttö {name}: laaja väriskaala on otettu käyttöön, mutta näyttö ei ole 10-bit tilassa.",
        ),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("L'application ne répond plus"),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "L'application {title} - {class} ne répond plus.\nQue voulez-vous faire?",
        ),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Forcer l'arrêt"),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Attendre"),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(inconnu)"),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "Une application <b>{app}</b> demande une autorisation inconnue.",
        ),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Une application <b>{app}</b> tente de capturer votre écran.\n\nVoulez-vous l'autoriser?",
        ),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Une application <b>{app}</b> tente de charger un module : <b>{plugin}</b>.\n\nVoulez-vous l'autoriser?",
        ),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Un nouveau clavier a été détecté : <b>{keyboard}</b>.\n\nVoulez-vous l'autoriser à fonctionner?",
        ),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(inconnu)"),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Demande d'autorisation"),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Astuce: vous pouvez définir des règles persistantes dans le fichier de configuration de HyperWM.",
        ),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Autoriser"),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Autoriser et mémoriser"),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Autoriser une fois"),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Refuser"),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Application inconnue (ID client wayland {wayland_id})"),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Votre variable d'environnement XDG_CURRENT_DESKTOP semble être gérée de manière externe, et sa valeur actuelle est {value}.\nCela peut provoquer des problèmes si ce n'est pas intentionnel.",
        ),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Votre système n'a pas hyperwm-dialog installé. C'est une dépendance d'éxécution pour certains dialogues. Envisagez de l'installer.",
        ),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM n'a pas pu charger {count} ressource essentielle, cela indique très probablement un problème dans le paquet de votre distribution.";
            }
            "HyperWM n'a pas pu charger {count} ressources essentielles, cela indique très probablement un problème dans le paquet de votre distribution."
        }),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Votre disposition d'écrans est incorrecte. Le moniteur {name} chevauche un ou plusieurs autres.\nVeuillez consulter le wiki (page Moniteurs) pouren savoir plus. Cela <b>causera</> des problèmes.",
        ),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Le moniteur {name} n'a pu appliquer les modes demandés, retour au mode {mode}.",
        ),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Échelle invalide pour le moniteur {name}: {scale}. Utilisation de l'échelle suggérée: {fixed_scale}.",
        ),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Échec du chargement du module {name} : {error}"),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Le rechargement du shader CM a échoué, retour aux formats rgba/rgbx",
        ),
    },
    Entry {
        locale: "fr_FR",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Moniteur {name} : l'espace colorimétrique étendu est activé, mais l'écran n'est pas en mode 10-bits.",
        ),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("एप्लिकेशन प्रतिक्रिया नहीं दे रहा है"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "एक एप्लिकेशन {title} - {class} प्रतिक्रिया नहीं दे रहा है।\nआप इसके साथ क्या करना चाहेंगे?",
        ),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("समाप्त करें"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("इंतजार करें"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(अज्ञात)"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("एक एप्लिकेशन <b>{app}</b> एक अज्ञात अनुमति का अनुरोध कर रहा है।"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "एक एप्लिकेशन <b>{app}</b> आपकी स्क्रीन कैप्चर करने की कोशिश कर रहा है।\n\nक्या आप इसे अनुमति देना चाहते हैं?",
        ),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "एक एप्लिकेशन <b>{app}</b> एक प्लगइन लोड करने की कोशिश कर रहा है: <b>{plugin}</b>.\n\nक्या आप इसे अनुमति देना चाहते हैं?",
        ),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "नया कीबोर्ड पाया गया: <b>{keyboard}</b>.\n\nक्या आप इसे काम करने की अनुमति देना चाहते हैं?",
        ),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(अज्ञात)"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("अनुमति अनुरोध"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "संकेत: आप HyperWM कॉन्फ़िग फ़ाइल में इनके लिए स्थायी नियम सेट कर सकते हैं।",
        ),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("अनुमति दें"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("अनुमति दें और याद रखें"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("एक बार अनुमति दें"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("अस्वीकार करें"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("अज्ञात एप्लिकेशन (wayland क्लाइंट ID {wayland_id})"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "आपका XDG_CURRENT_DESKTOP परिवेश बाहरी रूप से प्रबंधित लगता है, और वर्तमान मान {value} है।\nयह समस्या पैदा कर सकता है जब तक कि यह जानबूझकर न किया गया हो।",
        ),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "आपके सिस्टम में hyperwm-dialog इंस्टॉल नहीं है। यह कुछ संवादों के लिए एक रनटाइम निर्भरता है। इसे इंस्टॉल करने पर विचार करें।",
        ),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM {count} आवश्यक संसाधन लोड करने में विफल रहा, अपने डिस्ट्रो के पैकेजर को पैकेजिंग में खराब काम करने का दोष दें!";
            }
            "HyperWM {count} आवश्यक संसाधनों को लोड करने में विफल रहा, अपने डिस्ट्रो के पैकेजर को पैकेजिंग में खराब काम करने का दोष दें!"
        }),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "आपका मॉनिटर लेआउट गलत तरीके से सेट है। मॉनिटर {name} लेआउट में अन्य मॉनिटर(ओं) के साथ ओवरलैप कर रहा है।\nकृपया विकि  (Monitors पेज) देखें। यह <b>समस्याएँ</b> पैदा करेगा।",
        ),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "मॉनिटर {name} ने किसी भी अनुरोधित मोड को सेट करने में विफल रहा, मोड {mode} पर वापस जा रहा है।",
        ),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "मॉनिटर {name} को अवैध स्केल दिया गया: {scale}, सुझाया गया स्केल इस्तेमाल किया जा रहा है: {fixed_scale}",
        ),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("प्लगइन {name} लोड करने में विफल: {error}"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("CM शेडर रीलोड विफल हुआ, rgba/rgbx पर वापस जा रहा है।"),
    },
    Entry {
        locale: "hi_IN",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "मॉनिटर {name}: वाइड कलर गैम सक्षम है लेकिन डिस्प्ले 10-बिट मोड में नहीं है।",
        ),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Aplikasi Tidak Merespon"),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Aplikasi {title} - {class} tidak merespon.\nApa yang ingin Anda lakukan?",
        ),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Hentikan"),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Tunggu"),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(tidak diketahui)"),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("Aplikasi <b>{app}</b> meminta izin yang tidak dikenali."),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Aplikasi <b>{app}</b> mencoba merekam layar Anda.\n\nApakah Anda mengizinkannya?",
        ),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Aplikasi <b>{app}</b> mencoba memuat <i>plugin</i>: <b>{plugin}</b>.\n\nApakah Anda mengizinkannya?",
        ),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Keyboard baru terdeteksi: <b>{keyboard}</b>.\n\nApakah Anda mengizinkannya beroperasi?",
        ),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(tidak diketahui)"),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Permintaan Izin"),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Petunjuk: Anda dapat mengatur <i>rule</i> ini secara permanen di <i>file</i> konfigurasi HyperWM.",
        ),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Izinkan"),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Izinkan dan Ingat"),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Izinkan Sekali"),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Tolak"),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Aplikasi tidak dikenal (ID klien wayland {wayland_id})"),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Variabel <i>environment</i> XDG_CURRENT_DESKTOP Anda tampaknya dikelola secara eksternal, nilainya saat ini: {value}.\nHal ini dapat menyebabkan masalah, kecuali jika disengaja.",
        ),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "hyperwm-dialog belum terpasang di Sistem Anda. Paket tersebut merupakan dependensi <i>runtime</i> untuk beberapa dialog. Mohon untuk menginstalnya.",
        ),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM gagal memuat {count} aset penting. Salahkan pengelola paket distro Anda karena pengemasannya buruk!";
            }
            "HyperWM gagal memuat {count} aset penting. Salahkan pengelola paket distro Anda karena pengemasannya buruk!"
        }),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Susunan monitor Anda tidak benar. Monitor {name} tertumpuk dengan monitor lain.\nSilakan lihat wiki (halaman <i>Monitors</i>) untuk detailnya. Hal ini <b>pasti</b> akan menimbulkan masalah.",
        ),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Monitor {name} gagal menerapkan mode yang diminta, kembali ke mode {mode}.",
        ),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Skala tidak valid diberikan ke monitor {name}: {scale}, skala yang disarankan: {fixed_scale}",
        ),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Gagal memuat plugin {name}: {error}"),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("Gagal memuat ulang shader CM, kembali ke rgba/rgbx."),
    },
    Entry {
        locale: "id_ID",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitor {name}: <i>wide color gamut</i> aktif tetapi layar tidak dalam mode 10-bit.",
        ),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Aplikacija ne reagira"),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Aplikacija {title} - {class} ne reagira.\nŠto želiš napraviti s njom?",
        ),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Zaustavi"),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Pričekaj"),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(nepoznato)"),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("Aplikacija <b>{app}</b> zahtijeva nepoznatu dozvolu."),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Aplikacija <b>{app}</b> pokušava snimati vaš zaslon.\n\nŽeliš li dopustiti?",
        ),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Aplikacija <b>{app}</b> pokušava učitati dodatak: <b>{plugin}</b>.\n\nŽeliš li dopustiti?",
        ),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Otkrivena je nova tipkovnica: <b>{keyboard}</b>.\n\nŽeliš li omogućiti njen rad?",
        ),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(nepoznato)"),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Zahtjev za dozvolu"),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Savjet: za ovo možeš postaviti trajna pravila u HyperWM konfiguracijskoj datoteci.",
        ),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Dozvoli"),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Dozvoli i zapamti"),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Dozvoli samo ovaj put"),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Uskrati"),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Nepoznata aplikacija (ID wayland klijenta {wayland_id})"),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Izgleda da je tvoja XDG_CURRENT_DESKTOP okolina vanjski upravljana te je trenutna vrijednost {value}.\nOvo može izazvati problem, osim ako je namjerno.",
        ),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Na tvojem sustavu nije instaliran hyperwm-dialog. Ovo je ovisnost tijekom pokretanja nekih dijaloga. Preporučeno je da je instaliraš.",
        ),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no % 10 <= 1 && assets_no % 100 != 11 {
                return "HyperWM nije uspio učitati {count} neophodnu komponentu, krivi pakera svoje distribucije za loš posao pakiranja!";
            } else if assets_no % 10 <= 4 && assets_no % 100 > 14 {
                return "HyperWM nije uspio učitati {count} neophodne komponente, krivi pakera svoje distribucije za loš posao pakiranja!";
            }
            "HyperWM nije uspio učitati {count} neophodnih komponenata, krivi pakera svoje distribucije za loš posao pakiranja!"
        }),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Raspored tvojih monitora je krivo postavljen. Monitor {name} preklapa se s ostalim monitorom/ima u rasporedu.\nProvjeri wiki (Monitors stranicu) za više informacija. Ovo <b>hoće</b> izazvati probleme.",
        ),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Monitor {name} nije uspio odrediti zatražene načine rada, povratak na zadani način rada: {mode}.",
        ),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Nevažeći razmjer proslijeđen monitoru {name}: {scale}, koristi se predloženi razmjer: {fixed_scale}",
        ),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Učitavanje dodatka {name} nije uspjelo: {error}"),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Ponovno učitavanje CM shadera nije uspjelo, povratak na zadano: rgba/rgbx.",
        ),
    },
    Entry {
        locale: "hr_HR",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitor {name}: široki raspon boja je omogućen, ali ekran nije u 10-bitnom načinu rada.",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("L'applicazione non risponde"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Un'applicazione {title} - {class} non risponde.\nCosa vuoi fare?",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Termina"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Attendi"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(sconosciuto)"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "Un'applicazione <b>{app}</b> richiede un'autorizzazione sconosciuta.",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Un'applicazione <b>{app}</b> sta tentando di catturare il tuo schermo.\n\nVuoi autorizzarla?",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::PermissionRequestCursorPos,
        translation: Translation::Text(
            "Un'applicazione <b>{app}</b> sta tentando di leggere la posizione del cursore.\n\nVuoi autorizzarla?",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Un'applicazione <b>{app}</b> sta tentando di caricare un plugin: <b>{plugin}</b>.\n\nVuoi autorizzarla?",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "È stata rilevata una nuova tastiera: <b>{keyboard}</b>.\n\nVuoi autorizzarla a operare?",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(sconosciuto)"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Richiesta di autorizzazione"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Suggerimento: puoi impostare una regola persistente nel tuo file di configurazione di HyperWM.",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Consenti"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Consenti e ricorda"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Consenti una volta"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Nega"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Applicazione sconosciuta (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "L'ambiente XDG_CURRENT_DESKTOP sembra essere gestito esternamente, il valore attuale è {value}.\nSe non è voluto, potrebbe causare problemi.",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Sembra che hyperwm-dialog non sia installato. È una dipendenza richiesta per alcuni dialoghi che potresti voler installare.",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Text(
            "HyperWM non ha potuto caricare {count} asset, dai la colpa al packager della tua distribuzione per il suo cattivo lavoro!",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "I tuoi schermi sono configurati incorrettamente. Lo schermo {name} si sovrappone con altri nel layout.\nConsulta la wiki (voce Schermi) per altre informazioni. Questo <b>causerà</b> problemi.",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Lo schermo {name} non ha potuto impostare alcuna modalità richiesta, sarà usata la modalità {mode}.",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Fattore di scala non valido per lo schermo {name}: {scale}; verrà usato quello consigliato: {fixed_scale}",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Impossibile caricare il plugin {name}: {error}"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Impossibile ricaricare gli shader CM, verrà usato rgba/rgbx.",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Schermo {name}: la gamma di colori ampia è abilitata ma lo schermo non è in modalità 10-bit.",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "HyperWM è stato avviato senza start-hyperwm. Ciò è assolutamente sconsigliato a meno che tu non sia in un ambiente di debug.",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("Modalità sicura"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "HyperWM è stato avviato in modalità sicura, dato che l'ultima sessione è crashata.\nLa modalità sicura impedisce alla tua configurazione di essere caricata. Puoi risolvere i problemi in questo ambiente, o caricare la tua configurazione con il pulsante sottostante.\nVerranno usate le scorciatoie predefinite: SUPER+Q per kitty, SUPER+R per un runner di base, SUPER+M per uscire.\nAl riavvio HyperWM verrà avviato in modalità normale.",
        ),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("Carica la configurazione"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("Apri la cartella delle segnalazioni di crash"),
    },
    Entry {
        locale: "it_IT",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("Va bene, chiudi"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("アプリが応答しません"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::AnrContent,
        translation: Translation::Text("アプリ {title} - {class} が応答しません。\nどうしますか？"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("強制終了"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("待機"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("（不明）"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("アプリ <b>{app}</b> が権限を求めています。"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "アプリ <b>{app}</b> が画面をキャプチャしようとしています。\n\n許可しますか？",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "アプリ <b>{app}</b> がプラグイン <b>{plugin}</b> をロードしようとしています。\n\n許可しますか？",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "新しいキーボード <b>{keyboard}</b> が接続されました。\n\n使用を許可しますか？",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("（不明）"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("権限の要求"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "ヒント：永続的なルールを HyperWM の設定ファイルに記述できます。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("許可"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("許可して保存"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("今回だけ許可"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("却下"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("不明なアプリ（wayland クライアント ID {wayland_id}）"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "環境変数 XDG_CURRENT_DESKTOP は外部から {value} に設定されています。\n意図的なものでなければ、何らかの問題を起こすかもしれません。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "hyperwm-dialog がありません。このパッケージをインストールしてください。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Text(
            "{count} 個の必要なアセットをロードできません。ディストリビューションのパッケージ作成者にこの問題を報告してください。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "モニタのレイアウトが正しく設定されていません。モニタ {name} の表示領域が他のモニタと重複しています。\n詳細は Wiki の Monitor の項目を参照してください。これは<b>絶対に</b>問題を起こします。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "モニタ {name} のモード設定に失敗したため、モード {mode} を使用します。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "モニタ {name} のスケール設定が正しくないため、代わりにスケール {fixed_scale} を使用します。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text(
            "プラグイン {name} のロードで、エラー {error} が発生しました。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "CM シェーダのリロードに失敗したため、rgba/rgbx を使用します。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "広色域が有効なモニタ {name} を使用していますが、画面表示の設定は 10 ビットになっていません。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "start-hyperwm なしで HyperWM を実行しています。これは、デバッグ目的以外ではおすすめしません。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::NotifNoFp16,
        translation: Translation::Text(
            "お使いのGPUはFP16バッファがサポートしていないため、一部のエフェクトやCM設定を利用できない可能性があります。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::NotifDeprecatedConfigOpts,
        translation: Translation::Text(
            "廃止済みのオプションが{count}件使用されています。詳細は、hyperctl deprecated-configで確認してください。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("セーフモード"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "前回のセッションがクラッシュしました。HyperWM は設定ファイルをロードしない、セーフモードで動作しています。\n問題を解決するか、もしくは下のボタンで設定ファイルをロードしてください。\nデフォルトのキーバインドは、SUPER+Q が kitty、SUPER+R が簡素なランチャー、SUPER+M が HyperWM の終了です。\nHyperWM を再起動することで、ノーマルモードで動作します。",
        ),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("設定ファイルをロード"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("クラッシュレポートフォルダを開く"),
    },
    Entry {
        locale: "ja_JP",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("了解（このウィンドウを閉じる）"),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Lietotne nereaģē"),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Lietotne {title} - {class} nereaģē.\nKo jūs vēlaties darīt?",
        ),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Beigt procesu"),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Gaidīt"),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(nezināms)"),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("Lietotne <b>{app}</b> pieprasa nezināmu atļauju."),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Lietotne <b>{app}</b> mēģina lasīt no jūsu ekrāna.\n\nVai vēlaties to atļaut?",
        ),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Lietotne <b>{app}</b> mēģina ielādēt spraudni: <b>{plugin}</b>.\n\nVai vēlaties to atļaut?",
        ),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Ir atrasta jauna tastatūra: <b>{keyboard}</b>.\n\nVai vēlaties atļaut tās darbību?",
        ),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(nezināms)"),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Atļaujas pieprasījums"),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Padoms: HyperWM konfigurācijas failā varat arī iestatīt atļaujas.",
        ),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Atļaut"),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Atļaut un atcerēties"),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Atļaut vienreiz"),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Aizliegt"),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Nezināma lietotne (Wayland klienta ID {wayland_id})"),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Jūsu XDG_CURRENT_DESKTOP tiek ārēji pārvaldīts, tās vērtība ir {value}.\nTas var neapzināti izraisīt problēmas.",
        ),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Jums nav instalēts hyperwm-dialog. Šī pakotne ir nepieciešama dažiem dialogiem. Apsveriet tās instalēšanu.",
        ),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM nevarēja ielādēt {count} būtisku resursu, vainojiet sava distro iepakotāju par sliktu iepakošanu!";
            }
            "HyperWM nevarēja ielādēt {count} būtiskus resursus, vainojiet sava distro iepakotāju par sliktu iepakošanu!"
        }),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Jūsu monitora izkārtojums ir nepareizi iestatīts. Monitors {name} pārklājas ar citiem izkārtojumā iestatītajiem monitoriem.\nLūdzu apskatieties (Monitoru lapā),lai uzzinātu vairāk. Tas <b>radīs</b> problēmas.",
        ),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Monitoram {name} neizdevās iestatīt nevienu no pieprasītajiem režīmiem, izmantojam {mode}.",
        ),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Monitoram {name} ir nodots nederīgs mērogs: {scale}, izmantojam ieteikto mērogu: {fixed_scale}",
        ),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Nevarēja ielādēt spraudni {name}: {error}"),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("CM šeiderus neizdevās pārlādēt, izmantojam rgba/rgbx."),
    },
    Entry {
        locale: "lv_LV",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitors {name}: Ir iespējota plaša krāsu gamma, bet displejs nav 10-bitu režīmā.",
        ),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Az alkalmazás nem válaszol"),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "A(z) {title} - {class} alkalmazás nem válaszol.\nMit szeretne tenni vele?",
        ),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Leállítás"),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Várakozás"),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(ismeretlen)"),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("A(z) <b>{app}</b> alkalmazás ismeretlen engedélyt kér."),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "A(z) <b>{app}</b> alkalmazás megpróbálja rögzíteni a képernyőjét.\n\nEngedélyezi?",
        ),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "A(z) <b>{app}</b> alkalmazás megpróbál egy bővítményt betölteni: <b>{plugin}</b>.\n\nEngedélyezi?",
        ),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Új billentyűzetet észleltünk: <b>{keyboard}</b>.\n\nEngedélyezi a használatát?",
        ),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(ismeretlen)"),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Engedélykérés"),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Tipp: Állandó szabályokat állíthat be a HyperWM konfigurációs fájlban.",
        ),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Engedélyezés"),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Mindig engedélyez"),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Egyszeri engedélyezés"),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Elutasítás"),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Ismeretlen alkalmazás (wayland kliens ID {wayland_id})"),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Úgy tűnik, hogy az XDG_CURRENT_DESKTOP környezetet külsőleg kezelik, és a jelenlegi érték {value}.\nEz problémákat okozhat, hacsak nem szándékos.",
        ),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "A rendszerében nincs telepítve a hyperwm-dialog. Ez egy futásidejű függőség néhány párbeszédablakhoz. Fontolja meg a telepítését.",
        ),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "A HyperWM nem tudta betölteni az 1 szükséges erőforrást. Kérjük, jelezze a hibát a disztribúció csomagolójának.";
            }
            "A HyperWM nem tudott betölteni {count} szükséges erőforrást. Kérjük, jelezze a hibát a disztribúció csomagolójának."
        }),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "A monitor elrendezése helytelenül van beállítva. A(z) {name} monitor átfedi a többi monitort az elrendezésben.\nKérjük, további információkért tekintse meg a wikit (Monitors oldal). Ez <b>problémákat</b> fog okozni.",
        ),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "A(z) {name} monitor nem tudta beállítani a kért módokat, visszaáll a(z) {mode} módra.",
        ),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Érvénytelen skálázás a(z) {name} monitorhoz: {scale}, a javasolt skálázás használata: {fixed_scale}",
        ),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Nem sikerült betölteni a(z) {name} bővítményt: {error}"),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "A CM shader újratöltése sikertelen, visszaáll rgba/rgbx-re.",
        ),
    },
    Entry {
        locale: "hu_HU",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitor {name}: A széles színtartomány engedélyezve van, de a kijelző nem 10 bites módban van.",
        ),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("ആപ്ലിക്കേഷൻ പ്രതികരിക്കുന്നില്ല"),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "ആപ്ലിക്കേഷൻ {title} - {class} പ്രതികരിക്കുന്നില്ല.\nഇതിന് നിങ്ങൾ എന്ത് ചെയ്യാൻ ആഗ്രഹിക്കുന്നു?",
        ),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("അവസാനിപ്പിക്കുക"),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("കാത്തിരിക്കുക"),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(അജ്ഞാതം)"),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("ആപ്ലിക്കേഷൻ <b>{app}</b> ഒരു അജ്ഞാത അനുമതി അഭ്യർത്ഥിക്കുന്നു."),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "ആപ്ലിക്കേഷൻ <b>{app}</b> നിങ്ങളുടെ സ്ക്രീൻ പകർത്താൻ ശ്രമിക്കുന്നു.\n\nനിങ്ങൾ അത് അനുവദിക്കണോ?",
        ),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "ആപ്ലിക്കേഷൻ <b>{app}</b> ഒരു പ്ലഗിൻ ലോഡ് ചെയ്യാൻ ശ്രമിക്കുന്നു: <b>{plugin}</b>.\n\nഇത് അനുവദിക്കണോ?",
        ),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "പുതിയ കീബോർഡ് കണ്ടെത്തി: <b>{keyboard}</b>.\n\nഇത് പ്രവർത്തിക്കാൻ അനുവദിക്കണോ?",
        ),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(അജ്ഞാതം)"),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("അനുമതി അഭ്യർത്ഥന"),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text("സൂചന: HyperWM കോൺഫിഗ് ഫയലിൽ സ്ഥിരനിയമങ്ങൾ സജ്ജമാക്കാം."),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("അനുവദിക്കുക"),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("അനുവദിച്ച് ഓർക്കുക"),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("ഒന്നുതവണ അനുവദിക്കുക"),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("നിരസിക്കുക"),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("അജ്ഞാത അപ്ലിക്കേഷൻ (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "നിങ്ങളുടെ XDG_CURRENT_DESKTOP പരിസ്ഥിതി പുറത്ത് നിന്ന് നിയന്ത്രിക്കപ്പെടുന്നു, ഇപ്പോഴത്തെ മൂല്യം {value}.\nഇത് ഉദ്ദേശ്യമായല്ലെങ്കിൽ പ്രശ്നങ്ങൾ ഉണ്ടാകും.",
        ),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "നിങ്ങളുടെ സിസ്റ്റത്തിൽ hyperwm-dialog ഇൻസ്റ്റാൾ ചെയ്തിട്ടില്ല. ഇത് ചില ഡയലോഗുകൾക്ക് ആവശ്യമായ റൺടൈം ആശ്രയമാണ്. ഇൻസ്റ്റാൾ ചെയ്യുക.",
        ),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM {count} പ്രധാന അസറ്റ് ലോഡുചെയ്യാൻ പരാജയപ്പെട്ടു, നിങ്ങളുടെ ഡിസ്‌ട്രോ പാക്കേജർ പിശക് ചെയ്തിരിക്കുന്നു!";
            }
            "HyperWM {count} പ്രധാന അസറ്റുകൾ ലോഡുചെയ്യാൻ പരാജയപ്പെട്ടു, നിങ്ങളുടെ ഡിസ്‌ട്രോ പാക്കേജർ പിശക് ചെയ്തിരിക്കുന്നു!"
        }),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "മോണിറ്റർ ലേയൗട്ട് തെറ്റാണ്. മോണിറ്റർ {name} മറ്റുള്ളവയുമായ് ഒതുങ്ങുന്നു.\nകൂടുതൽ വിവരങ്ങൾക്ക് Wiki (Monitors page) കാണുക. ഇത് <b>പ്രശ്നങ്ങൾ ഉണ്ടാക്കും</b>.",
        ),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "മോണിറ്റർ {name} ആവശ്യപ്പെട്ട മോഡുകൾ സജ്ജമാക്കാൻ പരാജയപ്പെട്ടു, ഇപ്പോൾ {mode} ഉപയോഗിക്കുന്നു.",
        ),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "മോണിറ്റർ {name} ന് അസാധുവായ സ്കെയിൽ: {scale}, നിർദ്ദേശിച്ച സ്കെയിൽ: {fixed_scale}",
        ),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("പ്ലഗിൻ {name} ലോഡ് ചെയ്യാൻ പരാജയപ്പെട്ടു: {error}"),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("CM ഷേഡർ റീലോഡ് പരാജയപ്പെട്ടു, rgba/rgbx ലേക്ക് മാറുന്നു."),
    },
    Entry {
        locale: "ml_IN",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "മോണിറ്റർ {name}: വൈഡ് കളർ ഗാമട്ട് പ്രവർത്തനക്ഷമമാണെങ്കിലും, മോഡ് 10-bit അല്ല.",
        ),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Applikasjonen svarer ikke"),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "En applikasjon {title} - {class} svarer ikke.\nHva vil du gjøre med den?",
        ),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Avslutt"),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Vent"),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(ukjent)"),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("En applikasjon <b>{app}</b> ber om en ukjent tillatelse."),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "En applikasjon <b>{app}</b> prøver å fange skjermen din.\n\nVil du tillate den?",
        ),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "En applikasjon <b>{app}</b> prøver å laste en plugin: <b>{plugin}</b>.\n\nVil du tillate den?",
        ),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Et nytt tastatur er oppdaget: <b>{keyboard}</b>.\n\nVil du tillate at det opererer?",
        ),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(ukjent)"),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Tillatelsesforespørsel"),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Hint: du kan angi vedvarende regler for disse i HyperWM konfigurasjonsfilen.",
        ),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Tillat"),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Tillat og husk"),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Tillat en gang"),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Nekte"),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Ukjent applikasjon (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Ditt XDG_CURRENT_DESKTOP miljø ser ut til å være eksternt administrert, og den nåværende verdien er {value}.\nDette kan forårsake problemer med mindre det er bevisst.",
        ),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Ditt system har ikke hyperwm-dialog installert. Dette er en kjøretidsavhengighet for noen dialoger. Vurder å installere den.",
        ),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM kunne ikke laste {count} essensiell ressurs, skyld på distroens pakkeansvarlig for å ha gjort en dårlig jobb med pakkingen!";
            }
            "HyperWM kunne ikke laste {count} essensielle ressurser, skyld på distroens pakkeansvarlig for å ha gjort en dårlig jobb med pakkingen!"
        }),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Skjermoppsettet ditt er satt opp feil. Skjerm {name} overlapper med skjerm(er) i oppsettet.\nSjekk wiki (Skjerm oppsett siden) for mer. Dette <b>vil</b> skape problemer.",
        ),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Skjerm {name} feilet å sette de forespurte modusene, faller tilbake til modus {mode}.",
        ),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Ugyldig skala sendt til skjerm {name}: {scale}, bruker foreslått skala: {fixed_scale}",
        ),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Feilet å laste plugin {name}: {error}"),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("CM shader omlading feilet, faller tilbake til rgba/rgbx."),
    },
    Entry {
        locale: "nb_NO",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Skjerm {name}: bredt fargespekter er aktivert, men skjermen er ikke i 10-bit modus.",
        ),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("एपले रिस्पन्ड गरिरहेको छैन"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "{title} - {class} एपले रिस्पन्ड गरिरहेको छैन।\nयससँग के गर्न चहानुहुन्छ?",
        ),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("टर्मिनेट गर्नुहोस्"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("पर्खनुहोस्"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(अज्ञात)"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("<b>{app}</b> एपले अज्ञात सुविधाको अनुमति मागिरहेको छ।"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "<b>{app}</b> एपले स्क्रिन क्याप्चर गर्न खोज्दै छ।\n\nयसलाई अनुमति दिन चहानुहुन्छ?",
        ),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "<b>{app}</b> एपले एउटा प्लगिन लोड गर्न खोज्दै छ: <b>{plugin}</b>।\n\nयसलाई अनुमति दिन चहानुहुन्छ?",
        ),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "एउटा नयाँ किबोर्ड डिटेक्ट गरिएको छ: <b>{keyboard}</b>।\n\nयसलाई चल्ने अनुमति दिन चहानुहुन्छ?",
        ),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(अज्ञात)"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("अनुमतिको माग"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "टिप: यसको लागि पर्सिस्टेन्ट नियमहरु तपाइँले हाइपरल्यान्डको कन्फीग्युरेसन फाइलमा राख्न सक्नुहुन्छ।",
        ),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("अनुमति दिनुहोस्"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("अनुमति दिनुहोस् र सम्झनुहोस्"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("एकपटक अनुमति दिनुहोस्"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("अनुमति नदिनुहोस्"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("अज्ञात एप (wayland क्लाइन्ट आईडी {wayland_id})"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "तपाईँको XDG_CURRENT_DESKTOP वातावरण बाहिरबाट व्यवस्थापन भइरहेको जस्तो देखिएको छ, अहिले {value} देखाइरहेको छ।\nजानीजानी नगरीएको भएमा यसले समस्याहरु निम्त्याउन सक्छ।",
        ),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "तपाइँको सिस्टममा hyperwm-dialog इन्सटल गरिएको छैन। केहि डायलगहरुका लागि यो रनटाइम डिपेन्डेन्सी हो। कृपया इन्सटल गर्नुहोला।",
        ),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "हाइपरल्यान्डले एउटा अत्यावश्यक एसेट लोड गर्न सकेन, तपाइँको डिस्ट्रोको प्याकेजरको प्याकेजिङ गतिलो छैन!";
            }
            "हाइपरल्यान्डले {count} अत्यावश्यक एसेटहरु लोड गर्न सकेन, तपाइँको डिस्ट्रोको प्याकेजरको प्याकेजिङ गतिलो छैन!"
        }),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "तपाइँको मनिटरको लेआउट गलत तरिकाले मिलाइएको छ। लेआउटमा {name} मनिटर अर्को मनिटर वा मनिटरहरुसङ्ग ओभरल्याप भएको छ।\nथप बुझ्नलाई कृपया विकिको मनिटर पेज हेर्नुहोस्।यसले <b>निश्चित रुपमा</b> समस्या निम्त्याउने छ।",
        ),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "{name} मनिटरले चाहेको कुनै पनि मोड सेट गर्न सकेन, {mode} मोडमा फर्कँदै।",
        ),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "{name} मनिटरलाई अमान्य स्केल पठाइयो: {scale}, सजेस्ट गरिएको स्केल प्रयोग गर्दै: {fixed_scale}",
        ),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("{name} प्लगिन लोेड गर्न सकिएन: {error}"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("CM shader रिलोड गर्न सकिएन, rgba/rgbx मा फर्कँदै।"),
    },
    Entry {
        locale: "ne_NP",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "{name} मनिटर: wide color gamut अन छ तर डिस्प्ले 10-bit मोड मा छैन।",
        ),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Applicatie Reageert Niet"),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Een applicatie {title} - {class} reageert niet.\nWat wilt u doen?",
        ),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Beëindigen"),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Wachten"),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(onbekend)"),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "Een applicatie <b>{app}</b> vraagt om een onbekende machtiging.",
        ),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Een applicatie <b>{app}</b> probeert uw scherm op te nemen.\n\nWilt u dit toestaan?",
        ),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Een applicatie <b>{app}</b> probeert een plugin te laden: <b>{plugin}</b>.\n\nWilt u dit toestaan?",
        ),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Een nieuw toetsenbord is gedetecteerd: <b>{keyboard}</b>.\n\nWilt u toestemming geven dat het wordt gebruikt?",
        ),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(onbekend)"),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Toestemmingsverzoek"),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Tip: U kunt hiervoor vaste regels instellen in het HyperWM-configuratiebestand.",
        ),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Toestaan"),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Toestaan en onthouden"),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Één keer toestaan"),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Weigeren"),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Onbekende applicatie (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "De XDG_CURRENT_DESKTOP omgevingsvariabele lijkt extern beheerd te worden en de huidige waarde is {value}.\nDit kan problemen veroorzaken, tenzij dit opzettelijk is.",
        ),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "hyperwm-dialog is niet op uw systeem geïnstalleerd. Dit is een runtime-afhankelijkheid voor sommige dialogen. Overweeg het te installeren.",
        ),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM kon {count} essentieel bestand niet laden, geef de pakketbeheerder van uw distro de schuld voor slecht verpakkingswerk!";
            }
            "HyperWM kon {count} essentiële bestanden niet laden, geef de pakketbeheerder van uw distro de schuld voor slecht verpakkingswerk!"
        }),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Uw monitorindeling is onjuist ingesteld. Monitor {name} overlapt met één of meerdere andere monitoren in de indeling.\nZie de wiki (Monitors pagina) voor meer informatie. Dit <b>zal</b> problemen veroorzaken.",
        ),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Monitor {name} is er niet in geslaagd om een van de aangevraagde modi toe te passen en gebruikt nu de modus {mode}.",
        ),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Ongeldige schaal opgegeven voor monitor {name}: {scale}, de voorgestelde schaal {fixed_scale} wordt gebruikt.",
        ),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Plugin {name} kon niet worden geladen: {error}"),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Het opnieuw laden van de CM-shader is mislukt. Er wordt teruggevallen op rgba/rgbx.",
        ),
    },
    Entry {
        locale: "nl_NL",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitor {name}: breed kleurbereik is ingeschakeld maar het scherm staat niet in 10-bitmodus.",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("ਐਪਲੀਕੇਸ਼ਨ ਜਵਾਬ ਨਹੀਂ ਦੇ ਰਹੀ"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "ਇੱਕ ਐਪਲੀਕੇਸ਼ਨ {title} - {class} ਜਵਾਬ ਨਹੀਂ ਦੇ ਰਹੀ ਹੈ।\nਤੁਸੀਂ ਇਸ ਨਾਲ ਕੀ ਕਰਨਾ ਚਾਹੁੰਦੇ ਹੋ?",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("ਬੰਦ ਕਰੋ"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("ਉਡੀਕ ਕਰੋ"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(ਅਗਿਆਤ)"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("ਇੱਕ ਐਪਲੀਕੇਸ਼ਨ <b>{app}</b> ਅਗਿਆਤ ਇਜਾਜ਼ਤ ਦੀ ਬੇਨਤੀ ਕਰ ਰਹੀ ਹੈ।"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "ਇੱਕ ਐਪਲੀਕੇਸ਼ਨ <b>{app}</b> ਤੁਹਾਡੀ ਸਕ੍ਰੀਨ ਨੂੰ ਰਿਕਾਰਡ ਕਰਨ ਦੀ ਕੋਸ਼ਿਸ਼ ਕਰ ਰਹੀ ਹੈ।\n\nਕੀ ਤੁਸੀਂ ਇਸਦੀ ਇਜਾਜ਼ਤ ਦੇਣਾ ਚਾਹੁੰਦੇ ਹੋ?",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::PermissionRequestCursorPos,
        translation: Translation::Text(
            "ਇੱਕ ਐਪਲੀਕੇਸ਼ਨ <b>{app}</b> ਤੁਹਾਡੇ ਕਰਸਰ ਦੀ ਸਥਿਤੀ ਪੜ੍ਹਨ ਦੀ ਕੋਸ਼ਿਸ਼ ਕਰ ਰਹੀ ਹੈ।\n\nਕੀ ਤੁਸੀਂ ਇਸਦੀ ਇਜਾਜ਼ਤ ਦੇਣਾ ਚਾਹੁੰਦੇ ਹੋ?",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "ਇੱਕ ਐਪਲੀਕੇਸ਼ਨ <b>{app}</b> ਇੱਕ ਪਲੱਗਇਨ ਲੋਡ ਕਰਨ ਦੀ ਕੋਸ਼ਿਸ਼ ਕਰ ਰਹੀ ਹੈ: <b>{plugin}</b>।\n\nਕੀ ਤੁਸੀਂ ਇਸਦੀ ਇਜਾਜ਼ਤ ਦੇਣਾ ਚਾਹੁੰਦੇ ਹੋ?",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "ਇੱਕ ਨਵਾਂ ਕੀਬੋਰਡ ਲੱਭਿਆ ਗਿਆ ਹੈ: <b>{keyboard}</b>।\n\nਕੀ ਤੁਸੀਂ ਇਸਨੂੰ ਕੰਮ ਕਰਨ ਦੀ ਇਜਾਜ਼ਤ ਦੇਣਾ ਚਾਹੁੰਦੇ ਹੋ?",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(ਅਗਿਆਤ)"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("ਇਜਾਜ਼ਤ ਦੀ ਬੇਨਤੀ"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "ਸੁਝਾਅ: ਤੁਸੀਂ ਆਪਣੀ HyperWM ਕੌਂਫਿਗਰੇਸ਼ਨ ਫਾਈਲ ਵਿੱਚ ਇਹਨਾਂ ਲਈ ਪੱਕੇ ਨਿਯਮ ਸੈੱਟ ਕਰ ਸਕਦੇ ਹੋ।",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("ਇਜਾਜ਼ਤ ਦਿਓ"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("ਇਜਾਜ਼ਤ ਦਿਓ ਅਤੇ ਯਾਦ ਰੱਖੋ"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("ਇੱਕ ਵਾਰ ਇਜਾਜ਼ਤ ਦਿਓ"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("ਇਨਕਾਰ ਕਰੋ"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("ਅਗਿਆਤ ਐਪਲੀਕੇਸ਼ਨ (wayland ਕਲਾਇੰਟ ID {wayland_id})"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "ਤੁਹਾਡਾ XDG_CURRENT_DESKTOP ਵਾਤਾਵਰਣ ਵੇਰੀਏਬਲ ਬਾਹਰੀ ਤੌਰ 'ਤੇ ਪ੍ਰਬੰਧਿਤ ਜਾਪਦਾ ਹੈ, ਮੌਜੂਦਾ ਮੁੱਲ: {value}।\nਜਦੋਂ ਤੱਕ ਇਹ ਜਾਣਬੁੱਝ ਕੇ ਨਾ ਕੀਤਾ ਗਿਆ ਹੋਵੇ, ਇਹ ਸਮੱਸਿਆਵਾਂ ਪੈਦਾ ਕਰ ਸਕਦਾ ਹੈ।",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "ਤੁਹਾਡੇ ਸਿਸਟਮ ਵਿੱਚ hyperwm-dialog ਇੰਸਟਾਲ ਨਹੀਂ ਹੈ। ਇਹ ਕੁਝ ਡਾਇਲਾਗਸ ਲਈ ਜ਼ਰੂਰੀ ਹੈ। ਕਿਰਪਾ ਕਰਕੇ ਇਸਨੂੰ ਇੰਸਟਾਲ ਕਰਨ ਬਾਰੇ ਵਿਚਾਰ ਕਰੋ।",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM {count} ਜ਼ਰੂਰੀ ਸੰਪਤੀ ਨੂੰ ਲੋਡ ਨਹੀਂ ਕਰ ਸਕਿਆ, ਖਰਾਬ ਪੈਕੇਜਿੰਗ ਲਈ ਆਪਣੇ ਡਿਸਟ੍ਰੋ ਪੈਕੇਜਰਾਂ ਨੂੰ ਦੋਸ਼ੀ ਠਹਿਰਾਓ!";
            }
            "HyperWM {count} ਜ਼ਰੂਰੀ ਸੰਪਤੀਆਂ ਨੂੰ ਲੋਡ ਨਹੀਂ ਕਰ ਸਕਿਆ, ਖਰਾਬ ਪੈਕੇਜਿੰਗ ਲਈ ਆਪਣੇ ਡਿਸਟ੍ਰੋ ਪੈਕੇਜਰਾਂ ਨੂੰ ਦੋਸ਼ੀ ਠਹਿਰਾਓ!"
        }),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "ਤੁਹਾਡਾ ਮਾਨੀਟਰ ਲੇਆਉਟ ਗਲਤ ਤਰੀਕੇ ਨਾਲ ਕੌਂਫਿਗਰ ਕੀਤਾ ਗਿਆ ਹੈ। ਮਾਨੀਟਰ {name} ਲੇਆਉਟ ਵਿੱਚ ਦੂਜੇ ਮਾਨੀਟਰਾਂ ਨਾਲ ਓਵਰਲੈਪ ਕਰ ਰਿਹਾ ਹੈ।\nਹੋਰ ਜਾਣਕਾਰੀ ਲਈ ਵਿਕੀ (Monitors page) ਦੇਖੋ। ਇਸ ਨਾਲ ਸਮੱਸਿਆਵਾਂ <b>ਪੈਦਾ ਹੋਣਗੀਆਂ</b>।",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "ਮਾਨੀਟਰ {name} ਕਿਸੇ ਵੀ ਬੇਨਤੀ ਕੀਤੇ ਮੋਡ ਨੂੰ ਸੈੱਟ ਕਰਨ ਵਿੱਚ ਅਸਫਲ ਰਿਹਾ, ਵਾਪਸ ਮੋਡ {mode} 'ਤੇ ਜਾ ਰਿਹਾ ਹੈ।",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "ਮਾਨੀਟਰ {name} ਨੂੰ ਅਵੈਧ ਸਕੇਲ ਭੇਜਿਆ ਗਿਆ: {scale}, ਪ੍ਰਸਤਾਵਿਤ ਸਕੇਲ ਦੀ ਵਰਤੋਂ ਕਰ ਰਿਹਾ ਹੈ: {fixed_scale}",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("ਪਲੱਗਇਨ {name} ਲੋਡ ਕਰਨ ਵਿੱਚ ਅਸਫਲ: {error}"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("CM ਸ਼ੇਡਰ ਮੁੜ-ਲੋਡ ਕਰਨ ਵਿੱਚ ਅਸਫਲ, rgba/rgbx 'ਤੇ ਵਾਪਸ ਜਾ ਰਿਹਾ ਹੈ।"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "ਮਾਨੀਟਰ {name}: ਵਾਈਡ ਕਲਰ ਗੇਮਟ ਚਾਲੂ ਹੈ ਪਰ ਡਿਸਪਲੇ 10-ਬਿੱਟ ਮੋਡ ਵਿੱਚ ਨਹੀਂ ਹੈ।",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "HyperWM ਨੂੰ start-hyperwm ਤੋਂ ਬਿਨਾਂ ਸ਼ੁਰੂ ਕੀਤਾ ਗਿਆ ਸੀ। ਜਦੋਂ ਤੱਕ ਤੁਸੀਂ ਡੀਬੱਗਿੰਗ ਵਾਤਾਵਰਣ ਵਿੱਚ ਨਹੀਂ ਹੋ, ਇਸਦੀ ਸਿਫਾਰਸ਼ ਨਹੀਂ ਕੀਤੀ ਜਾਂਦੀ।",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("ਸੁਰੱਖਿਅਤ ਮੋਡ (Safe Mode)"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "HyperWM ਸੁਰੱਖਿਅਤ ਮੋਡ ਵਿੱਚ ਸ਼ੁਰੂ ਕੀਤਾ ਗਿਆ ਹੈ, ਜਿਸਦਾ ਮਤਲਬ ਹੈ ਕਿ ਤੁਹਾਡਾ ਪਿਛਲਾ ਸੈਸ਼ਨ ਕ੍ਰੈਸ਼ ਹੋ ਗਿਆ ਸੀ।\nਸੁਰੱਖਿਅਤ ਮੋਡ ਤੁਹਾਡੀ ਕੌਂਫਿਗਰੇਸ਼ਨ ਨੂੰ ਲੋਡ ਹੋਣ ਤੋਂ ਰੋਕਦਾ ਹੈ। ਤੁਸੀਂ ਇਸ ਵਾਤਾਵਰਣ ਵਿੱਚ ਸਮੱਸਿਆ ਦਾ ਨਿਪਟਾਰਾ ਕਰ ਸਕਦੇ ਹੋ, ਜਾਂ ਹੇਠਾਂ ਦਿੱਤੇ ਬਟਨ ਨਾਲ ਆਪਣੀ ਕੌਂਫਿਗਰੇਸ਼ਨ ਲੋਡ ਕਰ ਸਕਦੇ ਹੋ।\nਡਿਫੌਲਟ ਕੀਬਾਈਂਡ ਲਾਗੂ ਹੁੰਦੇ ਹਨ: kitty ਲਈ SUPER+Q, ਬੇਸਿਕ ਰਨਰ ਲਈ SUPER+R, ਬਾਹਰ ਨਿਕਲਣ ਲਈ SUPER+M।\nHyperWM ਨੂੰ ਦੁਬਾਰਾ ਸ਼ੁਰੂ ਕਰਨ ਨਾਲ ਇਹ ਮੁੜ ਆਮ ਮੋਡ ਵਿੱਚ ਚੱਲੇਗਾ।",
        ),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("ਕੌਂਫਿਗ ਲੋਡ ਕਰੋ"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("ਕ੍ਰੈਸ਼ ਰਿਪੋਰਟ ਡਾਇਰੈਕਟਰੀ ਖੋਲ੍ਹੋ"),
    },
    Entry {
        locale: "pa_IN",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("ਸਮਝ ਆ ਗਿਆ, ਇਸਨੂੰ ਬੰਦ ਕਰੋ"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Aplikacja Nie Odpowiada"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Aplikacja {title} - {class} nie odpowiada.\nCo chcesz z nią zrobić?",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Zakończ proces"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Czekaj"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(nieznane)"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "Aplikacja <b>{app}</b> prosi o pozwolenie na nieznany typ operacji.",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Aplikacja <b>{app}</b> prosi o dostęp do twojego ekranu.\n\nCzy chcesz jej na to pozwolić?",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Aplikacja <b>{app}</b> próbuje załadować plugin: <b>{plugin}</b>.\n\nCzy chcesz jej na to pozwolić?",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Wykryto nową klawiaturę: <b>{keyboard}</b>.\n\nCzy chcesz jej pozwolić operować?",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(nieznane)"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Prośba o pozwolenie"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Podpowiedź: możesz ustawić stałe zasady w konfiguracji HyperWM'a.",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Zezwól"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Zezwól i zapamiętaj"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Zezwól raz"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Odmów"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Nieznana aplikacja (ID klienta wayland {wayland_id})"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Zmienna środowiska XDG_CURRENT_DESKTOP została ustawiona zewnętrznie na {value}.\nTo może sprawić problemy, chyba, że jest celowe.",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Twój system nie ma hyperwm-dialog zainstalowanych, co może sprawić problemy. Zainstaluj pakiet.",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no == 1 {
                return "Nie udało się załadować {count} kluczowego zasobu, wiń swojego packager'a za robienie słabej roboty!";
            }
            "Nie udało się załadować {count} kluczowych zasobów, wiń swojego packager'a za robienie słabej roboty!"
        }),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Pozycje twoich monitorów nie są ustawione poprawnie. Monitor {name} wchodzi na inne monitory.\nWejdź na wiki (stronę Monitory) po więcej. To <b>będzie</b> sprawiać problemy.",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Monitor {name} nie zaakceptował żadnego wybranego programu. Użyto {mode}.",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Nieprawidłowa skala dla monitora {name}: {scale}, użyto proponowanej skali: {fixed_scale}",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Nie udało się załadować plugin'a {name}: {error}"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("Nie udało się przeładować shader'a CM, użyto rgba/rgbx."),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitor {name}: skonfigurowano szeroką głębię barw, ale monitor nie jest w trybie 10-bit.",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "HyperWM został uruchomiony bez start-hyperwm. Nie jest to zalecane, chyba, że jest to środowisko do debugowania.",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::NotifNoFp16,
        translation: Translation::Text(
            "Twoja karta graficzna nie obsługuje buforów FP16, niektóre efekty i ustawienia zarządzania kolorami mogą być niedostępne.",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::NotifDeprecatedConfigOpts,
        translation: Translation::Func(|vars| {
            let opts: i32 = stoi(&vars["count"]).unwrap();
            if opts == 1 {
                return "1 przestarzała opcja konfiguracji jest w użyciu. Sprawdź hyperctl deprecated-config po więcej informacji.";
            }
            let last: i32 = opts % 10;
            let last_two: i32 = opts % 100;
            if (2..=4).contains(&last) && !(12..=14).contains(&last_two) {
                return "{count} przestarzałe opcje konfiguracji są w użyciu. Sprawdź hyperctl deprecated-config po więcej informacji.";
            }
            "{count} przestarzałych opcji konfiguracji jest w użyciu. Sprawdź hyperctl deprecated-config po więcej informacji."
        }),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("Tryb Bezpieczny"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "HyperWM został uruchomiony w trybie bezpiecznym, co oznacza, że twoja ostatnia sesja uległa awarii.\nTryb bezpieczny zapobiega ładowaniu twojej konfiguracji. Możesz próbować rozwiązaćproblem w tym środowisku, lub załadować swoją konfigurację przyciskiem poniżej.\nDomyślne skróty klawiszowe są dostępne: SUPER+Q uruchamia kitty, SUPER+R otwiera podstawowy launcher, SUPER+M zamyka HyperWM.\nUruchomienie ponowne HyperWM'a uruchomi go w trybie normalnym.",
        ),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("Załaduj konfigurację"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("Otwórz folder z raportami awarii"),
    },
    Entry {
        locale: "pl_PL",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("Ok, zamknij to okno"),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("A aplicação não está a responder"),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Uma aplicação {title} - {class} não está a responder.\nO que pretendes fazer com ela?",
        ),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Terminar"),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Esperar"),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(desconhecido)"),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "Uma aplicação <b>{app}</b> está a pedir uma permissão desconhecida.",
        ),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Uma aplicação <b>{app}</b> está a tentar fazer uma captura do ecrã.\n\nQueres permiti-lo?",
        ),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "A aplicação <b>{app}</b> está a tentar carregar o plugin: <b>{plugin}</b>.\n\nQueres permiti-lo?",
        ),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Um novo teclado foi detectado: <b>{keyboard}</b>.\n\nQueres permitir a sua operação?",
        ),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(desconhecido)"),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Pedido de permissão"),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Dica: podes definir regras persistentes para estes no ficheiro de configuração do HyperWM.",
        ),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Permitir"),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Permitir sempre"),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Permitir esta vez"),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Recusar"),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text(
            "Aplicação desconhecida (ID de cliente wayland {wayland_id})",
        ),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "O teu ambiente XDG_CURRENT_DESKTOP parece estar a ser gerido externamente, e o valor actual é {value}.\nIsto pode causar problemas a não ser que seja intencional.",
        ),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "O teu sistema não tem o hyperwm-dialog instalado. Esta dependência de runtime é necessária para algumas caixas de diálogo, deverias instalá-la.",
        ),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM não conseguiu carregar {count} asset essencial, podes culpar o gestor de dependências da tua distro por fazer um mau trabalho!";
            }
            "HyperWM não conseguiu carregar {count} assets essenciais, podes culpar o gestor de dependências da tua distro por fazer um mau trabalho!"
        }),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "O layout do teu monitor não está configurado correctamente. Monitor {name} está em conflito com outro(s) monitor(es) no layout.\nProcura na wiki (página Monitores) para mais informações. Isto <b>vai</b> causar problemas.",
        ),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Monitor {name} falhou ao configurar os modos requisitados, revertento para o modo {mode} de volta.",
        ),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Resolução inválida para o monitor {name}: {scale}, revertendo para a resolução sugerida: {fixed_scale}",
        ),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Falha ao carregar o plugin {name}: {error}"),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "CM shader falhou ao recarregar, revertendo para rgba/rgbx.",
        ),
    },
    Entry {
        locale: "pt_PT",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitor {name}: gama de cores ampla está activada mas o monitor não está em modo 10-bits.",
        ),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("应用程序未响应"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::AnrContent,
        translation: Translation::Text("应用程序 {title} - {class} 未响应。\n你想要采取什么行动？"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("终止"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("等待"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("（未知）"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("应用程序 <b>{app}</b> 正在请求一个未知的权限。"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "应用程序 <b>{app}</b> 想要捕获你的屏幕。\n\n允许它这么做吗？",
        ),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "应用程序 <b>{app}</b> 想要加载插件： <b>{plugin}</b>。\n\n允许它这么做吗？",
        ),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "检测到新的键盘 <b>{keyboard}</b> 接入了。\n\n允许这个键盘操作你的系统吗？",
        ),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("（未知）"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("权限请求"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text("提示：你可以在HyperWM配置中为他们创建永久性的规则。"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("允许"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("总是允许"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("允许一次"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("阻止"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("未知的应用程序 （Wayland客户端ID {wayland_id}）"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "你的环境变量XDG_CURRENT_DESKTOP似乎被外部管理，且当前的值为{value}。如果你不是有意这么做，这可能会导致问题。",
        ),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "你的系统似乎没有安装hyperwm-dialog。这是一个用于部分对话框的运行时依赖。请考虑安装。",
        ),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Text(
            "HyperWM无法加载{count}个重要资产，问问你发行版的打包者在打包个什么玩意！？",
        ),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "你的显示器没有被正确设置。显示器 {name} 和其他显示器的布局重叠了。请看wiki中的“显示器”一章获取更多信息。这<b>会</b>导致问题。",
        ),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "显示器 {name} 无法被设置为任何请求的模式，将使用 {mode} 兜底。",
        ),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "显示器 {name} 被设置了非法的缩放：{scale}，将使用建议的缩放：{fixed_scale}",
        ),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("无法加载插件 {name}：{error}"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("无法重新加载CM着色器，将使用rgba/rgbx兜底。"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "显示器 {name}：宽色域被启用了，但是显示器并不在10-bit模式。",
        ),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "HyperWM 启动时未使用 start-hyperwm。除非你处于调试环境，否则极度不推荐这样做。",
        ),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("安全模式"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "HyperWM 已在安全模式下启动，这意味着你上次会话崩溃了。\n安全模式会阻止加载你的配置。你可以在此环境中进行故障排除，或者使用下方按钮加载你的配置。\n默认快捷键适用：SUPER+Q 打开 Kitty，SUPER+R 打开简易启动器，SUPER+M 退出。\n重新启动 HyperWM 将再次进入正常模式。",
        ),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("加载配置"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("打开崩溃报告目录"),
    },
    Entry {
        locale: "zh_CN",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("好的，关闭窗口"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("應用程式沒有回應"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::AnrContent,
        translation: Translation::Text("應用程式 {title} - {class} 沒有回應。\n您想要怎麼做？"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("強制結束"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("等待"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("（未知）"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("應用程式 <b>{app}</b> 正在請求未知的權限。"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "應用程式 <b>{app}</b> 試圖擷取您的螢幕畫面。\n\n您是否允許？",
        ),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "應用程式 <b>{app}</b> 試圖載入外掛：<b>{plugin}</b>。\n\n您是否允許？",
        ),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "偵測到新鍵盤：<b>{keyboard}</b>。\n\n您是否允許它進行操作？",
        ),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("（未知）"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("權限請求"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text("提示：您可以在 HyperWM 設定檔中為此建立永久規則。"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("允許"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("總是允許"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("僅允許一次"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("拒絕"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("未知的應用程式 （Wayland 用戶端 ID {wayland_id}）"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "您的 XDG_CURRENT_DESKTOP 環境變數似乎由外部管理，目前的值為 {value}。\n除非您有意為之，否則這可能會導致問題。",
        ),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "您的系統未安裝 hyperwm-dialog。這是部分對話視窗的執行期依賴元件。建議您安裝它。",
        ),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM 無法載入 {count} 個必要資源，去怪那個把發行版打包成這副德性的維護者！";
            }
            "HyperWM 無法載入 {count} 個必要資源，去怪那個把發行版打包成這副德性的維護者！"
        }),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "您的螢幕配置設定不正確。螢幕 {name} 與配置中的其他螢幕重疊了。\n請參閱 Wiki（螢幕頁面）以了解詳情。這<b>絕對會</b>導致問題。",
        ),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text("螢幕 {name} 無法設定為任何請求的模式，將改用模式 {mode}。"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "傳遞給螢幕 {name} 的縮放比例無效：{scale}，將使用建議的比例：{fixed_scale}",
        ),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("無法載入外掛 {name}：{error}"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("CM 著色器重新載入失敗，將退回使用 rgba/rgbx。"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text("螢幕 {name}：已啟用廣色域，但顯示器並非處於 10-bit 模式。"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "HyperWM 啟動時未使用 start-hyperwm wrapper。除非您處於除錯環境，否則極度不建議這麼做。",
        ),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("安全模式"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "HyperWM 已在安全模式下啟動，這代表您的上個工作階段當機。\n安全模式會阻止載入您的設定檔。您可以在此環境中進行故障排除，或使用下方按鈕載入您的設定。\n預設快捷鍵適用：SUPER+Q 開啟 Kitty，SUPER+R 開啟簡易啟動器，SUPER+M 退出。\n重新啟動 HyperWM 將再次進入正常模式。",
        ),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("載入設定檔"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("開啟當機報告目錄"),
    },
    Entry {
        locale: "zh_TW",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("好，關閉視窗"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("التطبيق لا يستجيب"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::AnrContent,
        translation: Translation::Text("التطبيق {title} - {class} لا يستجيب.\nما الذي تريد فعله؟"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("إنهاء"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("الانتظار"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(غير معروف)"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("يطلب التطبيق <b>{app}</b> صلاحية غير معروفة."),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "يحاول التطبيق <b>{app}</b> التقاط الشاشة.\n\nهل تريد السماح له بذلك؟",
        ),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "يحاول التطبيق <b>{app}</b> تحميل إضافة: <b>{plugin}</b>.\n\nهل تريد السماح له بذلك؟",
        ),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "تم اكتشاف لوحة مفاتيح جديدة: <b>{keyboard}</b>.\n\nهل تريد السماح لها بالعمل؟",
        ),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(غير معروف)"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("طلب الإذن"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "تلميح: يمكنك تعيين قواعد دائمة لهذه الطلبات في ملف إعدادات HyperWM.",
        ),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("السماح"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("السماح مع تذكّر الاختيار"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("السماح لمرة واحدة"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("الرفض"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("تطبيق غير معروف (معرّف عميل Wayland {wayland_id})"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "يبدو أنّ متغيّر البيئة XDG_CURRENT_DESKTOP يُدار من خارج النظام، والقيمة الحالية هي {value}.\nقد يؤدي ذلك إلى مشكلات ما لم يكن مقصودًا.",
        ),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "لا يحتوي نظامك على الحزمة hyperwm-dialog مثبتة. هذه حزمة مطلوبة أثناء التشغيل لبعض مربعات الحوار. يُنصَح بتثبيتها.",
        ),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "فشل HyperWM في تحميل مورد أساسي ({count}). قد يكون السبب سوء تغليف الحزم في التوزيعة.";
            }
            "فشل HyperWM في تحميل {count} من الموارد الأساسية. قد يكون السبب سوء تغليف الحزم في التوزيعة."
        }),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "تم إعداد مخطط الشاشات لديك بشكل غير صحيح. الشاشة {name} تتداخل مع شاشة أو أكثر في المخطط.\nيرجى مراجعة صفحة الشاشات في الويكي لمزيد من التفاصيل. هذا <b>سيسبب</b> مشكلات.",
        ),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "فشلت الشاشة {name} في ضبط أي من الأوضاع المطلوبة، وسيتم الرجوع إلى الوضع {mode}.",
        ),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "تم تمرير قيمة تحجيم غير صالحة إلى الشاشة {name}: {scale}. سيتم استخدام قيمة التحجيم المقترحة: {fixed_scale}.",
        ),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("فشل تحميل الإضافة {name}: {error}"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "فشلت إعادة تحميل نظام إدارة الألوان (CM). سيتم الرجوع إلى صيغة الألوان rgba/rgbx.",
        ),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "الشاشة {name}: تم تفعيل نطاق الألوان الواسع، لكن العرض ليس في وضع 10 بت.",
        ),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("الوضع الآمن"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "شُغل HyperWM في الوضع الآمن، هذا يعني أن جلستك الأخيرة قد انهارت.\nالوضع الآمن يمنع تحميل إعداداتك، يمكنك البحث عن وحل المشاكل في هذه البيئة، أو تحميل إعداداتك باستخدام الزر أدناه.\n اختصارات المفاتيح الافتراضية: الطرفية (Kitty) - SUPER+Q، مشغّل الأوامر البسيط - SUPER+R، الخروج - SUPER+M.\nإعادة تشغيل HyperWM سيشغله في الوضع العادي",
        ),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("حمل ملف الإعدادات"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("افتح مجلد تقرير الانهيار"),
    },
    Entry {
        locale: "ar",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("حسنًا، أغلق هذا"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Aplicația Nu Răspunde"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "O aplicație {title} - {class} nu răspunde.\nCe vrei să faci cu ea?",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Închide"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Așteaptă"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(necunoscut)"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "O aplicație <b>{app}</b> solicită o permisiune necunoscută.",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "O aplicație <b>{app}</b> încearcă să captureze ecranul.\n\nDorești să îi permiți acest lucru?",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "O aplicație <b>{app}</b> încearcă să încarce un plugin: <b>{plugin}</b>.\n\nDorești să îi permiți acest lucru?",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "A fost detectată o tastatură nouă: <b>{keyboard}</b>.\n\nDorești să îi permiți să funcționeze?",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(necunoscut)"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Cerere de permisiune"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Indiciu: poți seta reguli persistente pentru acestea în fișierul de configurare HyperWM.",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Permite"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Permite și reține"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Permite o dată"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Respinge"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Aplicație necunoscută (ID client wayland {wayland_id})"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Se pare că mediul tău XDG_CURRENT_DESKTOP este gestionat extern, iar valoarea curentă este {value}.\nAcest lucru ar putea cauza probleme, cu excepția cazului în care este intenționat.",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Sistemul tău nu are instalat hyperwm-dialog. Aceasta este o dependență de execuție pentru anumite dialoguri. Ia în considerare instalarea acesteia.",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no == 1 {
                return "HyperWM nu a reușit să încarce un element esențial. Dă vina pe packager-ul distro-ului tău că a făcut o treabă proastă la ambalare!";
            }
            "HyperWM nu a reușit să încarce {count} elemente esențiale. Dă vina pe packager-ul distro-ului tău că a făcut o treabă proastă la ambalare!"
        }),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Configurația monitorului este incorectă. Monitorul {name} se suprapune cu alte monitoare.\nConsultați wiki-ul (pagina Monitoare) pentru mai multe informații. Acest lucru <b>va cauza</b> probleme.",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Monitorul {name} nu a reușit să seteze niciun mod solicitat, revenind la modul {mode}.",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Scară nevalidă transmisă monitorului {name}: {scale}, se utilizează scara sugerată: {fixed_scale}",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Nu s-a putut încărca pluginul {name}: {error}"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Reîncărcarea shaderului CM a eșuat, revenind la rgba/rgbx.",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitor {name}: gama largă de culori este activată, dar afișajul nu este în modul pe 10 biți.",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "HyperWM a fost pornit fără start-hyperwm. Acest lucru nu este recomandat decât dacă te afli într-un mediu de depanare.",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("Modul de Siguranță"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "HyperWM a fost lansat în modul de siguranță, ceea ce înseamnă că ultima sesiune s-a blocat.\nModul de siguranță împiedică încărcarea configurației. Poți depana în acest mediu sau să încarci configurația cu butonul de mai jos.\nSe aplică combinațiile de taste implicite: SUPER+Q pentru kitty, SUPER+R pentru un runner de bază.SUPER+M pentru ieșire.\nLa repornire HyperWM se va lansa din nou în modul normal.",
        ),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("Încarcă configurația"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("Deschide locația rapoartelor de crash-uri"),
    },
    Entry {
        locale: "ro_RO",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("Ok, închide"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Приложение не отвечает"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Приложение {title} - {class} не отвечает.\nЧто вы хотите сделать?",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Завершить"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Подождать"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(неизвестно)"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "Приложение <b>{app}</b> запрашивает неизвестное разрешение.",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Приложение <b>{app}</b> пытается получить доступ к вашему экрану.\n\nРазрешить?",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Приложение <b>{app}</b> пытается загрузить плагин: <b>{plugin}</b>.\n\nРазрешить?",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Обнаружена новая клавиатура: <b>{keyboard}</b>.\n\nРазрешить ей работать?",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(неизвестно)"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Запрос разрешения"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Подсказка: вы можете настроить постоянные правила для этого в конфигурационном файле HyperWM.",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Разрешить"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Разрешить и запомнить"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Разрешить в этот раз"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Отклонить"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Неизвестное приложение (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Переменная окружения XDG_CURRENT_DESKTOP установлена извне, текущее значение: {value}.\nЭто может вызвать проблемы, если только это не сделано намеренно.",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Пакет hyperwm-dialog не установлен. Он необходим для некоторых диалогов. Рекомендуется установить его.",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "Не удалось загрузить {count} критически важный ресурс, пожалуйтесь мейнтейнеру вашего дистрибутива за кривую сборку пакета!";
            }
            "Не удалось загрузить {count} критически важных ресурсов, пожалуйтесь мейнтейнеру вашего дистрибутива за кривую сборку пакета!"
        }),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Неправильно настроен макет мониторов. Монитор {name} перекрывает другие.\nПодробнее см. в документации (страница Monitors). Это <b>обязательно</b> вызовет проблемы.",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Монитор {name} не смог установить ни один из запрошенных режимов, выбран режим {mode}.",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Недопустимый масштаб для монитора {name}: {scale}, используется предложенный масштаб: {fixed_scale}",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Не удалось загрузить плагин {name}: {error}"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Не удалось перезагрузить CM shader, используется rgba/rgbx.",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Монитор {name}: расширенный цветовой охват включён, но дисплей не в 10-bit режиме.",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "HyperWM был запущен без start-hyperwm. Это крайне не рекомендуется, если только вы не в отладочной среде.",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("Безопасный режим"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "HyperWM запущен в безопасном режиме, это значит, что ваш прошлый сеанс завершился сбоем.\nБезопасный режим не загружает ваш конфиг. Вы можете исправить проблему в этом окружении или загрузить конфиг кнопкой ниже.\nДействуют стандартные бинды: SUPER+Q запускает kitty, SUPER+R открывает лаунчер, SUPER+M для выхода.\nПосле перезапуска HyperWM снова запустится в обычном режиме.",
        ),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("Загрузить конфиг"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("Открыть каталог отчётов о сбоях"),
    },
    Entry {
        locale: "ru_RU",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("Ок, закрыть"),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Program se ne odziva"),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Program {title} - {class} se ne odziva.\nKaj želite storiti?",
        ),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Prekini"),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Počakaj"),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(neznano)"),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("Program <b>{app}</b> zahteva neznano dovoljenje."),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Program <b>{app}</b> poskuša zajeti vaš zaslon.\n\nAli mu želite to dovoliti?",
        ),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Program <b>{app}</b> skuša naložiti vtičnik: <b>{plugin}</b>.\n\nAli mu želite to dovoliti?",
        ),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Nova tipkovnica je bila zaznana: <b>{keyboard}</b>.\n\nAli ji želite dovoliti delovanje?",
        ),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(neznano)"),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Zahteva za dovoljenje"),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Namig: v HyperWM konfiguracijski datoteki lahko nastavite stalna pravila za dovoljenja.",
        ),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Dovoli"),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Dovoli in si zapomni"),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Dovoli enkrat"),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Neznan program (ID stranke Wayland: {wayland_id})"),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Zdi se, da je Vaše okolje XDG_CURRENT_DESKTOP upravljano od zunaj, trenutna vrednost je {value}.\nTo lahko povzroči težave, če ni namerno.",
        ),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "hyperwm-dialog ni nameščen na vaši napravi. To je odvisnost od izvajalnega okolja za nekatera pogovorna okna. Razmislite o namestitvi.",
        ),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assert_no: i32 = stoi(&vars["count"]).unwrap();
            if assert_no <= 1 {
                return "HyperWM ni uspelo naložiti {count} bistvenega sredstva, krivite upravitelja paketov vaše distribucije za slabo opravljeno pakiranje!";
            }
            "HyperWM ni uspelo naložiti {count} bistvenih sredstev, krivite upravitelja paketov vaše distribucije za slabo opravljeno pakiranje!"
        }),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Vaša zaslonska razporeditev je napačno nastavljena. Zaslon {monitor} se prekriva z drugimi zasloni v razporeditvi.\nProsimo poglejte wiki (stran Monitors) za več. To <b>bo</b> povzročilo težave.",
        ),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Zaslon {name} ni uspel nastaviti nobenega zahtevanega načina, vrnitev k načinu {mode}.",
        ),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Neveljavna skala je bila posredovana zaslonu {name}: {scale}, uporabljena je predlagana skala: {fixed_scale}",
        ),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Vtičnika {name} ni bilo mogoče naložiti: {error}"),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Ponovno nalaganje senčnika CM ni uspelo, vrnitev k rgba/rgbx.",
        ),
    },
    Entry {
        locale: "sl_SI",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Zaslon {name}: širok barvni razpon je omogočen, vendar zaslon ni v 10-bitnem načinu.",
        ),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Апликација не реагује"),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Апликација {title} - {class} не реагује.\nШта желите да урадите са њом?",
        ),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Прекини"),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Чекај"),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(непознато)"),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("Апликација <b>{app}</b> захтева непознату дозволу."),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Апликација <b>{app}</b> покушава да снима твој екран.\n\nДа ли желиш да то дозволиш?",
        ),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Апликација <b>{app}</b> покушава да учита додатак: <b>{plugin}</b>.\n\nДа ли желиш да то дозволиш?",
        ),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Нова тастатура је детектована: <b>{keyboard}</b>.\n\nДа ли желиш да дозволиш њен рад?",
        ),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(непознато)"),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Захтев за дозволу"),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Савет: можеш направити трајна правила за ово у HyperWM конфигурационој датотеци.",
        ),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Дозволи"),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Дозволи и запамти"),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Дозволи једном"),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Одбиј"),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Непозната апликација (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Изгледа да се твојим XDG_CURRENT_DESKTOP окружењем управља споља, и тренутна вредност је {value}.\nОво може правити проблеме осим ако је намерно.",
        ),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Твој систем нема инсталиран hyperwm-dialog. Ово је зависност при покретању за неке дијалоге. Размотри инсталацију.",
        ),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM није успео да учита {count} кључни ресурс, криви пакера твоје дистрибуције за лоше одрађен посао!";
            }
            if assets_no <= 4 {
                return "HyperWM није успео да учита {count} кључна ресурса, криви пакера твоје дистрибуције за лоше одрађен посао!";
            }
            "HyperWM није успео да учита {count} кључних ресурса, криви пакера твоје дистрибуције за лоше одрађен посао!"
        }),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Твој распоред монитора је неправилно постављен. Монитор {name} се преклапа са другим монитором/мониторима у распореду.\nМолим те погледај вики (Monitors страницу) за више информација. Ово <b>ће</b> изазвати проблеме.",
        ),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Монитор {name} није успео да постави ниједан тражени режим, враћање на режим {mode}.",
        ),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Невалидна скала прослеђена монитору {name}: {scale}, користи се препоручена скала: {fixed_scale}",
        ),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Неуспешно учитавање додатка {name}: {error}"),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Поново учитавање CM шејдера није успело, враћање на rgba/rgbx.",
        ),
    },
    Entry {
        locale: "sr_RS",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Монитор {name}: широк спектар боја је омогућен али екран није у 10-битном режиму.",
        ),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Aplikacija ne reaguje"),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Aplikacija {title} - {class} ne reaguje.\nŠta želite da uradite sa njom?",
        ),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Prekini"),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Čekaj"),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(nepoznato)"),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("Aplikacija <b>{app}</b> zahteva nepoznatu dozvolu."),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Aplikacija <b>{app}</b> pokušava da snima tvoj ekran.\n\nDa li želiš da to dozvoliš?",
        ),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Aplikacija <b>{app}</b> pokušava da učita dodatak: <b>{plugin}</b>.\n\nDa li želiš da to dozvoliš?",
        ),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Nova tastatura je detektovana: <b>{keyboard}</b>.\n\nDa li želiš da dozvoliš njen rad?",
        ),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(nepoznato)"),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Zahtev za dozvolu"),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Savet: možeš napraviti trajna pravila za ovo u HyperWM konfiguracionoj datoteci.",
        ),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Dozvoli"),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Dozvoli i zapamti"),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Dozvoli jednom"),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Odbij"),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Nepoznata aplikacija (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Izgleda da se tvojim XDG_CURRENT_DESKTOP okruženjem upravlja spolja, i trenutna vrednost je {value}.\nOvo može praviti probleme osim ako je namerno.",
        ),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Tvoj sistem nema instaliran hyperwm-dialog. Ovo je zavisnost pri pokretanju za neke dijaloge. Razmotri instalaciju.",
        ),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM nije uspeo da učita {count} ključni resurs, krivi pakera tvoje distribucije za loše odrađen posao!";
            }
            if assets_no <= 4 {
                return "HyperWM nije uspeo da učita {count} ključna resursa, krivi pakera tvoje distribucije za loše odrađen posao!";
            }
            "HyperWM nije uspeo da učita {count} ključnih resursa, krivi pakera tvoje distribucije za loše odrađen posao!"
        }),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Tvoj raspored monitora je nepravilno postavljen. Monitor {name} se preklapa sa drugim monitorom/monitorima u rasporedu.\nMolim te pogledaj wiki (Monitors stranicu) za više informacija. Ovo <b>će</b> izazvati probleme.",
        ),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Monitor {name} nije uspeo da postavi nijedan traženi režim, vraćanje na režim {mode}.",
        ),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Nevalidna skala prosleđena monitoru {name}: {scale}, koristi se preporučena skala: {fixed_scale}",
        ),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Neuspešno učitavanje dodatka {name}: {error}"),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Ponovno učitavanje CM šejdera nije uspelo, vraćanje na rgba/rgbx.",
        ),
    },
    Entry {
        locale: "sr_RS@latin",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitor {name}: širok spektar boja je omogućen ali ekran nije u 10-bitnom režimu.",
        ),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Uygulama Yanıt Vermiyor"),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Bir uygulama {title} - {class} yanıt vermiyor.\nBununla ne yapmak istiyorsun?",
        ),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Sonlandır"),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Bekle"),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(bilinmiyor)"),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("Bir uygulama <b>{app}</b> bilinmeyen bir izin istiyor."),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Bir uygulama <b>{app}</b> ekran kaydı yapmaya çalışıyor.\n\nİzin vermek istiyor musun?",
        ),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Bir uygulama <b>{app}</b> bir eklenti kurmaya çalışıyor: <b>{plugin}</b>.\n\nİzin vermek istiyor musun?",
        ),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Yeni bir klavye algılandı: <b>{keyboard}</b>.\n\nÇalışmasına izin vermek istiyor musun?",
        ),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(bilinmiyor)"),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("İzin isteği"),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "İpucu: HyperWM config dosyasında bunlar için kalıcı kurallar atayabilirsin.",
        ),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("İzin ver"),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("İzin ver ve seçimimi hatırla"),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Yalnızca bir defa izin ver"),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Reddet"),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Bilinmeyen uygulama (wayland istemci ID {wayland_id})"),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "XDG_CURRENT_DESKTOP ortamın harici olarak yönetiliyor gibi gözüküyor, ve mevcut değeri {value}.\nEğer bu bilinçli değilse sorunlara yol açabilir.",
        ),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Sisteminde hyperwm-dialog yüklü değil. Bu bazı diyaloglar için bir çalışma zamanı bağımlılığı. İndirmeyi göz önünde bulundurabilirsin.",
        ),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Text(
            "HyperWM {count} gerekli dosyayı yüklemekte başarısız oldu, kötü bir iş çıkardığı için kullandığın distronun paketleyicisini suçla!",
        ),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Monitör düzenin yanlış ayarlanmış. Monitör {name} düzenindeki başka monitörlerle çakışıyor.\nLütfen daha fazla bilgi için wiki'ye (Monitörler sayfası) göz at. Bu <b>sorunlara yol açacak</b>.",
        ),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Monitör {name} istenen modları ayarlamada başarısız oldu, {mode} moduna geri dönülüyor.",
        ),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Monitöre geçersiz ölçek iletildi {name}: {scale}, önerilen ölçek kullanılıyor: {fixed_scale}",
        ),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("{name} plugini yüklenemedi: {error}"),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "CM shader yeniden yüklemesi başarısız, rgba/rgbx'e geri dönülüyor.",
        ),
    },
    Entry {
        locale: "tr_TR",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitör {name}: wide color gamut etkinleştirildi ama ekran 10-bit modunda değil.",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Программа җавап бирми"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Программасы {title} - {class} җавап бирми.\nСез аның белән нәрсә эшләргә телисез?",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Тәмам итү"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Көтү"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(билгесез)"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("<b>{app}</b> программасы билгесез рөхсәт сорый."),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "<b>{app}</b> программасы сезнең экранны яздырырга тели.\n\nРөхсәт бирәсезме?",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::PermissionRequestCursorPos,
        translation: Translation::Text(
            "<b>{app}</b> программасы курсор позициясен күзәтергә тели.\n\nРөхсәт бирәсезме?",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "<b>{app}</b> программасы плагин йөкләргә тели: <b>{plugin}</b>.\n\nРөхсәт бирәсезме?",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Яңа клавиатура табылды: <b>{keyboard}</b>.\n\nАның эшләргә рөхсәт бирәсезме?",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(билгесез)"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Рөхсәт сорау"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Киңәш: сез HyperWM көйләү файлында даими кагыйдәләр куя аласыз.",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Рөхсәт бирү"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Рөхсәт бирү һәм истә калдыру"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Бер тапкыр рөхсәт бирү"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Кире кагу"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Билгесез программа (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Сезнең XDG_CURRENT_DESKTOP мохите тыштан идарә ителә, хәзерге кыйммәте: {value}.\nБу теләгән булмаса, проблемалар китереп чыгарырга мөмкин.",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Сезнең системада hyperwm-dialog урнаштырылмаган. Бу кайбер диалоглар өчен кирәкле вакыт бәйлелеге. Урнаштыруны карап чыгыгыз.",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Text(
            "HyperWM {count} мөһим ресурсны йөкли алмады. Ул дистрибутивыгыз пакетлаучысының хатасы!",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Сезнең мониторлар урнашуы дөрес түгел. {name} мониторы башка монитор белән өстәлә.\nЗинһар, өстәмә мәгълүмат өчен викидагы (Monitors бит) мөрәҗәгать итегез. Бу <b>һичшиксез</b> проблемалар тудырачак.",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "{name} мониторы соралган режимнарны куя алмады, {mode} режимына кайта.",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "{name} мониторы өчен яраксыз масштаб билгеләнгән: {scale}. Тәкъдим ителгән масштаб кулланыла: {fixed_scale}",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("{name} плагинны йөкләүдә хата: {error}"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "CM шейдерын яңадан йөкләү уңышсыз булды, rgba/rgbx режимына кайтыла.",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Монитор {name}: киң төсләр диапазоны кушылган, ләкин дисплей 10-бит режимында түгел.",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "HyperWM start-hyperwm ярдәмендә эшләтелмәгән. Бу, төзәтү мохитеннән тыш, бик тәкъдим ителми.",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("Куркынычсыз режим"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "HyperWM куркынычсыз режимда эшләтелде, димәк сезнең соңгы сессия авария белән тәмамланган.\nКуркынычсыз режим сезнең конфигурацияне йөкләүне тыя. Сез бу мохиттә проблемаларны тикшерә аласыз, яки түбәндәге төймә аша конфигурацияне йөкли аласыз.\nКилешенгән төймә бәйләнешләре кулланыла: SUPER+Q kitty ачу, SUPER+R лаунчер ачу, SUPER+M чыгу.\nHyperWM-ны яңадан эшләтү аны гадәти режимда ачачак.",
        ),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("Конфигурацияне йөкләү"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("Авария хисаплары папкасын ачу"),
    },
    Entry {
        locale: "tt_RU",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("Аңлашылды, ябу"),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Програма не відповідає"),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Програма {title} - {class} не відповідає.\nЩо ви хочете з нею зробити?",
        ),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Завершити"),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Чекати"),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(невідомо)"),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("Програма <b>{app}</b> запитує невідомий дозвіл."),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Програма <b>{app}</b> намагається захопити екран.\n\nДозволити?",
        ),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Програма <b>{app}</b> намагається завантажити плагін: <b>{plugin}</b>.\n\nДозволити?",
        ),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Виявлено нову клавіатуру: <b>{keyboard}</b>.\n\nДозволити її використання?",
        ),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(невідомо)"),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Запит дозволу"),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Підказка: ви можете встановити постійні правила для дозволів у файлі конфігурації HyperWM.",
        ),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Дозволити"),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Дозволити та запам'ятати"),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Дозволити один раз"),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Заборонити"),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text(
            "Невідома програма (ідентифікатор клієнта wayland {wayland_id})",
        ),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Ваше середовище XDG_CURRENT_DESKTOP, схоже, керується ззовні, і поточне значення становить {value}.\nЦе може спричинити проблеми, якщо це не зроблено навмисно.",
        ),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "У вашій системі не встановлено hyperwm-dialog. Це залежність, потрібна для роботи деяких діалогових вікон. Розгляньте можливість його встановлення.",
        ),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "Не вдалося завантажити {count} необхідний ресурс, звинувачуйте пакувальника свого дистрибутива у недобросовісній роботі!";
            }
            "Не вдалося завантажити {count} необхідних ресурсів, звинувачуйте пакувальника свого дистрибутива у недобросовісній роботі!"
        }),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Макет моніторів налаштовано неправильно. Монітор {name} перекриває інші монітори у макеті.\nБудь ласка, перегляньте wiki (сторінка Monitors). Це <b>обов'язково</b> створить проблеми.",
        ),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Монітор {name} не зміг встановити жодного із запитуваних режимів, повернення до режиму {mode}.",
        ),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Неправильний масштаб переданий монітору {name}: {scale}, використання запропонованого масштабу: {fixed_scale}",
        ),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Помилка завантаження плагіна {name}: {error}"),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Не вдалося перезавантажити шейдер CM, повернення до rgba/rgbx.",
        ),
    },
    Entry {
        locale: "uk_UA",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Монітор {name}: широка кольорова гама увімкнена, але дисплей не працює в 10-бітному режимі.",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Ứng dụng không phản hồi"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Ứng dụng {title} - {class} đang bị treo.\nBạn muốn xử lý thế nào?",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Buộc dừng"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Chờ"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(không xác định)"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text(
            "Ứng dụng <b>{app}</b> đang yêu cầu một quyền không xác định.",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Ứng dụng <b>{app}</b> đang cố gắng ghi hình màn hình của bạn.\n\nBạn muốn cho phép không?",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::PermissionRequestCursorPos,
        translation: Translation::Text(
            "Ứng dụng <b>{app}</b> đang cố gắng đọc vị trí chuột của bạn.\n\nBạn muốn cho phép không?",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Ứng dụng <b>{app}</b> đang cố gắng tải plugin: <b>{plugin}</b>.\n\nBạn muốn cho phép không?",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Phát hiện bàn phím mới: <b>{keyboard}</b>.\n\nBạn muốn cho phép bàn phím này hoạt động không?",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(không xác định)"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Yêu cầu cấp quyền"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Gợi ý: bạn có thể thiết lập các quyền này trong tệp cấu hình HyperWM.",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Cho phép"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Cho phép và ghi nhớ"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Chỉ một lần"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Từ chối"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Ứng dụng không xác định (wayland client ID {wayland_id})"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Biến môi trường XDG_CURRENT_DESKTOP dường như đang được thiết lập từ bên ngoài với giá trị là {value}.\nViệc này có thể gây ra lỗi trừ khi đó là chủ ý của bạn.",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "Hệ thống chưa cài hyperwm-dialog. Một số hộp thoại sẽ không hiển thị nếu thiếu nó.",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Text(
            "HyperWM không thể tải {count} tài nguyên quan trọng. Vui lòng báo lỗi cho người đóng gói (packager) của bản phân phối (distro) mà bạn dùng!",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Bố cục màn hình không hợp lệ. Màn hình {name} đang bị đè lên các màn hình khác.\nVui lòng xem trang Monitors trên wiki để khắc phục, nếu không <b>chắc chắn</b> sẽ có lỗi xảy ra.",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Màn hình {name} không thể áp dụng chế độ nào được yêu cầu, đang dùng tạm chế độ {mode}.",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Tỉ lệ {scale} cho màn hình {name} không hợp lệ, chuyển sang tỷ lệ gợi ý: {fixed_scale}",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Lỗi tải plugin {name}: {error}"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text("Tải lại CM shader thất bại, đang dùng tạm rgba/rgbx."),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Màn hình {name}: dải màu rộng (wide color gamut) khả dụng nhưng màn hình không ở chế độ 10-bit.",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::NotifNoWatchdog,
        translation: Translation::Text(
            "HyperWM đã được khởi động mà không thông qua start-hyperwm. Việc này không được khuyến khích trừ khi dùng cho mục đích gỡ lỗi.",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::SafeModeTitle,
        translation: Translation::Text("Chế độ An toàn (Safe Mode)"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::SafeModeDescription,
        translation: Translation::Text(
            "Phiên hoạt động trước đó đã bị sập (crash).\nHyperWM hiện đang chạy ở chế độ an toàn và không tải tệp cấu hình của bạn. Bạn có thể khắc phục sự cố trong môi trường này, hoặc bấm nút bên dưới để thử tải lại cấu hình.\nCác phím tắt mặc định: SUPER+Q (kitty), SUPER+R (runner), SUPER+M (exit).\nHyperWM sẽ về chế độ bình thường sau khi khởi động lại.",
        ),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::SafeModeButtonLoadConfig,
        translation: Translation::Text("Tải cấu hình"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::SafeModeButtonOpenCrashReportDir,
        translation: Translation::Text("Mở thư mục báo cáo lỗi (crash report)"),
    },
    Entry {
        locale: "vi_VN",
        key: I18nKeys::SafeModeButtonUnderstood,
        translation: Translation::Text("OK, đã hiểu"),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::AnrTitle,
        translation: Translation::Text("Aplikace Neodpovídá"),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::AnrContent,
        translation: Translation::Text(
            "Aplikace {title} - {class} neodpovídá.\nCo s ní chcete udělat?",
        ),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::AnrOptionTerminate,
        translation: Translation::Text("Ukončit"),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::AnrOptionWait,
        translation: Translation::Text("Počkat"),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::AnrPropUnknown,
        translation: Translation::Text("(neznámé)"),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::PermissionRequestUnknown,
        translation: Translation::Text("Aplikace <b>{app}</b> vyžaduje neznámé oprávnění."),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::PermissionRequestScreencopy,
        translation: Translation::Text(
            "Aplikace <b>{app}</b> se pokouší zaznamenávat vaši obrazovku.\n\nChcete jí to povolit?",
        ),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::PermissionRequestPlugin,
        translation: Translation::Text(
            "Aplikace <b>{app}</b> se pokouší načíst plugin: <b>{plugin}</b>.\n\nChcete jí to povolit?",
        ),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::PermissionRequestKeyboard,
        translation: Translation::Text(
            "Byla detekována nová klávesnice: <b>{keyboard}</b>.\n\nChcete jí povolit?",
        ),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::PermissionUnknownName,
        translation: Translation::Text("(neznámé)"),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::PermissionTitle,
        translation: Translation::Text("Žádost o oprávnění"),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::PermissionPersistenceHint,
        translation: Translation::Text(
            "Tip: pro tyto případy můžete nastavit trvalá pravidla v konfiguračním souboru HyperWM.",
        ),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::PermissionAllow,
        translation: Translation::Text("Povolit"),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::PermissionAllowAndRemember,
        translation: Translation::Text("Povolit a zapamatovat"),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::PermissionAllowOnce,
        translation: Translation::Text("Povolit jednou"),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::PermissionDeny,
        translation: Translation::Text("Zamítnout"),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::PermissionUnknownWaylandApp,
        translation: Translation::Text("Neznámá aplikace (ID klienta Wayland {wayland_id})"),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::NotifExternalXdgDesktop,
        translation: Translation::Text(
            "Proměnná prostředí XDG_CURRENT_DESKTOP se zdá být spravována externě a její aktuální hodnota je {value}.\nPokud to není záměr, může to způsobit problémy.",
        ),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::NotifNoDialogHelper,
        translation: Translation::Text(
            "V systému není nainstalován balíček hyperwm-dialog. Jedná se o závislost pro běh některých dialogových oken. Zvažte jeho instalaci.",
        ),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::NotifFailedAssets,
        translation: Translation::Func(|vars| {
            let assets_no: i32 = stoi(&vars["count"]).unwrap();
            if assets_no <= 1 {
                return "HyperWM se nepodařilo načíst {count} nezbytnou součást. Za špatně odvedenou práci viňte tvůrce balíčku vaší distribuce!";
            }
            if assets_no <= 4 {
                return "HyperWM se nepodařilo načíst {count} nezbytné součásti. Za špatně odvedenou práci viňte tvůrce balíčku vaší distribuce!";
            }
            "HyperWM se nepodařilo načíst {count} nezbytných součástí. Za špatně odvedenou práci viňte tvůrce balíčku vaší distribuce!"
        }),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::NotifInvalidMonitorLayout,
        translation: Translation::Text(
            "Rozložení vašich monitorů je nastaveno nesprávně. Monitor {name} se překrývá s ostatními monitory.\nVíce informací naleznete na wiki (stránka Monitors). Toto <b>způsobí</b> problémy.",
        ),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::NotifMonitorModeFail,
        translation: Translation::Text(
            "Monitoru {name} se nepodařilo nastavit žádný z požadovaných režimů, vrací se k režimu {mode}.",
        ),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::NotifMonitorAutoScale,
        translation: Translation::Text(
            "Monitoru {name} bylo předáno neplatné měřítko: {scale}, použije se navrhované měřítko: {fixed_scale}",
        ),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::NotifFailedToLoadPlugin,
        translation: Translation::Text("Nepodařilo se načíst plugin {name}: {error}"),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::NotifCmReloadFailed,
        translation: Translation::Text(
            "Nepodařilo se znovu načíst CM shader, vrací se k rgba/rgbx.",
        ),
    },
    Entry {
        locale: "cs_CZ",
        key: I18nKeys::NotifWideColorNot10b,
        translation: Translation::Text(
            "Monitor {name}: široký barevný gamut je povolen, ale displej není v 10bitovém režimu.",
        ),
    },
];
