//! Windows: claude runs in a pseudo console (ConPTY). Needs Windows 10 1809+ and a VT terminal.

#![allow(clippy::upper_case_acronyms)]

use crate::common::*;
use crate::session::{Ev, Platform};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;

type HANDLE = isize;

#[repr(C)]
#[derive(Clone, Copy)]
struct COORD {
    x: i16,
    y: i16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SMALL_RECT {
    left: i16,
    top: i16,
    right: i16,
    bottom: i16,
}

#[repr(C)]
struct CONSOLE_SCREEN_BUFFER_INFO {
    size: COORD,
    cursor: COORD,
    attributes: u16,
    window: SMALL_RECT,
    max_size: COORD,
}

#[repr(C)]
struct STARTUPINFOW {
    cb: u32,
    reserved: *mut u16,
    desktop: *mut u16,
    title: *mut u16,
    x: u32,
    y: u32,
    x_size: u32,
    y_size: u32,
    x_count_chars: u32,
    y_count_chars: u32,
    fill_attribute: u32,
    flags: u32,
    show_window: u16,
    cb_reserved2: u16,
    reserved2: *mut u8,
    std_input: HANDLE,
    std_output: HANDLE,
    std_error: HANDLE,
}

#[repr(C)]
struct STARTUPINFOEXW {
    startup_info: STARTUPINFOW,
    attribute_list: *mut c_void,
}

#[repr(C)]
#[derive(Default)]
struct PROCESS_INFORMATION {
    process: HANDLE,
    thread: HANDLE,
    process_id: u32,
    thread_id: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetStdHandle(n: u32) -> HANDLE;
    fn GetConsoleMode(h: HANDLE, mode: *mut u32) -> i32;
    fn SetConsoleMode(h: HANDLE, mode: u32) -> i32;
    fn SetConsoleCtrlHandler(routine: *const c_void, add: i32) -> i32;
    fn ReadConsoleW(h: HANDLE, buf: *mut u16, n: u32, read: *mut u32, control: *const c_void) -> i32;
    fn WriteConsoleW(h: HANDLE, buf: *const u16, n: u32, written: *mut u32, reserved: *const c_void) -> i32;
    fn GetConsoleScreenBufferInfo(h: HANDLE, info: *mut CONSOLE_SCREEN_BUFFER_INFO) -> i32;
    fn CreatePipe(read: *mut HANDLE, write: *mut HANDLE, attrs: *const c_void, size: u32) -> i32;
    fn ReadFile(h: HANDLE, buf: *mut u8, n: u32, read: *mut u32, overlapped: *mut c_void) -> i32;
    fn WriteFile(h: HANDLE, buf: *const u8, n: u32, written: *mut u32, overlapped: *mut c_void) -> i32;
    fn CloseHandle(h: HANDLE) -> i32;
    fn CreatePseudoConsole(size: COORD, input: HANDLE, output: HANDLE, flags: u32, hpc: *mut HANDLE) -> i32;
    fn ResizePseudoConsole(hpc: HANDLE, size: COORD) -> i32;
    fn ClosePseudoConsole(hpc: HANDLE);
    fn InitializeProcThreadAttributeList(list: *mut c_void, count: u32, flags: u32, size: *mut usize) -> i32;
    fn UpdateProcThreadAttribute(
        list: *mut c_void,
        flags: u32,
        attribute: usize,
        value: *const c_void,
        size: usize,
        previous: *mut c_void,
        returned: *mut usize,
    ) -> i32;
    fn CreateProcessW(
        app: *const u16,
        cmdline: *mut u16,
        process_attrs: *const c_void,
        thread_attrs: *const c_void,
        inherit: i32,
        flags: u32,
        env: *const c_void,
        cwd: *const u16,
        startup: *const STARTUPINFOEXW,
        info: *mut PROCESS_INFORMATION,
    ) -> i32;
    fn WaitForSingleObject(h: HANDLE, ms: u32) -> u32;
    fn GetExitCodeProcess(h: HANDLE, code: *mut u32) -> i32;
    fn TerminateProcess(h: HANDLE, code: u32) -> i32;
    fn GetProcessId(h: HANDLE) -> u32;
    fn QueryFullProcessImageNameW(h: HANDLE, flags: u32, name: *mut u16, size: *mut u32) -> i32;
    fn SetHandleInformation(h: HANDLE, mask: u32, flags: u32) -> i32;
}

const STD_INPUT: u32 = -10i32 as u32;
const STD_OUTPUT: u32 = -11i32 as u32;
const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x20016;
const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: usize = 0x20002;
const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x80000;
const DETACHED_PROCESS: u32 = 0x8;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
const STARTF_USESTDHANDLES: u32 = 0x100;
const HANDLE_FLAG_INHERIT: u32 = 1;
const INFINITE: u32 = 0xFFFF_FFFF;
const WAIT_OBJECT_0: u32 = 0;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn stdin_h() -> HANDLE {
    unsafe { GetStdHandle(STD_INPUT) }
}

fn stdout_h() -> HANDLE {
    unsafe { GetStdHandle(STD_OUTPUT) }
}

fn console_mode(h: HANDLE) -> Option<u32> {
    let mut m = 0;
    (unsafe { GetConsoleMode(h, &mut m) } != 0).then_some(m)
}

pub fn is_tty() -> bool {
    console_mode(stdin_h()).is_some() && console_mode(stdout_h()).is_some()
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\"))
}

pub fn term_size() -> (usize, usize) {
    let mut i: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
    if unsafe { GetConsoleScreenBufferInfo(stdout_h(), &mut i) } != 0 {
        let w = &i.window;
        let (r, c) = ((w.bottom - w.top + 1) as usize, (w.right - w.left + 1) as usize);
        if r > 0 && c > 0 {
            return (r, c);
        }
    }
    (30, 120)
}

/// Quote one argument for a Windows command line (MS C runtime rules).
fn qarg(a: &str) -> String {
    if !a.is_empty() && !a.contains([' ', '\t', '\n', '"']) {
        return a.to_string();
    }
    let mut out = String::from('"');
    let mut bs = 0;
    for ch in a.chars() {
        if ch == '\\' {
            bs += 1;
            continue;
        }
        if ch == '"' {
            out += &"\\".repeat(bs * 2 + 1);
            out.push('"');
        } else {
            out += &"\\".repeat(bs);
            out.push(ch);
        }
        bs = 0;
    }
    out += &"\\".repeat(bs * 2);
    out.push('"');
    out
}

/// Path of the real claude executable (CLAUDIO_CLAUDE overrides).
pub fn find_claude() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("CLAUDIO_CLAUDE").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    for d in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        if d.as_os_str().is_empty() {
            continue;
        }
        let exe = d.join("claude.exe");
        if exe.is_file() {
            return Some(exe);
        }
        let cmd = d.join("claude.cmd");
        if cmd.is_file() {
            // npm shim: run the native binary it points at directly
            let exe = d
                .join("node_modules")
                .join("@anthropic-ai")
                .join("claude-code")
                .join("bin")
                .join("claude.exe");
            return Some(if exe.is_file() { exe } else { cmd });
        }
    }
    None
}

fn is_script(p: &Path) -> bool {
    p.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
}

fn claude_cmdline(claude: Option<&Path>, args: &[String]) -> String {
    let exe = claude
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "claude.exe".into());
    let line = std::iter::once(exe.as_str())
        .chain(args.iter().map(|s| s.as_str()))
        .map(qarg)
        .collect::<Vec<_>>()
        .join(" ");
    if claude.is_some_and(is_script) {
        format!("cmd.exe /d /c {line}")
    } else {
        line
    }
}

/// Run plain claude and leave with its exit code.
pub fn passthrough(claude: Option<&Path>, args: &[String]) -> ! {
    unsafe { SetConsoleCtrlHandler(std::ptr::null(), 1) }; // Ctrl-C is claude's
    let status = match claude {
        Some(p) => std::process::Command::new(p).args(args).status(),
        None => std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "claude"])
            .args(args)
            .status(),
    };
    match status {
        Ok(s) => std::process::exit(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("claudio: cannot run claude: {e}");
            std::process::exit(127)
        }
    }
}

pub fn default_header(claude: Option<&Path>, cwd: &str) -> Vec<String> {
    let version = claude
        .and_then(|p| p.parent()?.parent().map(|d| d.join("package.json")))
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|j| j.get("version")?.as_str().map(String::from))
        .unwrap_or_default();
    vec![
        String::new(),
        format!(" ▐▛███▜▌   Claude Code v{version}"),
        "▝▜█████▛▘".to_string(),
        format!("  ▘▘ ▝▝    {cwd}"),
    ]
}

fn pipe_write(h: HANDLE, mut b: &[u8]) -> bool {
    while !b.is_empty() {
        let mut n = 0u32;
        if unsafe { WriteFile(h, b.as_ptr(), b.len().min(1 << 20) as u32, &mut n, std::ptr::null_mut()) } == 0 {
            return false;
        }
        b = &b[n as usize..];
    }
    true
}

/// Read a pipe until it ends, handing each chunk to `put`.
fn pipe_reader(h: HANDLE, mut put: impl FnMut(Vec<u8>)) {
    let mut buf = vec![0u8; 65536];
    loop {
        let mut n = 0u32;
        if unsafe { ReadFile(h, buf.as_mut_ptr(), buf.len() as u32, &mut n, std::ptr::null_mut()) } == 0 || n == 0 {
            return;
        }
        put(buf[..n as usize].to_vec());
    }
}

// ---------------------------------------------------------------- the user's console
/// The console modes to put back on exit: (input, output).
static CON: std::sync::Mutex<(Option<u32>, Option<u32>)> = std::sync::Mutex::new((None, None));

/// VT input without line editing, echo or Ctrl-C processing; VT output.
pub fn console_raw() {
    let (i, o) = (console_mode(stdin_h()), console_mode(stdout_h()));
    if let Ok(mut c) = CON.lock() {
        *c = (i, o);
    }
    unsafe {
        SetConsoleMode(stdin_h(), 0x0200 | 0x0080); // VT input, extended flags
                                                    // processed output, wrap at EOL, VT processing, no auto CR on LF
        SetConsoleMode(stdout_h(), o.unwrap_or(0) | 0x1 | 0x2 | 0x4 | 0x8);
        SetConsoleCtrlHandler(std::ptr::null(), 1);
    }
}

pub fn console_restore() {
    let (i, o) = CON.lock().map(|c| *c).unwrap_or((None, None));
    unsafe {
        if let Some(m) = i {
            SetConsoleMode(stdin_h(), m);
        }
        if let Some(m) = o {
            SetConsoleMode(stdout_h(), m);
        }
    }
}

/// Writes UTF-8 to the console, keeping a character split across writes for the next one.
#[derive(Default)]
pub struct ConsoleWriter {
    pending: Vec<u8>,
}

impl ConsoleWriter {
    pub fn write(&mut self, b: &[u8]) {
        self.pending.extend_from_slice(b);
        let mut text = String::new();
        let mut rest: &[u8] = &self.pending;
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    text.push_str(s);
                    rest = &[];
                    break;
                }
                Err(e) => {
                    let (ok, bad) = rest.split_at(e.valid_up_to());
                    text.push_str(unsafe { std::str::from_utf8_unchecked(ok) });
                    match e.error_len() {
                        Some(n) => {
                            text.push('\u{fffd}');
                            rest = &bad[n..];
                        }
                        None => {
                            rest = bad; // incomplete character: wait for the rest
                            break;
                        }
                    }
                }
            }
        }
        self.pending = rest.to_vec();
        let w: Vec<u16> = text.encode_utf16().collect();
        let mut off = 0;
        while off < w.len() {
            let mut n = 0u32;
            let chunk = (w.len() - off).min(16384);
            if unsafe { WriteConsoleW(stdout_h(), w[off..].as_ptr(), chunk as u32, &mut n, std::ptr::null()) } == 0
                || n == 0
            {
                return;
            }
            off += n as usize;
        }
    }
}

fn stdin_reader(tx: Sender<Ev>) {
    let mut buf = vec![0u16; 4096];
    let mut high: Option<u16> = None;
    loop {
        let mut n = 0u32;
        if unsafe { ReadConsoleW(stdin_h(), buf.as_mut_ptr(), buf.len() as u32, &mut n, std::ptr::null()) } == 0 {
            sleep(0.05);
            continue;
        }
        let mut units: Vec<u16> = high
            .take()
            .into_iter()
            .chain(buf[..n as usize].iter().copied())
            .collect();
        if units.last().is_some_and(|u| (0xD800..0xDC00).contains(u)) {
            high = units.pop(); // first half of a surrogate pair: wait for the second
        }
        if units.is_empty() {
            continue;
        }
        let s: String = char::decode_utf16(units).map(|r| r.unwrap_or('\u{fffd}')).collect();
        if tx.send(Ev::In(s.into_bytes())).is_err() {
            return;
        }
    }
}

// ---------------------------------------------------------------- claude in a pseudo console
pub struct Win {
    hpc: HANDLE,
    process: HANDLE,
    pid: u32,
    input: HANDLE,
    output: HANDLE,
    closed: bool,
    rx: Receiver<Ev>,
    /// Kept so the channel never reads as disconnected (which would make poll() spin).
    _tx: Sender<Ev>,
    writer: ConsoleWriter,
    rows: usize,
    cols: usize,
}

impl Win {
    pub fn spawn(cmdline: &str, rows: usize, cols: usize, writer: ConsoleWriter) -> Option<Win> {
        unsafe {
            let (mut in_r, mut in_w, mut out_r, mut out_w) = (0, 0, 0, 0);
            if CreatePipe(&mut in_r, &mut in_w, std::ptr::null(), 0) == 0
                || CreatePipe(&mut out_r, &mut out_w, std::ptr::null(), 0) == 0
            {
                return None;
            }
            let mut hpc: HANDLE = 0;
            if CreatePseudoConsole(
                COORD {
                    x: cols as i16,
                    y: rows as i16,
                },
                in_r,
                out_w,
                0,
                &mut hpc,
            ) != 0
            {
                return None;
            }
            let mut size = 0usize;
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size);
            let mut attrs = vec![0u8; size];
            let list = attrs.as_mut_ptr() as *mut c_void;
            if InitializeProcThreadAttributeList(list, 1, 0, &mut size) == 0
                || UpdateProcThreadAttribute(
                    list,
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                    hpc as *const c_void,
                    std::mem::size_of::<HANDLE>(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                ) == 0
            {
                ClosePseudoConsole(hpc);
                return None;
            }
            let mut si: STARTUPINFOEXW = std::mem::zeroed();
            si.startup_info.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            si.startup_info.flags = STARTF_USESTDHANDLES; // null std handles: use the pseudo console
            si.attribute_list = list;
            let mut pi = PROCESS_INFORMATION::default();
            let mut cmd = wide(cmdline);
            if CreateProcessW(
                std::ptr::null(),
                cmd.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT,
                std::ptr::null(),
                std::ptr::null(),
                &si,
                &mut pi,
            ) == 0
            {
                ClosePseudoConsole(hpc);
                return None;
            }
            CloseHandle(pi.thread);
            CloseHandle(in_r);
            CloseHandle(out_w);
            let (tx, rx) = channel();
            let (t1, t2) = (tx.clone(), tx.clone());
            std::thread::spawn(move || {
                pipe_reader(out_r, |d| {
                    let _ = t1.send(Ev::Out(d));
                });
                let _ = t1.send(Ev::Eof);
            });
            let process = pi.process;
            std::thread::spawn(move || {
                WaitForSingleObject(process, INFINITE);
                let _ = t2.send(Ev::Exit);
            });
            let t3 = tx.clone();
            std::thread::spawn(move || stdin_reader(t3));
            Some(Win {
                hpc,
                process,
                pid: pi.process_id,
                input: in_w,
                output: out_r,
                closed: false,
                rx,
                _tx: tx,
                writer,
                rows,
                cols,
            })
        }
    }

    /// The handles that keep the pseudo console alive, or None if they don't look right.
    fn conpty_handles(&self) -> Option<[HANDLE; 3]> {
        // what an HPCON points at (conpty.cpp in microsoft/terminal): signal pipe, reference, conhost process
        if self.hpc == 0 {
            return None;
        }
        let hs = unsafe { *(self.hpc as *const [HANDLE; 3]) };
        if hs.contains(&0) || unsafe { GetProcessId(hs[2]) } == 0 {
            return None;
        }
        let mut name = vec![0u16; 1024];
        let mut n = name.len() as u32;
        if unsafe { QueryFullProcessImageNameW(hs[2], 0, name.as_mut_ptr(), &mut n) } == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&name[..n as usize]).to_lowercase();
        let base = path.rsplit('\\').next().unwrap_or("");
        (base == "conhost.exe" || base == "openconsole.exe").then_some(hs)
    }

    /// Hand the running claude to a detached helper process, so this one can exit right away.
    fn detach_to_helper(&self, mode: &str) -> bool {
        let Some(hs) = self.conpty_handles() else { return false };
        let Ok(exe) = std::env::current_exe() else { return false };
        let handles = [self.process, self.output, self.input, hs[0], hs[1], hs[2]];
        unsafe {
            for h in handles {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
            }
            let mut size = 0usize;
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size);
            let mut attrs = vec![0u8; size];
            let list = attrs.as_mut_ptr() as *mut c_void;
            if InitializeProcThreadAttributeList(list, 1, 0, &mut size) == 0
                || UpdateProcThreadAttribute(
                    list,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                    handles.as_ptr() as *const c_void,
                    std::mem::size_of_val(&handles),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                ) == 0
            {
                return false;
            }
            let hs_arg = handles.iter().map(|h| h.to_string()).collect::<Vec<_>>().join(" ");
            let mut cmd = wide(&format!(
                "{} --claudio-reaper {mode} {hs_arg}",
                qarg(&exe.to_string_lossy())
            ));
            let mut si: STARTUPINFOEXW = std::mem::zeroed();
            si.startup_info.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            si.attribute_list = list;
            let mut pi = PROCESS_INFORMATION::default();
            let ok = CreateProcessW(
                std::ptr::null(),
                cmd.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | EXTENDED_STARTUPINFO_PRESENT,
                std::ptr::null(),
                std::ptr::null(),
                &si,
                &mut pi,
            ) != 0;
            if ok {
                CloseHandle(pi.thread);
                CloseHandle(pi.process);
            }
            ok
        }
    }
}

impl Platform for Win {
    const CONPTY: bool = true;

    fn poll(&mut self, timeout: f64) -> Vec<Ev> {
        let mut evs = Vec::new();
        match self.rx.recv_timeout(std::time::Duration::from_secs_f64(timeout)) {
            Ok(e) => evs.push(e),
            Err(RecvTimeoutError::Timeout) => return evs,
            Err(RecvTimeoutError::Disconnected) => return evs,
        }
        while let Ok(e) = self.rx.try_recv() {
            evs.push(e);
        }
        evs
    }

    fn send(&mut self, b: &[u8]) {
        pipe_write(self.input, b);
    }

    fn out(&mut self, b: &[u8]) {
        self.writer.write(b);
    }

    fn check_resize(&mut self) -> Option<(usize, usize)> {
        let (r, c) = term_size();
        if (r, c) == (self.rows, self.cols) {
            return None;
        }
        (self.rows, self.cols) = (r, c);
        unsafe {
            ResizePseudoConsole(
                self.hpc,
                COORD {
                    x: c as i16,
                    y: r as i16,
                },
            )
        };
        Some((r, c))
    }

    fn restore(&mut self) {
        console_restore();
    }

    fn pid(&self) -> u32 {
        self.pid
    }

    fn quit_early(&mut self, output_so_far: &[u8]) -> ! {
        let mode = if ready_in(output_so_far) { "quit-ready" } else { "quit" };
        if !self.detach_to_helper(mode) {
            unsafe { TerminateProcess(self.process, 1) }; // nothing to hand over to: it hasn't done anything yet
        }
        std::process::exit(0)
    }

    fn detach(&mut self) -> ! {
        if !self.detach_to_helper("drain") {
            // no helper: wait for claude here, out of sight
            let end = now() + 60.0;
            while now() < end {
                if self.poll(0.2).iter().any(|e| matches!(e, Ev::Exit)) {
                    break;
                }
            }
        }
        std::process::exit(0)
    }

    fn suspend(&mut self, _modes: &Modes) -> bool {
        false // Ctrl-Z goes to claude
    }

    fn child_exited(&mut self) {
        // shut the pseudo console down so the output pipe reaches its end
        if self.closed {
            return;
        }
        self.closed = true;
        let hpc = self.hpc;
        std::thread::spawn(move || {
            sleep(0.05);
            unsafe { ClosePseudoConsole(hpc) };
        });
    }

    fn exit_code(&mut self) -> i32 {
        let mut c = 0u32;
        if unsafe { GetExitCodeProcess(self.process, &mut c) } != 0 {
            c as i32
        } else {
            1
        }
    }
}

// ---------------------------------------------------------------- background helper
/// Runs detached after claudio has returned the shell: lets claude shut down, then closes its console.
pub fn reaper(mode: &str, hs: &[HANDLE]) -> ! {
    let &[process, output, input, signal, _reference, conhost] = hs else {
        std::process::exit(0)
    };
    let seen = Arc::new(AtomicBool::new(false));
    let s2 = seen.clone();
    std::thread::spawn(move || {
        let mut tail = Vec::new();
        pipe_reader(output, |d| {
            if !s2.load(Ordering::Relaxed) {
                tail.extend_from_slice(&d);
                if ready_in(&tail) {
                    s2.store(true, Ordering::Relaxed);
                }
                keep_tail(&mut tail, 16384);
            }
        });
    });
    unsafe {
        if mode.starts_with("quit") {
            if mode == "quit" {
                let end = now() + 25.0;
                while now() < end && !seen.load(Ordering::Relaxed) {
                    if WaitForSingleObject(process, 200) == WAIT_OBJECT_0 {
                        break;
                    }
                }
            }
            if WaitForSingleObject(process, 0) != WAIT_OBJECT_0 {
                sleep(0.2);
                for _ in 0..2 {
                    pipe_write(input, b"\x03");
                    sleep(0.35);
                }
                if WaitForSingleObject(process, 5000) != WAIT_OBJECT_0 {
                    TerminateProcess(process, 1);
                }
            }
        } else if WaitForSingleObject(process, 60000) != WAIT_OBJECT_0 {
            TerminateProcess(process, 1);
        }
        CloseHandle(signal); // tells the pseudo console to shut down
        WaitForSingleObject(conhost, 3000);
    }
    std::process::exit(0)
}

pub fn parse_handles(args: &[String]) -> Vec<HANDLE> {
    args.iter().filter_map(|a| a.parse().ok()).collect()
}

pub fn spawn_cmdline(claude: Option<&Path>, args: &[String]) -> String {
    claude_cmdline(claude, args)
}
