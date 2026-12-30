// HyperDE's one list of inhibitors from
// every interface it answers (hyperde-dbus's crate documentation, section
// "Inhibitors"; docs/SKELETON.md section 4.12). Designed anew; no code of
// gnome-session is used.
//
// Owner (fleet Picture and tools): unit hyperde-session; docs/PICTURE.md.

//! The inhibitors.
//!
//! An inhibitor holds back logging out, switching the user, suspending or
//! going idle ([`InhibitFlags`]). It comes from `org.hyperde.SessionManager`,
//! `org.freedesktop.ScreenSaver` (idle), `org.freedesktop.PowerManagement`
//! (suspend) or `org.gnome.SessionManager`, and ends with its `Uninhibit`
//! (from the caller that made it) or when that caller leaves the bus.
//! Cookies start at 1, are never 0 and are not reused while in use.
//!
//! A caller may leave the bus while its `Inhibit` is still being answered:
//! the bus's `NameOwnerChanged` then reaches [`Inhibitors::remove_caller`]
//! before [`Inhibitors::add`], which finds nothing to remove. The list keeps
//! the unique names that left (the bus never gives one out again), so that
//! such an inhibitor is refused instead of holding back idling or suspending
//! for the rest of the session.

use std::collections::{BTreeMap, HashSet, VecDeque};

use hyperde_dbus::InhibitFlags;
use hyperde_dbus::inhibitor::InhibitorObject;

/// One inhibitor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inhibitor {
    pub cookie: u32,
    /// The caller's unique bus name (`None`: unknown, a peer connection).
    pub caller: Option<String>,
    pub object: InhibitorObject,
    /// The X11 window `org.gnome.SessionManager.Inhibit` named (recorded
    /// only).
    pub toplevel_xid: u32,
}

/// Why an inhibitor could not be removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UninhibitError {
    /// No inhibitor has the cookie.
    Unknown(u32),
    /// Another caller made it.
    NotYours(u32),
}

impl std::fmt::Display for UninhibitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UninhibitError::Unknown(c) => write!(f, "no inhibitor with cookie {c}"),
            UninhibitError::NotYours(c) => {
                write!(f, "the inhibitor with cookie {c} belongs to another caller")
            }
        }
    }
}

/// How many unique names of callers that left are remembered.
pub const DEPARTED_KEPT: usize = 4096;

/// The list.
#[derive(Debug)]
pub struct Inhibitors {
    next: u32,
    list: BTreeMap<u32, Inhibitor>,
    /// The latest callers that left the bus, oldest first.
    departed: VecDeque<String>,
    departed_set: HashSet<String>,
}

impl Default for Inhibitors {
    fn default() -> Inhibitors {
        Inhibitors {
            next: 1,
            list: BTreeMap::new(),
            departed: VecDeque::new(),
            departed_set: HashSet::new(),
        }
    }
}

impl Inhibitors {
    /// Adds an inhibitor and returns its cookie; `None` when its caller has
    /// left the bus already.
    pub fn add(
        &mut self,
        caller: Option<String>,
        object: InhibitorObject,
        toplevel_xid: u32,
    ) -> Option<u32> {
        if caller
            .as_ref()
            .is_some_and(|c| self.departed_set.contains(c))
        {
            return None;
        }
        let mut cookie = self.next;
        while cookie == 0 || self.list.contains_key(&cookie) {
            cookie = cookie.wrapping_add(1);
        }
        self.next = cookie.wrapping_add(1);
        self.list.insert(
            cookie,
            Inhibitor {
                cookie,
                caller,
                object,
                toplevel_xid,
            },
        );
        Some(cookie)
    }

    /// Removes the inhibitor with `cookie`, if `caller` made it (a caller
    /// that is not known matches only an inhibitor of an unknown caller).
    pub fn remove(
        &mut self,
        caller: Option<&str>,
        cookie: u32,
    ) -> Result<Inhibitor, UninhibitError> {
        let Some(inhibitor) = self.list.get(&cookie) else {
            return Err(UninhibitError::Unknown(cookie));
        };
        if inhibitor.caller.as_deref() != caller {
            return Err(UninhibitError::NotYours(cookie));
        }
        Ok(self.list.remove(&cookie).expect("present"))
    }

    /// Removes every inhibitor of a caller that left the bus, and refuses
    /// the inhibitors it may still be asking for ([`Inhibitors::add`]).
    pub fn remove_caller(&mut self, caller: &str) -> Vec<Inhibitor> {
        if self.departed_set.insert(caller.to_owned()) {
            self.departed.push_back(caller.to_owned());
            while self.departed.len() > DEPARTED_KEPT {
                if let Some(oldest) = self.departed.pop_front() {
                    self.departed_set.remove(&oldest);
                }
            }
        }
        let cookies: Vec<u32> = self
            .list
            .values()
            .filter(|i| i.caller.as_deref() == Some(caller))
            .map(|i| i.cookie)
            .collect();
        cookies
            .into_iter()
            .filter_map(|c| self.list.remove(&c))
            .collect()
    }

    /// The union of the flags.
    pub fn flags(&self) -> InhibitFlags {
        self.list
            .values()
            .fold(InhibitFlags::NONE, |acc, i| acc.union(i.object.flags))
    }

    /// Whether any inhibitor holds back one of `flags`.
    pub fn is_inhibited(&self, flags: InhibitFlags) -> bool {
        self.flags().intersects(flags)
    }

    /// The inhibitors that hold back one of `flags`.
    pub fn holding(&self, flags: InhibitFlags) -> Vec<&Inhibitor> {
        self.list
            .values()
            .filter(|i| i.object.flags.intersects(flags))
            .collect()
    }

    /// Every inhibitor, by cookie.
    pub fn all(&self) -> impl Iterator<Item = &Inhibitor> {
        self.list.values()
    }

    /// The number of inhibitors.
    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperde_dbus::InhibitorSource;

    fn object(flags: u32, source: InhibitorSource) -> InhibitorObject {
        InhibitorObject {
            app_id: "app".into(),
            reason: "why".into(),
            flags: InhibitFlags(flags),
            source,
            pid: 0,
        }
    }

    fn add(list: &mut Inhibitors, caller: &str, flags: u32, source: InhibitorSource) -> u32 {
        list.add(Some(caller.into()), object(flags, source), 0)
            .expect("a caller on the bus")
    }

    #[test]
    fn flags_unite_and_cookies_are_never_zero() {
        let mut list = Inhibitors::default();
        let a = add(&mut list, ":1.1", 8, InhibitorSource::ScreenSaver);
        let b = add(&mut list, ":1.2", 4, InhibitorSource::PowerManagement);
        assert_eq!((a, b), (1, 2));
        assert_eq!(list.flags(), InhibitFlags(12));
        assert!(list.is_inhibited(InhibitFlags::IDLE));
        assert!(!list.is_inhibited(InhibitFlags::LOGOUT));
        assert_eq!(list.holding(InhibitFlags::SUSPEND).len(), 1);
        list.next = u32::MAX;
        let c = add(&mut list, ":1.3", 1, InhibitorSource::SessionManager);
        let d = add(&mut list, ":1.3", 1, InhibitorSource::SessionManager);
        assert_eq!(c, u32::MAX);
        assert_eq!(d, 3, "0 is skipped, 1 and 2 are in use");
    }

    #[test]
    fn only_the_caller_removes_and_leaving_removes_all() {
        let mut list = Inhibitors::default();
        let a = add(&mut list, ":1.1", 1, InhibitorSource::SessionManager);
        add(&mut list, ":1.1", 2, InhibitorSource::GnomeSession);
        add(&mut list, ":1.2", 4, InhibitorSource::GnomeSession);
        assert_eq!(
            list.remove(Some(":1.2"), a),
            Err(UninhibitError::NotYours(a))
        );
        assert_eq!(
            list.remove(Some(":1.1"), 99),
            Err(UninhibitError::Unknown(99))
        );
        assert_eq!(list.remove(Some(":1.1"), a).unwrap().cookie, a);
        assert_eq!(list.remove_caller(":1.1").len(), 1);
        assert_eq!(list.len(), 1);
        assert_eq!(list.flags(), InhibitFlags::SUSPEND);
    }

    // A caller that leaves the bus while its Inhibit is answered: the
    // NameOwnerChanged is handled first, and the inhibitor that comes after
    // it must not stay (it would hold back idling, and with it the screen's
    // lock, for the rest of the session).
    #[test]
    fn a_caller_that_left_before_its_inhibitor_was_added_gets_none() {
        let mut list = Inhibitors::default();
        assert!(list.remove_caller(":1.9").is_empty(), "nothing of it yet");
        assert_eq!(
            list.add(
                Some(":1.9".into()),
                object(InhibitFlags::IDLE.0, InhibitorSource::ScreenSaver),
                0
            ),
            None
        );
        assert!(list.is_empty());
        assert!(!list.is_inhibited(InhibitFlags::IDLE));
        // Other callers are not affected, nor is a peer connection's
        // unknown caller.
        assert!(
            list.add(
                Some(":1.10".into()),
                object(InhibitFlags::IDLE.0, InhibitorSource::ScreenSaver),
                0
            )
            .is_some()
        );
        assert!(
            list.add(
                None,
                object(InhibitFlags::SUSPEND.0, InhibitorSource::PowerManagement),
                0
            )
            .is_some()
        );
        assert_eq!(list.len(), 2);
    }

    // Unique names are never given out again, but the memory of the callers
    // that left is bounded: the oldest are forgotten first.
    #[test]
    fn the_callers_that_left_are_remembered_up_to_a_bound() {
        let mut list = Inhibitors::default();
        for n in 0..=DEPARTED_KEPT {
            list.remove_caller(&format!(":2.{n}"));
        }
        assert_eq!(list.departed.len(), DEPARTED_KEPT);
        assert_eq!(list.departed_set.len(), DEPARTED_KEPT);
        let flags = InhibitFlags::IDLE.0;
        assert!(
            list.add(
                Some(":2.0".into()),
                object(flags, InhibitorSource::ScreenSaver),
                0
            )
            .is_some()
        );
        let last = format!(":2.{DEPARTED_KEPT}");
        assert!(
            list.add(Some(last), object(flags, InhibitorSource::ScreenSaver), 0)
                .is_none()
        );
    }
}
