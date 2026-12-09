//! The trick itself, the same on every platform: a fake screen you can type into while the real
//! claude boots, the swap to the real screen, then a pass-through that notices quitting early.

use crate::common::*;
use std::collections::VecDeque;
use std::path::PathBuf;

pub enum Ev {
    /// Output from claude.
    Out(Vec<u8>),
    /// Input from the user's terminal.
    In(Vec<u8>),
    /// claude has exited.
    Exit,
    /// claude's output has ended.
    Eof,
}

/// What the session needs from the operating system.
pub trait Platform {
    /// Wait up to `timeout` seconds for events.
    fn poll(&mut self, timeout: f64) -> Vec<Ev>;
    /// Write to claude.
    fn send(&mut self, b: &[u8]);
    /// Write to the user's terminal.
    fn out(&mut self, b: &[u8]);
    /// If the terminal was resized: resize claude too and return the new (rows, cols).
    fn check_resize(&mut self) -> Option<(usize, usize)>;
    /// Put the user's terminal back the way it was.
    fn restore(&mut self);
    fn pid(&self) -> u32;
    /// The user quit before claude was on screen: leave now, shut claude down in the background.
    fn quit_early(&mut self, output_so_far: &[u8]) -> !;
    /// claude is shutting down: leave now, let it finish in the background.
    fn detach(&mut self) -> !;
    /// Ctrl-Z. Returns false if it should go to claude instead.
    fn suspend(&mut self, modes: &Modes) -> bool;
    /// claude has exited: release what keeps its output open.
    fn child_exited(&mut self);
    fn exit_code(&mut self) -> i32;
    /// ConPTY quirks: it repaints an empty main screen when claude leaves the alternate screen.
    const CONPTY: bool;
}

const CTRL_C_KEYS: [&[u8]; 4] = [b"\x03", b"\x04", b"\x1b[99;5u", b"\x1b[100;5u"];
const VERBS: [&str; 12] = [
    "Thinking",
    "Pondering",
    "Brewing",
    "Percolating",
    "Noodling",
    "Cogitating",
    "Simmering",
    "Musing",
    "Mulling",
    "Finagling",
    "Germinating",
    "Caramelizing",
];

/// The longest write claude still reads as typing: a longer one is taken as a paste, where Enter
/// only adds a line instead of sending (measured: up to ~64 bytes still send, Claude Code 2.1.340).
const TYPED_MAX: usize = 48;

/// The next write that replays what was typed on the fake screen, and how long to wait after it.
/// Everything goes in one write where possible. An Enter rides along only while the write stays
/// short enough to read as typing; otherwise it follows on its own after a pause. A lone Esc goes
/// last, so it can't merge with the next key into an Alt or arrow sequence.
fn next_replay(items: &mut VecDeque<(Kind, Vec<u8>)>) -> (Vec<u8>, f64) {
    let mut out: Vec<u8> = Vec::new();
    let mut entered = false;
    while let Some((kind, raw)) = items.front() {
        let short = out.len() + raw.len() <= TYPED_MAX;
        if *kind == Kind::Enter {
            if !short && !out.is_empty() {
                return (out, if entered { 0.15 } else { 0.09 });
            }
            entered = true;
        } else if entered && !short {
            break; // the Enter already in this write must not turn into a paste
        }
        let esc = raw.as_slice() == b"\x1b";
        out.extend_from_slice(raw);
        items.pop_front();
        if esc {
            return (out, 0.1);
        }
    }
    (out, if entered { 0.15 } else { 0.03 })
}

pub struct Session<'a, P: Platform> {
    p: &'a mut P,
    ctx: &'a Ctx,
    home: PathBuf,
    rows0: usize,
    cols0: usize,
}

/// The fake screen and its little line editor.
struct Fake {
    rows: usize,
    cols: usize,
    frame: Vec<u8>,
    meta: Meta,
    chars: Vec<char>,
    cur: usize,
    submits: Vec<String>,
    probe: bool,
    items: VecDeque<(Kind, Vec<u8>)>,
    last_ctrl_c: f64,
    spin_i: usize,
    verb: &'static str,
}

impl<'a, P: Platform> Session<'a, P> {
    pub fn new(p: &'a mut P, ctx: &'a Ctx, home: PathBuf, rows: usize, cols: usize) -> Self {
        Session {
            p,
            ctx,
            home,
            rows0: rows,
            cols0: cols,
        }
    }

    // ------------------------------------------------------------ fake screen drawing
    fn draw_input(&mut self, f: &Fake) {
        let [r, c] = f.meta.caret;
        let avail = (f.cols as i64 - c - 1).max(1);
        if f.chars.is_empty() {
            let s = if !f.submits.is_empty() {
                format!("{}\x1b[K", cup(r, c))
            } else {
                format!(
                    "{}\x1b[K\x1b[2m{}\x1b[22m{}",
                    cup(r, c),
                    take_chars(&f.meta.placeholder, avail as usize),
                    cup(r, c)
                )
            };
            self.p.out(s.as_bytes());
            return;
        }
        let disp = |cs: &[char]| -> String {
            cs.iter()
                .map(|ch| {
                    if *ch == '\n' {
                        "⏎ ".to_string()
                    } else {
                        ch.to_string()
                    }
                })
                .collect()
        };
        let mut before = disp(&f.chars[..f.cur]);
        let after = disp(&f.chars[f.cur..]);
        while swidth(&before) as i64 > avail - 1 && !before.is_empty() {
            before = skip_chars(&before, 1).to_string();
        }
        let mut vis_after = String::new();
        let bw = swidth(&before);
        for ch in after.chars() {
            if (bw + swidth(&vis_after) + cw(ch)) as i64 > avail {
                break;
            }
            vis_after.push(ch);
        }
        let s = format!("{}\x1b[K{before}{vis_after}{}", cup(r, c), cup(r, c + bw as i64));
        self.p.out(s.as_bytes());
    }

    fn draw_submits(&mut self, f: &Fake) {
        let cols = f.cols as i64;
        let mut r = (f.meta.header_bottom + 2).max(6);
        let mut out = String::new();
        let step = (cols - 2).max(1) as usize;
        for msg in &f.submits {
            let mut first = true;
            for ln in msg.split('\n') {
                let lc: Vec<char> = ln.chars().collect();
                let segs: Vec<String> = if lc.is_empty() {
                    vec![String::new()]
                } else {
                    lc.chunks(step).map(|s| s.iter().collect()).collect()
                };
                for sg in segs {
                    let pre = if first { format!("{GREY}❯ ") } else { "  ".to_string() };
                    first = false;
                    let pad = (cols - 2 - swidth(&sg) as i64).max(0) as usize;
                    out += &format!(
                        "{}\x1b[48;2;55;55;55m{pre}\x1b[38;2;255;255;255m{sg}{}{RST}",
                        cup(r, 0),
                        " ".repeat(pad)
                    );
                    r += 1;
                }
            }
            r += 1;
        }
        if let (Some(fr), Some(fc)) = (f.meta.footer_row, f.meta.footer_ins_col) {
            out += &format!(
                "{}{GREY} · esc to interrupt{}{RST}\x1b[K",
                cup(fr, fc),
                f.meta.footer_tail
            );
        }
        self.p.out(out.as_bytes());
    }

    fn draw_spinner(&mut self, f: &mut Fake) {
        if f.submits.is_empty() {
            return;
        }
        let g = "·✢✳✶✻✽✻✶✳✢".chars().nth(f.spin_i % 10).unwrap_or('·');
        f.spin_i += 1;
        let r = f.meta.spinner_row.unwrap_or(f.meta.caret[0] - 4);
        let s = format!("\x1b[?25l{}{ORANGE}{g}\x1b[3G{}…{RST}\x1b[K", cup(r, 0), f.verb);
        self.p.out(s.as_bytes());
        self.draw_input(f);
        self.p.out(b"\x1b[?25h");
    }

    fn redraw_all(&mut self, f: &mut Fake) {
        let (frame, meta) = load_frame(self.ctx, f.rows, f.cols);
        f.frame = frame;
        f.meta = meta;
        self.p.out(&[b"\x1b[2J".as_slice(), &f.frame].concat());
        if !f.submits.is_empty() {
            self.draw_submits(f);
            self.draw_spinner(f);
        }
        self.draw_input(f);
    }

    // ------------------------------------------------------------ fake screen input
    /// Returns true if the user quit (double Ctrl-C / Ctrl-D on an empty prompt).
    fn handle_token(&mut self, f: &mut Fake, kind: Kind, raw: Vec<u8>) -> bool {
        match kind {
            Kind::Resp => {
                self.p.send(&raw);
                return false;
            }
            Kind::Drop => return false,
            _ => {}
        }
        if kind == Kind::Key && (raw == b"\x03" || raw == b"\x04") && f.chars.is_empty() {
            let t = now();
            if t - f.last_ctrl_c < 1.5 {
                return true;
            }
            f.last_ctrl_c = t;
            return false;
        }
        if kind == Kind::Key && raw == b"\x1a" {
            return false;
        }
        f.items.push_back((kind, raw.clone()));
        match kind {
            Kind::Text => {
                let s = String::from_utf8_lossy(&raw).into_owned();
                for (k, ch) in s.chars().enumerate() {
                    f.chars.insert(f.cur + k, ch);
                }
                f.cur += 1;
            }
            Kind::Paste => {
                let body = &raw[6..raw.len() - 6];
                let t = String::from_utf8_lossy(body).replace("\r\n", "\n").replace('\r', "\n");
                let n = t.chars().count();
                for (k, ch) in t.chars().enumerate() {
                    f.chars.insert(f.cur + k, ch);
                }
                f.cur += n;
            }
            Kind::Newline => {
                f.chars.insert(f.cur, '\n');
                f.cur += 1;
            }
            Kind::Enter => {
                if f.cur > 0 && f.chars[f.cur - 1] == '\\' {
                    f.chars[f.cur - 1] = '\n';
                } else {
                    let text: String = f.chars.iter().collect();
                    f.chars.clear();
                    f.cur = 0;
                    if !text.trim().is_empty() {
                        f.probe = true;
                        if !text.trim_start().starts_with(['/', '!', '#']) {
                            f.submits.push(text);
                            self.draw_submits(f);
                            self.draw_spinner(f);
                        }
                    }
                }
            }
            Kind::Key => {
                let r = raw.as_slice();
                let n = f.chars.len();
                match r {
                    b"\x7f" | b"\x08" if f.cur > 0 => {
                        f.chars.remove(f.cur - 1);
                        f.cur -= 1;
                    }
                    b"\x03" => {
                        f.chars.clear();
                        f.cur = 0;
                    }
                    b"\x15" => {
                        f.chars.drain(..f.cur);
                        f.cur = 0;
                    }
                    b"\x0b" => f.chars.truncate(f.cur),
                    b"\x17" | b"\x1b\x7f" => {
                        let mut k = f.cur;
                        while k > 0 && f.chars[k - 1] == ' ' {
                            k -= 1;
                        }
                        while k > 0 && f.chars[k - 1] != ' ' {
                            k -= 1;
                        }
                        f.chars.drain(k..f.cur);
                        f.cur = k;
                    }
                    b"\x01" | b"\x1b[H" | b"\x1b[1~" | b"\x1bOH" => f.cur = 0,
                    b"\x05" | b"\x1b[F" | b"\x1b[4~" | b"\x1bOF" => f.cur = n,
                    b"\x1b[D" | b"\x1bOD" | b"\x02" => f.cur = f.cur.saturating_sub(1),
                    b"\x1b[C" | b"\x1bOC" | b"\x06" => f.cur = (f.cur + 1).min(n),
                    b"\x1b[3~" | b"\x04" if f.cur < n => {
                        f.chars.remove(f.cur);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        self.draw_input(f);
        false
    }

    // ------------------------------------------------------------ main loop
    pub fn run(mut self, frame: Vec<u8>, meta: Meta) -> ! {
        let t0 = now();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let mut f = Fake {
            rows: self.rows0,
            cols: self.cols0,
            frame,
            meta,
            chars: vec![],
            cur: 0,
            submits: vec![],
            probe: false,
            items: VecDeque::new(),
            last_ctrl_c: NEVER,
            spin_i: 0,
            verb: VERBS[nanos as usize % VERBS.len()],
        };
        let mut buf: Vec<u8> = Vec::new(); // claude output not shown yet
        let mut snapshot: Option<Vec<u8>> = None;
        let mut ready = false;
        let mut last_out = t0;
        let mut saw_query = false;
        let mut next_send = 0.0;
        let mut inject_started = 0.0;
        let mut pend: Vec<u8> = Vec::new();
        let mut pend_t = 0.0;
        let mut spin_next = 0.0;
        let mut dead = false;
        let mut exited_t: Option<f64> = None;
        let mut wait_marker_after_switch = false;
        let mut out_since_inject: Vec<u8> = Vec::new();
        let mut after_enter: Vec<u8> = Vec::new();
        let mut after_enter_t: Option<f64> = None;
        let auto_trust = auto_trust();
        let mut trust_keys = 0; // keys sent to the trust dialog
        let mut trust_t = NEVER; // when the last one was sent
        let mut trusted_at: Option<usize> = None; // where in `buf` claude's output after "Yes" starts

        let flushed = loop {
            let evs = self.p.poll(0.05);
            let t = now();
            if let Some((r, c)) = self.p.check_resize() {
                f.rows = r;
                f.cols = c;
                self.redraw_all(&mut f);
            }
            for ev in evs {
                match ev {
                    Ev::Out(d) => {
                        let d = strip_w32in(d);
                        buf.extend_from_slice(&d);
                        last_out = t;
                        if ready {
                            out_since_inject.extend_from_slice(&d);
                            after_enter.extend_from_slice(&d);
                        }
                        // forward terminal queries right away, so claude gets real answers
                        let (qs, da) = take_queries(&mut buf);
                        if !qs.is_empty() {
                            saw_query |= da;
                            self.p.out(&qs);
                        }
                    }
                    Ev::In(d) => {
                        pend.extend_from_slice(&d);
                        let (toks, rest) = tokenize(&pend);
                        pend = rest;
                        pend_t = t;
                        for (kind, raw) in toks {
                            if self.handle_token(&mut f, kind, raw) {
                                self.p.out(b"\x1b[?2004l\x1b[?1004l\x1b[?1049l\x1b[?25h");
                                self.p.restore();
                                self.p.quit_early(&buf);
                            }
                        }
                    }
                    Ev::Exit => {
                        exited_t.get_or_insert(t);
                        self.p.child_exited();
                    }
                    Ev::Eof => dead = true,
                }
            }
            if dead || exited_t.is_some_and(|e| t - e > 1.5) {
                break self.flush_to_real(&mut buf);
            }
            if !pend.is_empty() && t - pend_t > 0.06 {
                if pend == b"\x1b" && self.handle_token(&mut f, Kind::Key, b"\x1b".to_vec()) {
                    unreachable!();
                }
                pend.clear();
            }
            if !f.submits.is_empty() && t >= spin_next {
                self.draw_spinner(&mut f);
                spin_next = t + 0.12;
            }

            if !ready {
                // a new folder: answer "Yes, I trust this folder" behind the fake screen
                if auto_trust && trusted_at.is_none() && trust_keys < 4 && t - last_out > 0.15 && t - trust_t > 0.3 {
                    if let Some(yes) = trust_dialog(&buf) {
                        if yes {
                            self.p.send(b"\r");
                            trusted_at = Some(buf.len());
                            saw_query = false; // the dialog's queries say nothing about the prompt being drawn
                        } else {
                            self.p.send(b"\x1b[B"); // Down, towards "Yes"
                        }
                        trust_keys += 1;
                        trust_t = t;
                    }
                }
                // the dialog was drawn inline and is gone once claude enters fullscreen: keep only its modes
                if let Some(k) = trusted_at.and_then(|from| find_from(&buf, ALT_ON, from)) {
                    let pre = kept_sequences(&buf[..k]);
                    buf.splice(..k, pre);
                    trusted_at = Some(usize::MAX);
                }
                if ready_in(&buf) && (saw_query || t - last_out > 0.05) {
                    ready = true;
                    snapshot = Some(buf.clone());
                    inject_started = t;
                    next_send = t;
                } else if (contains(&buf, ALT_ON) && buf.len() > 300) || buf.len() > 600 {
                    // something other than the prompt (login, error, a dialog...): show it now
                    if t - last_out > 0.8 && t - t0 > 1.2 && t - trust_t > 3.0 {
                        wait_marker_after_switch = !f.items.is_empty();
                        break self.flush_to_real(&mut buf);
                    }
                }
                if t - t0 > 25.0 {
                    wait_marker_after_switch = !f.items.is_empty();
                    break self.flush_to_real(&mut buf);
                }
                continue;
            }

            // ready: replay what was typed, then swap once claude has rendered it
            if !f.items.is_empty() {
                if t >= next_send {
                    let enters = |v: &VecDeque<(Kind, Vec<u8>)>| v.iter().filter(|x| x.0 == Kind::Enter).count();
                    let before = enters(&f.items);
                    let (raw, gap) = next_replay(&mut f.items);
                    self.p.send(&raw);
                    if enters(&f.items) < before {
                        after_enter.clear();
                        after_enter_t = Some(t);
                    }
                    next_send = t + gap;
                }
                if !f.items.is_empty() {
                    continue;
                }
            }
            if !f.probe && f.chars.is_empty() && f.submits.is_empty() {
                break self.flush_to_real(&mut buf);
            }
            let (seen, limit) = if !f.submits.is_empty() {
                // a message was sent in the fake: swap once the real one shows it is working on it
                (contains(&plain(&after_enter), b"to interrupt"), 3.0)
            } else if f.probe {
                // slash or bash command: wait for claude to react to the Enter
                (
                    after_enter_t.is_some() && !after_enter.is_empty() && t - last_out > 0.15,
                    2.0,
                )
            } else {
                let typed: String = f.chars.iter().collect();
                let seen = match last_word(&typed) {
                    None => t - next_send > 0.25,
                    Some(w) => contains(&out_since_inject, w.as_bytes()),
                };
                (seen, 1.5)
            };
            if (seen && t - last_out > 0.06) || t - inject_started > limit {
                break self.flush_to_real(&mut buf);
            }
        };

        // terminal modes now in effect: the fake screen's, then whatever the real output switched
        let mut modes = Modes::default();
        for m in ["1049", "2004", "1004"] {
            modes.set(m, true);
        }
        modes.apply(&flushed);
        if dead || exited_t.is_some() {
            self.finish(modes, None, true, None, dead);
        }
        let pending = if wait_marker_after_switch {
            f.items
        } else {
            VecDeque::new()
        };
        self.proxy(modes, snapshot, pending, f.last_ctrl_c)
    }

    /// Swap the real screen in. Returns what was written.
    fn flush_to_real(&mut self, buf: &mut Vec<u8>) -> Vec<u8> {
        let data = std::mem::take(buf);
        if contains(&data, ALT_ON) {
            self.p.out(&replace_first(&data, ALT_ON, b"")); // we are already on the alternate screen
            data
        } else {
            // drawn inline on the main screen (classic renderer, trust dialog...)
            let d = [ALT_OFF, &data].concat();
            self.p.out(&d);
            d
        }
    }

    /// Transparent pass-through once the real claude is on screen.
    /// `fake_ctrl_c`: when the fake screen last swallowed a Ctrl-C (the first half of a double press).
    fn proxy(
        mut self,
        mut modes: Modes,
        snapshot: Option<Vec<u8>>,
        mut pending: VecDeque<(Kind, Vec<u8>)>,
        mut fake_ctrl_c: f64,
    ) -> ! {
        let mut recent_out: Vec<u8> = Vec::new(); // to see "Press Ctrl-C again to exit"
        let mut line: Vec<char> = Vec::new(); // what is typed on the prompt line (to spot /exit)
        let mut quit_t: Option<f64> = None; // when the user did something that quits claude
        let mut ctrl_t = NEVER;
        let mut saved = snapshot.is_none();
        let mut pend_go = false;
        let mut next_send = 0.0;
        let mut last_io = now();
        let mut held: Option<Vec<u8>> = None; // output held back after claude left the alternate screen
        let mut held_t = 0.0;

        loop {
            let to = if !pending.is_empty() {
                0.03
            } else if held.is_some() {
                0.1
            } else if !saved {
                0.3
            } else {
                0.25
            };
            let evs = self.p.poll(to);
            let mut t = now();
            self.p.check_resize();
            for ev in evs {
                match ev {
                    Ev::Out(d) => {
                        let d = strip_w32in(d);
                        modes.apply(&d);
                        last_io = t;
                        recent_out.extend_from_slice(&d);
                        keep_tail(&mut recent_out, 4096);
                        if quit_t.is_some_and(|q| t - q < 2.0)
                            && (contains(&d, ALT_OFF) || contains(&d, b"\x1b[?2004l"))
                        {
                            let j = find(&d, ALT_OFF).map(|j| j + ALT_OFF.len()).unwrap_or(d.len());
                            self.p.out(&d[..j]);
                            self.fast_exit(snapshot.as_deref(), saved);
                        }
                        match held.as_mut() {
                            Some(h) => h.extend_from_slice(&d),
                            None => match find(&d, ALT_OFF).filter(|_| P::CONPTY) {
                                Some(j) => {
                                    // claude left fullscreen: what ConPTY paints next lands on the user's shell screen
                                    let j = j + ALT_OFF.len();
                                    self.p.out(&d[..j]);
                                    held = Some(d[j..].to_vec());
                                    held_t = t;
                                }
                                None => self.p.out(&d),
                            },
                        }
                        if !pending.is_empty() && ready_in(&d) {
                            pend_go = true; // marker seen: start the replay
                        }
                    }
                    Ev::In(d) => {
                        if d == b"\x1a" && self.p.suspend(&modes) {
                            continue;
                        }
                        self.p.send(&d);
                        // notice quitting: 2nd Ctrl-C / Ctrl-D, or /exit, /quit (also autocompleted from a prefix)
                        if CTRL_C_KEYS.contains(&d.as_slice()) {
                            if t - fake_ctrl_c < 1.5 {
                                // the first press went to the fake screen, so claude has seen only one: press again
                                fake_ctrl_c = NEVER;
                                sleep(0.3);
                                self.p.send(&d);
                                t = now();
                                quit_t = Some(t);
                            } else if quit_hint_in(&recent_out) || t - ctrl_t < 1.0 {
                                // a fast double press can beat claude's "again to exit" hint to the screen
                                quit_t = Some(t);
                            }
                            ctrl_t = t;
                            line.clear();
                        } else if d == b"\r" {
                            let cmd: String = line.iter().collect();
                            let cmd = cmd.trim();
                            if cmd.chars().count() >= 3 && ("/exit".starts_with(cmd) || "/quit".starts_with(cmd)) {
                                quit_t = Some(t);
                            }
                            line.clear();
                        } else if d.first() != Some(&0x1b) {
                            for ch in String::from_utf8_lossy(&d).chars() {
                                match ch {
                                    '\x7f' | '\x08' => {
                                        line.pop();
                                    }
                                    '\x15' | '\x03' | '\r' | '\n' => line.clear(),
                                    '\u{fffd}' => {}
                                    c if c >= ' ' => line.push(c),
                                    _ => {}
                                }
                            }
                        }
                        last_io = t;
                    }
                    Ev::Exit => self.finish(modes, held, saved, snapshot, false),
                    Ev::Eof => self.finish(modes, held, saved, snapshot, true),
                }
            }
            if let Some(h) = &held {
                if t - held_t > 0.6 {
                    if contains(h, ALT_ON) || !is_blank(h) {
                        let h = held.take().unwrap();
                        self.p.out(&h); // still running and drawing (an external editor, say): show it
                    } else {
                        let k = kept_sequences(h);
                        self.p.out(&k);
                        held = Some(Vec::new());
                    }
                }
            }
            if pend_go && t >= next_send && !pending.is_empty() {
                let (raw, gap) = next_replay(&mut pending);
                self.p.send(&raw);
                next_send = t + gap;
            }
            if !saved && t - last_io > 0.3 {
                saved = true;
                save_cache(self.ctx, snapshot.as_deref(), self.rows0, self.cols0);
            }
        }
    }

    /// claude has started shutting down: hand the shell back now, let it finish in the background.
    fn fast_exit(&mut self, snapshot: Option<&[u8]>, saved: bool) -> ! {
        self.p.out(&[RESET_MODES, b"\x1b]0;\x07"].concat());
        let hint = resume_hint(&self.home, self.p.pid());
        self.p.out(&hint);
        self.p.restore();
        if !saved {
            save_cache(self.ctx, snapshot, self.rows0, self.cols0);
        }
        self.p.detach()
    }

    /// claude has exited: show its last output, put the terminal back and leave with its exit code.
    fn finish(
        &mut self,
        mut modes: Modes,
        mut held: Option<Vec<u8>>,
        saved: bool,
        snapshot: Option<Vec<u8>>,
        mut eof: bool,
    ) -> ! {
        self.p.child_exited();
        let end = now() + 1.5;
        while !eof && now() < end {
            for ev in self.p.poll(0.1) {
                match ev {
                    Ev::Eof => eof = true,
                    Ev::Out(d) if held.is_none() => {
                        let mut d = strip_w32in(d);
                        if P::CONPTY {
                            if let Some(j) = find(&d, ALT_OFF) {
                                d.truncate(j + ALT_OFF.len());
                                held = Some(Vec::new());
                            }
                        }
                        self.p.out(&d);
                        modes.apply(&d);
                    }
                    _ => {}
                }
            }
        }
        let off = modes.off_seq();
        self.p.out(&off);
        if held.is_some() {
            // we swallowed claude's own hint (ConPTY would draw it at the top of the screen)
            let hint = resume_hint(&self.home, self.p.pid());
            self.p.out(&hint);
        }
        self.p.out(b"\x1b[?25h");
        self.p.restore();
        if !saved {
            save_cache(self.ctx, snapshot.as_deref(), self.rows0, self.cols0);
        }
        let code = self.p.exit_code();
        std::process::exit(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(s: &[u8]) -> VecDeque<(Kind, Vec<u8>)> {
        tokenize(s).0.into_iter().collect()
    }

    #[test]
    fn replay_in_one_write() {
        // typing, editing keys and a short Enter: all at once
        let mut q = items(b"hello wor\x7f\x7f\x7fxyz\x1b[DQ\r");
        assert_eq!(
            next_replay(&mut q),
            (b"hello wor\x7f\x7f\x7fxyz\x1b[DQ\r".to_vec(), 0.15)
        );
        assert!(q.is_empty());
        // two short messages still fit
        let mut q = items(b"/a\r/b\r");
        assert_eq!(next_replay(&mut q).0, b"/a\r/b\r");
        // a long message: the Enter follows on its own after a pause
        let long = [b"x".repeat(60), b"\r".to_vec()].concat();
        let mut q = items(&long);
        assert_eq!(next_replay(&mut q), (b"x".repeat(60), 0.09));
        assert_eq!(next_replay(&mut q), (b"\r".to_vec(), 0.15));
        // after a short Enter the write only grows while it still reads as typing
        let mut q = items(&[b"hi\r".to_vec(), b"y".repeat(60)].concat());
        assert_eq!(
            next_replay(&mut q),
            ([b"hi\r".to_vec(), b"y".repeat(45)].concat(), 0.15)
        );
        assert_eq!(next_replay(&mut q).0, b"y".repeat(15));
        // a lone Esc ends the write
        let mut q: VecDeque<_> = [
            (Kind::Text, b"a".to_vec()),
            (Kind::Key, b"\x1b".to_vec()),
            (Kind::Text, b"[".to_vec()),
        ]
        .into_iter()
        .collect();
        assert_eq!(next_replay(&mut q), (b"a\x1b".to_vec(), 0.1));
        assert_eq!(next_replay(&mut q).0, b"[");
    }
}
