//! claudio: Claude Code that opens and closes instantly.
//!
//! Shows a pixel-identical fake Claude screen immediately (cached from the last real launch)
//! and lets you type, and even send, while the real `claude` boots invisibly in a pseudo
//! terminal. When the real one is ready your keystrokes are replayed into it, and once it has
//! rendered them the real screen is swapped in with a single write. After that it is a
//! transparent pass-through, which hands your shell back as soon as Claude starts quitting.
//! In a new folder the "do you trust this folder" question is answered behind the fake screen.
//!
//! Set CLAUDIO_OFF=1 to run plain claude; CLAUDIO_CLAUDE=<path> picks the claude to run;
//! CLAUDIO_ASK_TRUST=1 shows the trust question instead of answering it.

mod common;
mod session;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use common::*;
use session::Session;
use std::sync::atomic::Ordering;

fn cwd() -> String {
    std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The first screen: the cached frame on the alternate screen, cursor on the prompt.
fn first_paint(frame: &[u8], meta: &Meta) -> Vec<u8> {
    [
        ALT_ON,
        frame,
        cup(meta.caret[0], meta.caret[1]).as_bytes(),
        b"\x1b[?25h",
    ]
    .concat()
}

/// A bug must not leave the terminal in raw mode on the alternate screen.
fn panic_hook(restore: fn()) {
    std::panic::set_hook(Box::new(move |info| {
        if QUIET_PANICS.load(Ordering::Relaxed) {
            return; // inside save_cache: caught and ignored there
        }
        restore();
        eprintln!("\x1b[?1049l\x1b[?25h\r\nclaudio: {info}\r\nclaudio: set CLAUDIO_OFF=1 to run plain claude");
        std::process::exit(1);
    }));
}

fn args() -> Vec<String> {
    std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

fn off() -> bool {
    std::env::var_os("CLAUDIO_OFF").is_some_and(|v| !v.is_empty())
}

#[cfg(unix)]
fn main() {
    use unix::Unix;
    now(); // start the clock
    let args = args();
    if off() || !unix::is_tty() || !trick_ok(&args) {
        unix::passthrough(&args);
    }
    let (rows, cols) = unix::term_size();
    let home = unix::home();
    let cwd = cwd();
    let ctx = Ctx {
        cwd_disp: unix::cwd_disp(&cwd, &home.to_string_lossy()),
        cache: home.join(".cache").join("claudio"),
        default_header: unix::default_header(&cwd),
        cwd,
        args,
    };
    let (frame, meta) = load_frame(&ctx, rows, cols);
    let old = Unix::raw_mode();
    static OLD: std::sync::OnceLock<libc::termios> = std::sync::OnceLock::new();
    let _ = OLD.set(old);
    panic_hook(|| {
        if let Some(t) = OLD.get() {
            unsafe { libc::tcsetattr(0, libc::TCSANOW, t) };
        }
    });
    Unix::write_term(&first_paint(&frame, &meta));
    let Some(mut p) = Unix::spawn(&ctx.args, old, rows, cols) else {
        Unix::write_term(b"\x1b[?1049l\x1b[?25h");
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &old) };
        unix::passthrough(&ctx.args)
    };
    Session::new(&mut p, &ctx, home, rows, cols).run(frame, meta)
}

#[cfg(windows)]
fn main() {
    use windows::Win;
    now(); // start the clock
    let args = args();
    if args.first().map(String::as_str) == Some("--claudio-reaper") {
        windows::reaper(
            args.get(1).map(String::as_str).unwrap_or(""),
            &windows::parse_handles(&args[2.min(args.len())..]),
        );
    }
    let claude = windows::find_claude();
    if off() || !windows::is_tty() || !trick_ok(&args) {
        windows::passthrough(claude.as_deref(), &args);
    }
    let (rows, cols) = windows::term_size();
    let home = windows::home();
    let cwd = cwd();
    let local = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.clone());
    let ctx = Ctx {
        cwd_disp: cwd.clone(), // Claude Code on Windows shows the full path
        cache: local.join("claudio").join("cache"),
        default_header: windows::default_header(claude.as_deref(), &cwd),
        cwd,
        args,
    };
    let (frame, meta) = load_frame(&ctx, rows, cols);
    windows::console_raw();
    panic_hook(windows::console_restore);
    let mut writer = windows::ConsoleWriter::default();
    writer.write(&first_paint(&frame, &meta));
    let cmdline = windows::spawn_cmdline(claude.as_deref(), &ctx.args);
    let Some(mut p) = Win::spawn(&cmdline, rows, cols, writer) else {
        let mut w = windows::ConsoleWriter::default();
        w.write(b"\x1b[?1049l\x1b[?2004l\x1b[?1004l\x1b[?25h");
        windows::console_restore();
        windows::passthrough(claude.as_deref(), &ctx.args)
    };
    Session::new(&mut p, &ctx, home, rows, cols).run(frame, meta)
}
