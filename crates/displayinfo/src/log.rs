// Ported from libdisplay-info 0.3.0 (MIT):
//   log.c
//   include/log.h
// See LICENSES/libdisplay-info-MIT.txt.
//
// Private logging utilities.
//
// PORT: upstream stores a `struct di_logger *` in every parsed structure for
// the duration of the parse; here the logger is passed to the parse functions
// explicitly and nothing keeps it alive afterwards.

use std::fmt::{self, Write};

use crate::memory_stream::MemoryStream;

/// Collects the parse failures of one section (`struct di_logger`).
#[derive(Debug)]
pub struct Logger<'a> {
    /// The shared stream every section writes to.
    pub f: &'a mut MemoryStream,
    /// The section name printed before the first failure of the section.
    pub section: String,
    pub initialized: bool,
}

impl<'a> Logger<'a> {
    pub fn new(f: &'a mut MemoryStream, section: impl Into<String>) -> Self {
        Self {
            f,
            section: section.into(),
            initialized: false,
        }
    }

    /// `_di_logger_va_add_failure()` and `_di_logger_add_failure()`.
    pub fn add_failure(&mut self, args: fmt::Arguments<'_>) {
        if !self.initialized {
            if self.f.tell() > 0 {
                let _ = writeln!(self.f);
            }
            let _ = writeln!(self.f, "{}:", self.section);
            self.initialized = true;
        }

        let _ = write!(self.f, "  ");
        let _ = self.f.write_fmt(args);
        let _ = writeln!(self.f);
    }

    /// The `add_failure_until()` helpers of `edid.c` and `cta.c`: logs only if
    /// `current_revision` (the revision of the structure being parsed) is not
    /// greater than `revision`.
    pub fn add_failure_until(
        &mut self,
        current_revision: i32,
        revision: i32,
        args: fmt::Arguments<'_>,
    ) {
        if current_revision > revision {
            return;
        }
        self.add_failure(args);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_are_separated() {
        let mut m = MemoryStream::open();
        {
            let mut a = Logger::new(&mut m, "Block 0");
            add_failure!(a, "first {}", 1);
            add_failure!(a, "second");
        }
        {
            let mut b = Logger::new(&mut m, "Block 1");
            add_failure_until!(b, 5, 4, "skipped");
            add_failure_until!(b, 4, 4, "third");
        }
        assert_eq!(
            m.close(),
            "Block 0:\n  first 1\n  second\n\nBlock 1:\n  third\n"
        );
    }
}
