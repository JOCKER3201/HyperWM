// HyperWM: upstream generates
// `pnp-id-table.c` from the hwdata `pnp.ids` file at build time
// (tool/gen-search-table.py, meson.build) and links the table into the
// library. The table is data of the hwdata package and is not bundled here:
// it is read at runtime when the file is present.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The PNP vendor ID to company name table of the hwdata `pnp.ids` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PnpIds {
    names: HashMap<[u8; 3], String>,
}

impl PnpIds {
    /// An empty table: every lookup fails and the three-letter code is kept.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Parses the text of a `pnp.ids` file: one `ABC<whitespace>Company name`
    /// entry per line, empty lines and `#` comments are skipped.
    pub fn parse(text: &str) -> Self {
        let mut names = HashMap::new();

        for line in text.lines() {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }

            let Some((id, name)) = line.split_once(['\t', ' ']) else {
                continue;
            };
            let id: [u8; 3] = match id.as_bytes().try_into() {
                Ok(id) => id,
                Err(_) => continue,
            };
            let name = name.trim_start();
            if name.is_empty() {
                continue;
            }

            names.insert(id, name.to_owned());
        }

        Self { names }
    }

    /// Loads the table from `path`; an unreadable file gives an empty table.
    pub fn load(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(data) => Self::parse(&String::from_utf8_lossy(&data)),
            Err(_) => Self::empty(),
        }
    }

    /// Loads the table the system provides, searching the data directories
    /// like other freedesktop data (`$XDG_DATA_DIRS`, then `/usr/local/share`
    /// and `/usr/share`) for `hwdata/pnp.ids` and `misc/pnp.ids`. Without the
    /// file the table is empty.
    pub fn from_system() -> Self {
        for path in Self::search_paths() {
            if path.is_file() {
                return Self::load(&path);
            }
        }
        Self::empty()
    }

    fn search_paths() -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = Vec::new();

        match std::env::var_os("XDG_DATA_DIRS") {
            Some(v) if !v.is_empty() => dirs.extend(std::env::split_paths(&v)),
            _ => {
                dirs.push(PathBuf::from("/usr/local/share"));
                dirs.push(PathBuf::from("/usr/share"));
            }
        }
        for fallback in ["/usr/local/share", "/usr/share"] {
            let fallback = PathBuf::from(fallback);
            if !dirs.contains(&fallback) {
                dirs.push(fallback);
            }
        }

        let mut paths = Vec::new();
        for dir in dirs {
            if !dir.is_absolute() {
                continue;
            }
            paths.push(dir.join("hwdata/pnp.ids"));
            paths.push(dir.join("misc/pnp.ids"));
        }
        paths
    }

    /// `pnp_id_table()`: the company name of a three-letter PNP ID.
    pub fn lookup(&self, id: &[u8; 3]) -> Option<&str> {
        self.names.get(id).map(String::as_str)
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// Whether the table has no entries.
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

/// The table of the running system, loaded on first use.
pub fn system_pnp_ids() -> &'static PnpIds {
    static TABLE: OnceLock<PnpIds> = OnceLock::new();
    TABLE.get_or_init(PnpIds::from_system)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_entries() {
        let ids = PnpIds::parse(
            "# comment\n\nABC\tAlpha Corp\nDEF  Delta, Inc.\ntoolong line\nXY\tShort\n",
        );
        assert_eq!(ids.len(), 2);
        assert_eq!(ids.lookup(b"ABC"), Some("Alpha Corp"));
        assert_eq!(ids.lookup(b"DEF"), Some("Delta, Inc."));
        assert_eq!(ids.lookup(b"XYZ"), None);
    }

    #[test]
    fn missing_file_gives_empty_table() {
        let ids = PnpIds::load(Path::new("/nonexistent-hyperwm-test/pnp.ids"));
        assert!(ids.is_empty());
    }
}
