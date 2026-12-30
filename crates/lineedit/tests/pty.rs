//! The terminal console on a pseudo-terminal the test creates: raw mode on
//! entry, restored on every exit path, window size, real byte-by-byte key
//! input and the escape timeout.

mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use common::{drive, drive_then_hang_up, open_pty};
use hyperwm_lineedit::terminal::make_raw;
use hyperwm_lineedit::{Console, LineEditor, ReadResult, Tty};
use rustix::termios::{LocalModes, Termios, Winsize, tcgetattr, tcsetwinsize};

/// `Termios` has no `PartialEq`; its `Debug` output lists every field.
fn attrs(termios: &Termios) -> String {
    format!("{termios:?}")
}

fn editor_on(slave: std::os::fd::OwnedFd) -> LineEditor {
    LineEditor::from_tty(Tty::from_fd(slave).expect("tty"))
}

#[test]
fn a_line_typed_on_a_terminal_is_read_in_raw_mode_and_the_terminal_is_restored() {
    let pty = open_pty();
    let probe = rustix::io::dup(&pty.slave).unwrap();
    let before = tcgetattr(&probe).unwrap();
    assert!(
        before
            .local_modes
            .contains(LocalModes::ICANON | LocalModes::ECHO),
        "a fresh pty is cooked"
    );

    let driver = drive(pty.master, |term| {
        term.expect("> ");
        let during = term.attributes();
        assert!(
            !during
                .local_modes
                .intersects(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG)
        );
        term.send(b"hel");
        term.send(b"lo\x7f\x7fp\r");
    });
    let mut editor = editor_on(pty.slave);
    let result = editor.read_line("> ").unwrap();
    assert_eq!(result, ReadResult::Line("help".to_owned()));

    // Restored while the editor (and its descriptors) are still alive.
    let after = tcgetattr(&probe).unwrap();
    assert_eq!(attrs(&after), attrs(&before));
    drop(editor);

    let output = driver.join();
    // The terminal's own NL to CR NL translation applies to our CR LF.
    assert_eq!(output, "> hello\x1b[D\x1b[K\x1b[D\x1b[Kp\r\r\n");
}

#[test]
fn the_terminal_does_not_echo_while_editing() {
    let pty = open_pty();
    let driver = drive(pty.master, |term| {
        term.expect("> ");
        term.send(b"secret\r");
    });
    let mut editor = editor_on(pty.slave);
    assert_eq!(
        editor.read_line("> ").unwrap(),
        ReadResult::Line("secret".to_owned())
    );
    drop(editor);
    // Every "secret" in the output is our own echo of the editor's drawing,
    // once; a line-discipline echo would add a second copy.
    let output = driver.join();
    assert_eq!(output.matches("secret").count(), 1, "{output:?}");
}

#[test]
fn ctrl_c_ctrl_d_and_arrow_keys_arrive_as_bytes() {
    let pty = open_pty();
    let probe = rustix::io::dup(&pty.slave).unwrap();
    let before = tcgetattr(&probe).unwrap();
    let driver = drive(pty.master, |term| {
        term.expect("> ");
        term.send(b"abc\x03");
        // Input is only sent once the next prompt shows that the editor is
        // in raw mode again; in between the terminal is cooked.
        term.expect("^C\r\r\n> ");
        term.send(b"\x1b[A\r");
        term.expect("earlier\r\r\n> ");
        term.send(b"\x04");
    });
    let mut editor = editor_on(pty.slave);
    editor.history_mut().add("earlier");
    assert_eq!(editor.read_line("> ").unwrap(), ReadResult::Interrupted);
    assert_eq!(attrs(&tcgetattr(&probe).unwrap()), attrs(&before));
    assert_eq!(
        editor.read_line("> ").unwrap(),
        ReadResult::Line("earlier".to_owned())
    );
    assert_eq!(editor.read_line("> ").unwrap(), ReadResult::Eof);
    assert_eq!(attrs(&tcgetattr(&probe).unwrap()), attrs(&before));
    drop(editor);
    driver.join();
}

#[test]
fn a_lone_escape_is_told_apart_from_a_sequence_by_the_timeout() {
    let pty = open_pty();
    let driver = drive(pty.master, |term| {
        term.expect("> ");
        // Ctrl-R, a query, then a lone ESC: the search ends after the
        // timeout and the matched line is edited further.
        term.send(b"\x12ls");
        term.expect("(reverse-i-search)`ls': ls");
        term.send(b"\x1b");
        term.expect("> ls");
        term.send(b"!\r");
    });
    let mut editor = editor_on(pty.slave);
    editor.history_mut().add("ls");
    assert_eq!(
        editor.read_line("> ").unwrap(),
        ReadResult::Line("!ls".to_owned())
    );
    drop(editor);
    driver.join();
}

#[test]
fn a_sequence_split_across_writes_is_still_one_key() {
    let pty = open_pty();
    let driver = drive(pty.master, |term| {
        term.expect("> ");
        term.send(b"ab\x1b");
        std::thread::sleep(Duration::from_millis(50));
        term.send(b"[D");
        std::thread::sleep(Duration::from_millis(50));
        term.send(b"X\r");
    });
    let mut editor = editor_on(pty.slave);
    assert_eq!(
        editor.read_line("> ").unwrap(),
        ReadResult::Line("aXb".to_owned())
    );
    drop(editor);
    driver.join();
}

#[test]
fn the_window_width_comes_from_the_terminal() {
    let pty = open_pty();
    let mut tty = Tty::from_fd(pty.slave).unwrap();
    assert_eq!(tty.width(), 80, "no size set: the default");
    tcsetwinsize(
        &pty.master,
        Winsize {
            ws_row: 24,
            ws_col: 33,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )
    .unwrap();
    assert_eq!(tty.width(), 33);
    tcsetwinsize(
        &pty.master,
        Winsize {
            ws_row: 24,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )
    .unwrap();
    assert_eq!(tty.width(), 80, "a zero width is no width");
}

#[test]
fn long_lines_wrap_at_the_terminal_width() {
    let pty = open_pty();
    tcsetwinsize(
        &pty.master,
        Winsize {
            ws_row: 24,
            ws_col: 10,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )
    .unwrap();
    let driver = drive(pty.master, |term| {
        term.expect("> ");
        term.send(b"abcdefghi\r");
    });
    let mut editor = editor_on(pty.slave);
    assert_eq!(
        editor.read_line("> ").unwrap(),
        ReadResult::Line("abcdefghi".to_owned())
    );
    drop(editor);
    let output = driver.join();
    assert_eq!(output, "> abcdefg\r\x1b[J> abcdefgh \ri\r\r\n");
}

#[test]
fn raw_mode_is_entered_once_and_left_by_drop() {
    let pty = open_pty();
    let probe = rustix::io::dup(&pty.slave).unwrap();
    let before = tcgetattr(&probe).unwrap();
    let mut tty = Tty::from_fd(pty.slave).unwrap();
    assert!(!tty.is_raw());
    tty.enter_raw().unwrap();
    tty.enter_raw().unwrap();
    assert!(tty.is_raw());
    let raw = tcgetattr(&probe).unwrap();
    let mut expected = before.clone();
    make_raw(&mut expected);
    assert_eq!(attrs(&raw), attrs(&expected));
    tty.leave_raw();
    assert_eq!(
        attrs(&tcgetattr(&probe).unwrap()),
        attrs(&before),
        "the first entry's state is what comes back"
    );
    tty.leave_raw();
    tty.enter_raw().unwrap();
    drop(tty);
    assert_eq!(attrs(&tcgetattr(&probe).unwrap()), attrs(&before));
}

#[test]
fn raw_mode_keeps_output_post_processing() {
    let pty = open_pty();
    let probe = rustix::io::dup(&pty.slave).unwrap();
    let before = tcgetattr(&probe).unwrap();
    let mut tty = Tty::from_fd(pty.slave).unwrap();
    tty.enter_raw().unwrap();
    assert_eq!(tcgetattr(&probe).unwrap().output_modes, before.output_modes);
}

#[test]
fn a_panic_while_editing_restores_the_terminal_before_it_propagates() {
    let pty = open_pty();
    let probe = rustix::io::dup(&pty.slave).unwrap();
    let before = tcgetattr(&probe).unwrap();
    let driver = drive(pty.master, |term| {
        term.expect("> ");
        term.send(b"x\t");
    });
    let mut editor = editor_on(pty.slave);
    // A completer that panics, called by Tab.
    editor.set_completer(Some(Box::new(|_, _| panic!("completer failed"))));
    let crashed = catch_unwind(AssertUnwindSafe(|| editor.read_line("> ")));
    assert!(crashed.is_err(), "the panic propagates");
    // The editor is still alive; the terminal is already back.
    assert_eq!(attrs(&tcgetattr(&probe).unwrap()), attrs(&before));
    drop(editor);
    driver.join();
}

#[test]
fn a_closed_terminal_ends_the_input() {
    let pty = open_pty();
    let driver = drive_then_hang_up(pty.master, |term| {
        term.expect("> ");
        term.send(b"abc");
        term.expect("> abc");
        // The master is dropped when the script returns: the terminal is gone.
    });
    let mut editor = editor_on(pty.slave);
    let result = editor.read_line("> ").unwrap();
    driver.join().unwrap();
    assert_eq!(result, ReadResult::Line("abc".to_owned()));
    // A hung-up terminal cannot be put into raw mode again.
    assert!(editor.read_line("> ").is_err());
}

#[test]
fn wide_text_round_trips_through_a_terminal() {
    let pty = open_pty();
    let driver = drive(pty.master, |term| {
        term.expect("> ");
        term.send("\u{e9}\u{f1}\u{fc} \u{3042}\u{3044}\r".as_bytes());
    });
    let mut editor = editor_on(pty.slave);
    assert_eq!(
        editor.read_line("> ").unwrap(),
        ReadResult::Line("\u{e9}\u{f1}\u{fc} \u{3042}\u{3044}".to_owned())
    );
    drop(editor);
    driver.join();
}
