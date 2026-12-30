// Ported from libdisplay-info 0.3.0 (MIT):
//   memory-stream.c
//   include/memory-stream.h
// See LICENSES/libdisplay-info-MIT.txt.
//
// Utility functions for memory streams.
//
// PORT: upstream wraps `open_memstream()`; the stream is a growable string, so
// opening cannot fail and closing returns the text directly.

use std::fmt;

/// A write-only in-memory text stream (`struct memory_stream`).
#[derive(Debug, Default, Clone)]
pub struct MemoryStream {
    str: String,
}

impl MemoryStream {
    /// `memory_stream_open()`.
    pub fn open() -> Self {
        Self::default()
    }

    /// `ftell()` on the stream: the number of bytes written so far.
    pub fn tell(&self) -> usize {
        self.str.len()
    }

    /// `memory_stream_close()`: returns the written text.
    pub fn close(self) -> String {
        self.str
    }

    /// `memory_stream_cleanup()`: closes the stream and drops the text.
    pub fn cleanup(self) {
        drop(self.close());
    }
}

impl fmt::Write for MemoryStream {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.str.push_str(s);
        Ok(())
    }
}
