// HyperWM tests of src/debug/crash/signal_safe. Expected values: the writers
// are bounded, allocation-free and flush on drop.

use std::ffi::CStr;
use std::fs;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::path::PathBuf;

use hyperwm_compositor::debug::crash::signal_safe::{
    BufFileWriter, MaxLengthCString, getenv, strsignal,
};

fn tmp(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("signal_safe");
    fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn signal_safe_max_length_cstring_appends_and_terminates() {
    let mut s = MaxLengthCString::<16>::new();
    assert_eq!(s.get_str().to_bytes(), b"");
    s.push_str("abc");
    s.push_cstr(c"def");
    assert_eq!(s.get_str().to_bytes(), b"abcdef");
    assert!(!s.bounds_exceeded());
}

#[test]
fn signal_safe_max_length_cstring_stops_at_the_bound() {
    // N bytes hold N - 1 characters and the terminator
    let mut s = MaxLengthCString::<8>::new();
    s.push_str("1234567");
    assert!(!s.bounds_exceeded());
    assert_eq!(s.get_str().to_bytes(), b"1234567");

    s.push_str("8");
    assert!(s.bounds_exceeded());
    assert_eq!(s.get_str().to_bytes(), b"1234567");

    // once exceeded, nothing more is written, even if it would fit
    let mut t = MaxLengthCString::<8>::new();
    t.push_str("12345678");
    assert!(t.bounds_exceeded());
    t.push_str("a");
    assert_eq!(t.get_str().to_bytes(), b"");
}

#[test]
fn signal_safe_max_length_cstring_write_num() {
    let mut s = MaxLengthCString::<32>::new();
    s.write_num(7);
    s.push_str(".txt");
    assert_eq!(s.get_str().to_bytes(), b"7.txt");

    // trailing zeros and zero itself are written (a loop that stops at the first zero would drop them)
    let mut s = MaxLengthCString::<32>::new();
    s.write_num(0);
    assert_eq!(s.get_str().to_bytes(), b"0");

    let mut s = MaxLengthCString::<32>::new();
    s.write_num(100);
    assert_eq!(s.get_str().to_bytes(), b"100");

    let mut s = MaxLengthCString::<32>::new();
    s.write_num(1234567890);
    assert_eq!(s.get_str().to_bytes(), b"1234567890");
}

#[test]
fn signal_safe_max_length_cstring_write_char() {
    let mut s = MaxLengthCString::<4>::new();
    s.write_char(b'a');
    s.write_char(b'b');
    assert_eq!(s.get_str().to_bytes(), b"ab");
    s.write_char(b'c');
    assert_eq!(s.get_str().to_bytes(), b"abc");
    s.write_char(b'd');
    assert!(s.bounds_exceeded());
    assert_eq!(s.get_str().to_bytes(), b"abc");
}

#[test]
fn signal_safe_buf_file_writer_flushes_on_drop_and_in_chunks() {
    let path = tmp("buf_writer.txt");
    let file = fs::File::create(&path).unwrap();
    {
        let mut w = BufFileWriter::<8>::new(file.as_raw_fd());
        w.push_str("hello ");
        w.push_cstr(c"world");
        w.push_char(b'!');
        w.write_char(b'\n');
        // more than the buffer holds goes out in chunks
        w.write(&[b'x'; 30]);
        w.push_str("\n");
    }
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(text, format!("hello world!\n{}\n", "x".repeat(30)));
}

#[test]
fn signal_safe_buf_file_writer_write_num() {
    let path = tmp("buf_writer_num.txt");
    let file = fs::File::create(&path).unwrap();
    {
        let mut w = BufFileWriter::<64>::new(file.as_raw_fd());
        w.write_num(0);
        w.push_char(b' ');
        w.write_num(7);
        w.push_char(b' ');
        w.write_num(10);
        w.push_char(b' ');
        w.write_num(1_000_000);
        w.push_char(b' ');
        w.write_num(usize::MAX);
    }
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(text, format!("0 7 10 1000000 {}", usize::MAX));
}

#[test]
fn signal_safe_buf_file_writer_flush_keeps_order() {
    let path = tmp("buf_writer_flush.txt");
    let file = fs::File::create(&path).unwrap();
    let mut w = BufFileWriter::<512>::new(file.as_raw_fd());
    w.push_str("first,");
    w.flush();
    assert_eq!(fs::read_to_string(&path).unwrap(), "first,");
    w.push_str("second");
    drop(w);
    assert_eq!(fs::read_to_string(&path).unwrap(), "first,second");
}

#[test]
fn signal_safe_write_cmd_output_captures_stdout() {
    let path = tmp("cmd_output.txt");
    let file = fs::File::create(&path).unwrap();
    {
        let mut w = BufFileWriter::<512>::new(file.as_raw_fd());
        w.push_str("[");
        w.write_cmd_output(c"echo hello; echo world | tr a-z A-Z");
        w.push_str("]");
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "[hello\nWORLD\n]");
}

#[test]
fn signal_safe_write_cmd_output_handles_output_larger_than_its_buffers() {
    let path = tmp("cmd_output_large.txt");
    let file = fs::File::create(&path).unwrap();
    {
        let mut w = BufFileWriter::<64>::new(file.as_raw_fd());
        w.write_cmd_output(c"head -c 5000 /dev/zero | tr '\\0' q");
    }
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes.len(), 5000);
    assert!(bytes.iter().all(|&b| b == b'q'));
}

#[test]
fn signal_safe_write_cmd_output_of_a_failing_command_writes_nothing() {
    let path = tmp("cmd_output_fail.txt");
    let file = fs::File::create(&path).unwrap();
    {
        let mut w = BufFileWriter::<64>::new(file.as_raw_fd());
        w.write_cmd_output(c"exit 3");
        w.push_str("end");
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "end");
}

#[test]
fn signal_safe_getenv_reads_the_environment_without_std() {
    // cargo sets these for every test binary
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let got = getenv(c"CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    assert_eq!(got.to_str().unwrap(), manifest_dir);

    // a name is matched whole: a prefix or a longer name is not the variable
    assert!(getenv(c"CARGO_MANIFEST_DI").is_none());
    assert!(getenv(c"CARGO_MANIFEST_DIRX").is_none());
    assert!(getenv(c"HYPERWM_SURELY_NOT_SET_ANYWHERE").is_none());
    assert!(getenv(c"").is_none());
}

#[test]
fn signal_safe_strsignal_names_the_linux_signals() {
    let name = |sig: i32| -> &'static CStr { strsignal(sig) };
    // numbers of x86_64 and aarch64 Linux
    assert_eq!(name(libc::SIGSEGV), c"SEGV");
    assert_eq!(name(libc::SIGABRT), c"ABRT");
    assert_eq!(name(libc::SIGBUS), c"BUS");
    assert_eq!(name(libc::SIGFPE), c"FPE");
    assert_eq!(name(libc::SIGILL), c"ILL");
    assert_eq!(name(libc::SIGTERM), c"TERM");
    assert_eq!(name(libc::SIGKILL), c"KILL");
    assert_eq!(name(libc::SIGINT), c"INT");
    assert_eq!(name(libc::SIGALRM), c"ALRM");
    assert_eq!(name(libc::SIGUSR1), c"USR1");
    assert_eq!(name(11), c"SEGV");
    assert_eq!(name(6), c"ABRT");
    assert_eq!(name(0), c"unknown");
    assert_eq!(name(9999), c"unknown");
    assert_eq!(name(-1), c"unknown");
}
