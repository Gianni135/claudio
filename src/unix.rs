//! macOS / Linux: claude runs in a pseudo-terminal.

use crate::common::*;
use crate::session::{Ev, Platform};
use std::ffi::CString;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static WINCH: AtomicBool = AtomicBool::new(false);

extern "C" fn on_winch(_: libc::c_int) {
    WINCH.store(true, Ordering::Relaxed);
}

fn claude_path() -> String {
    std::env::var("CLAUDIO_CLAUDE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "claude".into())
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()))
}

pub fn is_tty() -> bool {
    unsafe { libc::isatty(0) == 1 && libc::isatty(1) == 1 }
}

/// Run plain claude in place of this process.
pub fn passthrough(args: &[String]) -> ! {
    let e = std::process::Command::new(claude_path()).args(args).exec();
    eprintln!("claudio: cannot run claude: {e}");
    std::process::exit(127)
}

pub fn term_size() -> (usize, usize) {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(1, libc::TIOCGWINSZ as _, &mut ws) } == 0 && ws.ws_col > 0 && ws.ws_row > 0 {
        (ws.ws_row as usize, ws.ws_col as usize)
    } else {
        (24, 80)
    }
}

pub fn cwd_disp(cwd: &str, home: &str) -> String {
    if cwd != home && cwd.starts_with(&format!("{home}/")) {
        format!("~{}", &cwd[home.len()..])
    } else {
        cwd.to_string()
    }
}

pub fn default_header(cwd: &str) -> Vec<String> {
    let version = std::fs::read_link(home().join(".local/bin/claude"))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    vec![
        String::new(),
        format!("▗ ▗   ▖ ▖  Claude Code v{version}"),
        String::new(),
        format!(" ▘▘   ▝▝   {cwd}"),
    ]
}

fn write_all(fd: i32, mut b: &[u8]) -> bool {
    while !b.is_empty() {
        let n = unsafe { libc::write(fd, b.as_ptr() as *const _, b.len()) };
        if n < 0 {
            let e = std::io::Error::last_os_error().raw_os_error();
            if e == Some(libc::EINTR) {
                continue;
            }
            if e == Some(libc::EAGAIN) {
                let mut p = libc::pollfd {
                    fd,
                    events: libc::POLLOUT,
                    revents: 0,
                };
                unsafe { libc::poll(&mut p, 1, 50) };
                continue;
            }
            return false;
        }
        b = &b[n as usize..];
    }
    true
}

fn read_fd(fd: i32, buf: &mut [u8]) -> isize {
    loop {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut _, buf.len()) };
        if n < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return n;
    }
}

fn set_winsize(fd: i32, rows: usize, cols: usize) {
    let ws = libc::winsize {
        ws_row: rows as u16,
        ws_col: cols as u16,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    unsafe { libc::ioctl(fd, libc::TIOCSWINSZ as _, &ws) };
}

fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Become a detached background process: own session, no terminal.
fn daemonize() {
    unsafe {
        libc::setsid();
        let nul = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
        if nul >= 0 {
            for fd in 0..3 {
                libc::dup2(nul, fd);
            }
        }
    }
}

pub struct Unix {
    master: i32,
    pid: i32,
    old: libc::termios,
    rows: usize,
    cols: usize,
    status: Option<i32>,
    eof: bool,
    stdin_open: bool,
}

impl Unix {
    /// Switch the terminal to raw mode. Returns the mode to restore.
    pub fn raw_mode() -> libc::termios {
        unsafe {
            let mut old: libc::termios = std::mem::zeroed();
            libc::tcgetattr(0, &mut old);
            let mut raw = old;
            libc::cfmakeraw(&mut raw);
            libc::tcsetattr(0, libc::TCSANOW, &raw); // TCSANOW keeps anything typed before we started
            old
        }
    }

    pub fn write_term(b: &[u8]) {
        write_all(1, b);
    }

    /// Start claude in a hidden pseudo-terminal.
    pub fn spawn(args: &[String], old: libc::termios, rows: usize, cols: usize) -> Option<Unix> {
        let prog = CString::new(claude_path()).ok()?;
        let mut argv: Vec<CString> = vec![CString::new("claude").ok()?];
        for a in args {
            argv.push(CString::new(a.as_str()).ok()?);
        }
        let mut argp: Vec<*const libc::c_char> = argv.iter().map(|a| a.as_ptr()).collect();
        argp.push(std::ptr::null());
        let msg = b"claudio: cannot run claude\r\n";
        unsafe {
            let (mut master, mut slave) = (0, 0);
            let mut t = old;
            let mut ws = libc::winsize {
                ws_row: rows as u16,
                ws_col: cols as u16,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            if libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                &mut t as *mut _,
                &mut ws as *mut _,
            ) != 0
            {
                return None;
            }
            let pid = libc::fork();
            if pid < 0 {
                return None;
            }
            if pid == 0 {
                libc::setsid();
                libc::ioctl(slave, libc::TIOCSCTTY as _, 0);
                for fd in 0..3 {
                    libc::dup2(slave, fd);
                }
                libc::close(slave);
                libc::close(master);
                libc::execvp(prog.as_ptr(), argp.as_ptr());
                libc::write(2, msg.as_ptr() as *const _, msg.len());
                libc::_exit(127);
            }
            libc::close(slave);
            libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC);
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_winch as extern "C" fn(libc::c_int) as usize;
            libc::sigemptyset(&mut sa.sa_mask);
            sa.sa_flags = 0; // no SA_RESTART: a resize wakes up poll()
            libc::sigaction(libc::SIGWINCH, &sa, std::ptr::null_mut());
            Some(Unix {
                master,
                pid,
                old,
                rows,
                cols,
                status: None,
                eof: false,
                stdin_open: true,
            })
        }
    }

    fn reap(&mut self, block: bool) -> bool {
        if self.status.is_some() {
            return true;
        }
        let mut st = 0;
        let r = unsafe { libc::waitpid(self.pid, &mut st, if block { 0 } else { libc::WNOHANG }) };
        if r == self.pid {
            let code = if libc::WIFEXITED(st) {
                libc::WEXITSTATUS(st)
            } else if libc::WIFSIGNALED(st) {
                128 + libc::WTERMSIG(st)
            } else {
                1
            };
            self.status = Some(code);
            return true;
        }
        if r < 0 {
            self.status = Some(1);
            return true;
        }
        false
    }
}

impl Platform for Unix {
    const CONPTY: bool = false;

    fn poll(&mut self, timeout: f64) -> Vec<Ev> {
        let mut evs = Vec::new();
        let mut fds = Vec::with_capacity(2);
        if self.stdin_open {
            fds.push(libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            });
        }
        if !self.eof {
            fds.push(libc::pollfd {
                fd: self.master,
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let ms = (timeout * 1000.0).ceil() as i32;
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
        let mut buf = vec![0u8; 65536];
        if n > 0 {
            for p in &fds {
                if p.revents == 0 {
                    continue;
                }
                let r = read_fd(p.fd, &mut buf);
                if p.fd == self.master {
                    if r > 0 {
                        evs.push(Ev::Out(buf[..r as usize].to_vec()));
                    } else {
                        // EOF, or EIO once claude's side of the pty is closed
                        self.eof = true;
                        evs.push(Ev::Eof);
                    }
                } else if r > 0 {
                    evs.push(Ev::In(buf[..r as usize].to_vec()));
                } else {
                    self.stdin_open = false; // the terminal is gone
                }
            }
        }
        if self.status.is_none() && self.reap(false) {
            evs.push(Ev::Exit);
        }
        evs
    }

    fn send(&mut self, b: &[u8]) {
        write_all(self.master, b);
    }

    fn out(&mut self, b: &[u8]) {
        write_all(1, b);
    }

    fn check_resize(&mut self) -> Option<(usize, usize)> {
        if !WINCH.swap(false, Ordering::Relaxed) {
            return None;
        }
        let (r, c) = term_size();
        if (r, c) == (self.rows, self.cols) {
            return None;
        }
        (self.rows, self.cols) = (r, c);
        set_winsize(self.master, r, c);
        Some((r, c))
    }

    fn restore(&mut self) {
        unsafe { libc::tcsetattr(0, libc::TCSADRAIN, &self.old) };
    }

    fn pid(&self) -> u32 {
        self.pid as u32
    }

    fn quit_early(&mut self, output_so_far: &[u8]) -> ! {
        unsafe {
            if libc::fork() == 0 {
                // in the background: wait until claude can take a Ctrl-C, then shut it down cleanly
                daemonize();
                let mut seen = output_so_far.to_vec();
                let mut buf = vec![0u8; 65536];
                let end = now() + 25.0;
                while now() < end && !ready_in(&seen) {
                    let mut p = libc::pollfd {
                        fd: self.master,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    if libc::poll(&mut p, 1, 200) > 0 {
                        let n = read_fd(self.master, &mut buf);
                        if n <= 0 {
                            libc::_exit(0);
                        }
                        seen.extend_from_slice(&buf[..n as usize]);
                        keep_tail(&mut seen, 16384);
                    }
                }
                sleep(0.2);
                for _ in 0..2 {
                    write_all(self.master, b"\x03");
                    sleep(0.35);
                }
                let end = now() + 5.0;
                while now() < end && alive(self.pid) {
                    let mut p = libc::pollfd {
                        fd: self.master,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    if libc::poll(&mut p, 1, 200) > 0 && read_fd(self.master, &mut buf) <= 0 {
                        libc::_exit(0);
                    }
                }
                if alive(self.pid) {
                    libc::kill(self.pid, libc::SIGTERM);
                }
                libc::_exit(0);
            }
            libc::_exit(0)
        }
    }

    fn detach(&mut self) -> ! {
        unsafe {
            if libc::fork() == 0 {
                // in the background: keep reading claude's output until it is done
                daemonize();
                let mut buf = vec![0u8; 65536];
                let end = now() + 60.0;
                while now() < end {
                    let mut p = libc::pollfd {
                        fd: self.master,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    let r = libc::poll(&mut p, 1, 1000);
                    if r > 0 {
                        if read_fd(self.master, &mut buf) <= 0 {
                            libc::_exit(0);
                        }
                    } else if !alive(self.pid) {
                        libc::_exit(0);
                    }
                }
                libc::kill(self.pid, libc::SIGTERM);
                libc::_exit(0);
            }
            libc::_exit(0)
        }
    }

    fn suspend(&mut self, modes: &Modes) -> bool {
        unsafe {
            libc::kill(self.pid, libc::SIGSTOP);
            write_all(1, &[modes.off_seq().as_slice(), b"\x1b[?25h"].concat());
            self.restore();
            libc::kill(libc::getpid(), libc::SIGSTOP);
            // resumed (fg)
            let mut raw = self.old;
            libc::cfmakeraw(&mut raw);
            libc::tcsetattr(0, libc::TCSANOW, &raw);
            write_all(1, &modes.on_seq());
            libc::kill(self.pid, libc::SIGCONT);
        }
        // nudge claude into a full redraw
        let (r, c) = term_size();
        (self.rows, self.cols) = (r, c);
        set_winsize(self.master, r, c.saturating_sub(1).max(1));
        sleep(0.05);
        set_winsize(self.master, r, c);
        true
    }

    fn child_exited(&mut self) {}

    fn exit_code(&mut self) -> i32 {
        self.reap(true);
        self.status.unwrap_or(1)
    }
}
