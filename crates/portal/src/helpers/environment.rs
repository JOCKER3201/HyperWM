// The environment the portal reads and hands to the programs it runs.
//
// The portal's thread may carry its own variables (the tests run several
// portals in one process, each with its private runtime directory, PATH and
// display); without them the process environment answers.

use std::cell::RefCell;
use std::collections::HashMap;

use hyperwm_utils::os::process::Process;

thread_local! {
    static OVERRIDES: RefCell<HashMap<String, Option<String>>> = RefCell::new(HashMap::new());
}

/// Gives this thread's portal its own values of some variables (`None`:
/// unset). Replaces earlier overrides.
pub fn set_overrides(vars: HashMap<String, Option<String>>) {
    OVERRIDES.with(|o| *o.borrow_mut() = vars);
}

/// `getenv(name)`, empty values included.
pub fn get_env(name: &str) -> Option<String> {
    if let Some(value) = OVERRIDES.with(|o| o.borrow().get(name).cloned()) {
        return value;
    }
    std::env::var(name).ok()
}

/// Every override, for a lookup that wants them all (PipeWire's options).
pub fn lookup_os(name: &str) -> Option<std::ffi::OsString> {
    get_env(name).map(Into::into)
}

/// Adds the overrides with a value to a child's environment (the child
/// otherwise inherits the process environment).
pub fn apply_to(process: &mut Process) {
    let vars: Vec<(String, String)> = OVERRIDES.with(|o| {
        o.borrow()
            .iter()
            .filter_map(|(k, v)| v.clone().map(|v| (k.clone(), v)))
            .collect()
    });
    for (name, value) in vars {
        process.add_env(&name, &value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_win_and_can_unset() {
        let mut vars = HashMap::new();
        vars.insert(
            "HYPERWM_PORTAL_TEST_VAR".to_owned(),
            Some("value".to_owned()),
        );
        vars.insert("PATH".to_owned(), None);
        set_overrides(vars);
        assert_eq!(get_env("HYPERWM_PORTAL_TEST_VAR").as_deref(), Some("value"));
        assert_eq!(get_env("PATH"), None);
        set_overrides(HashMap::new());
        assert_eq!(get_env("HYPERWM_PORTAL_TEST_VAR"), None);
    }
}
