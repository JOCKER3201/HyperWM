// Ported from libxkbcommon 1.13.2 (MIT):
//   src/atom.h
//   src/atom.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: strings are stored as `Rc<str>` so `atom_text` can hand out a cheap clone instead of
// PORT: a pointer into the table; the NULL entry at index 0 is `None`.

//! Insert-only string interning table.

use std::rc::Rc;

/// An interned string (`xkb_atom_t`).
pub type Atom = u32;

/// The "no atom" value.
pub const XKB_ATOM_NONE: Atom = 0;

/// FNV-1a (http://www.isthe.com/chongo/tech/comp/fnv/).
#[inline]
fn hash_buf(string: &[u8]) -> u32 {
    let len = string.len();
    let mut hash: u32 = 2_166_136_261;
    for i in 0..len.div_ceil(2) {
        hash ^= u32::from(string[i]);
        hash = hash.wrapping_mul(0x0100_0193);
        hash ^= u32::from(string[len - 1 - i]);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// The atom table is an insert-only linear probing hash table
/// mapping strings to atoms. Another array maps the atoms to
/// strings. The atom value is the position in the strings array.
#[derive(Debug)]
pub struct AtomTable {
    index: Vec<Atom>,
    strings: Vec<Option<Rc<str>>>,
}

impl Default for AtomTable {
    fn default() -> Self {
        Self::new()
    }
}

impl AtomTable {
    /// `atom_table_new`.
    pub fn new() -> Self {
        Self {
            index: vec![XKB_ATOM_NONE; 4],
            strings: vec![None],
        }
    }

    /// `atom_table_size`.
    pub fn size(&self) -> usize {
        self.strings.len()
    }

    /// `atom_text`: `None` for `XKB_ATOM_NONE`; panics on an out-of-range atom
    /// (upstream asserts).
    pub fn text(&self, atom: Atom) -> Option<Rc<str>> {
        assert!((atom as usize) < self.strings.len(), "atom out of range");
        self.strings[atom as usize].clone()
    }

    /// `atom_intern`: returns the atom of `string`, adding it if `add` is set; returns
    /// `XKB_ATOM_NONE` if it is absent and `add` is not set.
    pub fn intern(&mut self, string: &str, add: bool) -> Atom {
        // len(string) > 0.8 * index_size
        if self.strings.len() > (self.index.len() / 5) * 4 {
            let index_size = self.index.len() * 2;
            self.index = vec![XKB_ATOM_NONE; index_size];
            for j in 1..self.strings.len() {
                let s = self.strings[j].as_deref().unwrap_or_default();
                let hash = hash_buf(s.as_bytes());
                for i in 0..index_size {
                    let index_pos = (hash as usize).wrapping_add(i) & (index_size - 1);
                    if index_pos == 0 {
                        continue;
                    }

                    if self.index[index_pos] == XKB_ATOM_NONE {
                        self.index[index_pos] = j as Atom;
                        break;
                    }
                }
            }
        }

        let index_size = self.index.len();
        let hash = hash_buf(string.as_bytes());
        for i in 0..index_size {
            let index_pos = (hash as usize).wrapping_add(i) & (index_size - 1);
            if index_pos == 0 {
                continue;
            }

            let existing_atom = self.index[index_pos];
            if existing_atom == XKB_ATOM_NONE {
                if add {
                    let new_atom = self.strings.len() as Atom;
                    self.strings.push(Some(Rc::from(string)));
                    self.index[index_pos] = new_atom;
                    return new_atom;
                } else {
                    return XKB_ATOM_NONE;
                }
            }

            if self.strings[existing_atom as usize].as_deref() == Some(string) {
                return existing_atom;
            }
        }

        unreachable!("couldn't find an empty slot during probing");
    }
}

#[cfg(test)]
mod tests {
    // Ported from libxkbcommon 1.13.2 test/atom.c.
    use super::*;

    /// Small deterministic xorshift generator (upstream uses rand() with a time seed).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as u32
        }
    }

    fn random_string(rng: &mut Rng) -> String {
        const RANDOM_CHARS: &[u8] =
            b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";
        let len = rng.next() % 15;
        (0..len)
            .map(|_| RANDOM_CHARS[rng.next() as usize % RANDOM_CHARS.len()] as char)
            .collect()
    }

    #[test]
    fn atom_random_strings() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let mut table = AtomTable::new();
        let n = 1 + rng.next() % 20000;
        let mut arr: Vec<(Atom, String)> = Vec::new();
        while arr.len() < n as usize {
            let s = random_string(&mut rng);
            let atom = table.intern(&s, false);
            if atom != XKB_ATOM_NONE {
                let string = table.text(atom).unwrap();
                assert_eq!(&*string, s, "got a collision, but strings don't match!");
                // OK, got a real collision.
                continue;
            }
            let atom = table.intern(&s, true);
            assert_ne!(atom, XKB_ATOM_NONE, "failed to intern! string: {s}");
            arr.push((atom, s));
        }
        for (atom, s) in &arr {
            assert_eq!(
                &*table.text(*atom).unwrap(),
                s.as_str(),
                "looked-up string doesn't match!"
            );
        }
    }

    #[test]
    fn atom_main() {
        let mut table = AtomTable::new();
        assert!(table.text(XKB_ATOM_NONE).is_none());

        let atom1 = table.intern("hello", true);
        assert_ne!(atom1, XKB_ATOM_NONE);
        assert_eq!(atom1, table.intern("hello", false));
        assert_eq!(&*table.text(atom1).unwrap(), "hello");

        let atom2 = table.intern(&"hello"[..3], true);
        assert_ne!(atom2, XKB_ATOM_NONE);
        assert_ne!(atom1, atom2);
        assert_eq!(&*table.text(atom2).unwrap(), "hel");
        assert_eq!(table.intern("hel", false), atom2);
        assert_eq!(table.intern("hell", false), XKB_ATOM_NONE);
        assert_eq!(table.intern("hello", false), atom1);

        let atom3 = table.intern("", true);
        assert_ne!(atom3, XKB_ATOM_NONE);
        assert_eq!(table.intern("", false), atom3);
    }
}
