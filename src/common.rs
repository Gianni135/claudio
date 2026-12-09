//! Platform-independent pieces: byte helpers, terminal sequences, the input tokenizer,
//! a tiny VT emulator (to analyse a real first frame) and the frame cache.

use regex::bytes::Regex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Instant;

// ---------------------------------------------------------------- time
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Seconds since the program started.
pub fn now() -> f64 {
    START.elapsed().as_secs_f64()
}

/// A timestamp that is always long ago.
pub const NEVER: f64 = -1e9;

pub fn sleep(sec: f64) {
    std::thread::sleep(std::time::Duration::from_secs_f64(sec));
}

// ---------------------------------------------------------------- bytes
pub fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    h.windows(n.len()).position(|w| w == n)
}

pub fn find_from(h: &[u8], n: &[u8], from: usize) -> Option<usize> {
    if from > h.len() {
        return None;
    }
    find(&h[from..], n).map(|k| k + from)
}

pub fn contains(h: &[u8], n: &[u8]) -> bool {
    find(h, n).is_some()
}

pub fn replace_all(h: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    if from.is_empty() {
        return h.to_vec();
    }
    let mut out = Vec::with_capacity(h.len());
    let mut i = 0;
    while let Some(k) = find_from(h, from, i) {
        out.extend_from_slice(&h[i..k]);
        out.extend_from_slice(to);
        i = k + from.len();
    }
    out.extend_from_slice(&h[i..]);
    out
}

pub fn replace_first(h: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    match find(h, from) {
        Some(k) => [&h[..k], to, &h[k + from.len()..]].concat(),
        None => h.to_vec(),
    }
}

/// Keep only the last `n` bytes.
pub fn keep_tail(v: &mut Vec<u8>, n: usize) {
    if v.len() > n {
        v.drain(..v.len() - n);
    }
}

// ---------------------------------------------------------------- terminal sequences
pub const ALT_ON: &[u8] = b"\x1b[?1049h";
pub const ALT_OFF: &[u8] = b"\x1b[?1049l";
pub const READY_MARKS: [&[u8]; 2] = [b"shift+tab", b"for shortcuts"];
pub const RESET_MODES: &[u8] =
    b"\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l\x1b[?1004l\x1b[?2031l\x1b[?2004l\x1b[<u\x1b[>4m\x1b[?25h";
pub const GREY: &str = "\x1b[38;2;153;153;153m";
pub const HRC: &str = "\x1b[38;2;136;136;136m";
pub const ORANGE: &str = "\x1b[38;2;215;119;87m";
pub const PINK: &str = "\x1b[38;2;255;107;128m";
pub const RST: &str = "\x1b[0m";

pub fn cup(r: i64, c: i64) -> String {
    format!("\x1b[{};{}H", r.max(0) + 1, c.max(0) + 1)
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("bad regex")
}

/// Terminal queries claude sends at startup: forwarded to the real terminal during the fake phase.
pub static QUERY_RE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?-u)\x1b\[(?:>0?q|\?u|[>=]?0?c|\?6n|6n|\?[0-9;]*\$p|1[468]t)|\x1b\][0-9]+;\?(?:\x07|\x1b\\)")
});
static MOUSE_RE: LazyLock<Regex> = LazyLock::new(|| re(r"(?-u)\x1b\[\?(?:1000|1002|1003|1005|1006|1015)h"));
/// Keyboard protocol switches (kitty, modifyOtherKeys): the fake editor wants plain keys.
static KBD_RE: LazyLock<Regex> = LazyLock::new(|| re(r"(?-u)\x1b\[(?:[<>=][0-9;]*u|>4;?[0-9]*m)"));
/// ConPTY asks its terminal for win32-input-mode; claudio feeds it plain VT input instead.
static W32IN_RE: LazyLock<Regex> = LazyLock::new(|| re(r"(?-u)\x1b\[\?9001[hl]"));
static MODE_RE: LazyLock<Regex> = LazyLock::new(|| re(r"(?-u)\x1b\[\?(1000|1002|1003|1006|1004|2004|1049)([hl])"));
/// "Press Ctrl-C again to exit": claude may skip unchanged cells with cursor moves instead of spaces.
pub static QUIT_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?-u)again(?: |\x1b\[[0-9]*[CG])+to(?: |\x1b\[[0-9]*[CG])+exit"));
/// Some renderers (ConPTY) draw runs of blank cells as cursor-forward moves.
static CUF_RE: LazyLock<Regex> = LazyLock::new(|| re(r"(?-u)\x1b\[([0-9]*)C"));
pub static KEEP_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?-u)\x1b\[\?[0-9;]*[hl]|\x1b\[[<>=][0-9;]*[um]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)"));
static ANYSEQ_RE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?s-u)\x1b\[[\x30-\x3f]*[\x20-\x2f]*[\x40-\x7e]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[()*+].|\x1b.")
});
static RESUME_RE: LazyLock<Regex> = LazyLock::new(|| re(r"(?-u)Resume this session with:|claude --resume [0-9a-f-]+"));

/// Undo cursor-forward moves, so text markers can be found.
pub fn plain(b: &[u8]) -> Vec<u8> {
    CUF_RE
        .replace_all(b, |c: &regex::bytes::Captures| {
            let n = std::str::from_utf8(&c[1])
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1);
            vec![b' '; n.clamp(1, 512)]
        })
        .into_owned()
}

pub fn ready_in(b: &[u8]) -> bool {
    let p = plain(b);
    READY_MARKS.iter().any(|m| contains(&p, m))
}

pub fn quit_hint_in(b: &[u8]) -> bool {
    QUIT_RE.is_match(&plain(b))
}

pub fn strip_w32in(b: Vec<u8>) -> Vec<u8> {
    if contains(&b, b"\x1b[?9001") {
        W32IN_RE.replace_all(&b, &b""[..]).into_owned()
    } else {
        b
    }
}

/// Pull terminal queries out of `buf`: returns them joined, and whether one was a device-attributes query.
pub fn take_queries(buf: &mut Vec<u8>) -> (Vec<u8>, bool) {
    if !QUERY_RE.is_match(buf) {
        return (Vec::new(), false);
    }
    let mut qs = Vec::new();
    let mut saw_da = false;
    for m in QUERY_RE.find_iter(buf) {
        let q = m.as_bytes();
        saw_da |= q.starts_with(b"\x1b[") && q.ends_with(b"c");
        qs.extend_from_slice(q);
    }
    *buf = QUERY_RE.replace_all(buf, &b""[..]).into_owned();
    (qs, saw_da)
}

/// True if this output draws nothing but empty space (or claude's own resume hint).
pub fn is_blank(b: &[u8]) -> bool {
    let t = ANYSEQ_RE.replace_all(b, &b""[..]);
    let t = RESUME_RE.replace_all(&t, &b""[..]);
    t.iter().all(|c| b" \r\n\t".contains(c))
}

/// Just the visible characters: no escape sequences, no control characters, no whitespace.
/// Robust against however the renderer moves the cursor between words.
fn squash(b: &[u8]) -> Vec<u8> {
    ANYSEQ_RE
        .replace_all(b, &b""[..])
        .iter()
        .copied()
        .filter(|c| *c > b' ' && *c != 0x7f)
        .collect()
}

/// The "do you trust this folder" dialog claude shows in a new folder.
/// None if it isn't on screen, else whether the selected option is the "Yes" one.
pub fn trust_dialog(b: &[u8]) -> Option<bool> {
    let s = squash(b);
    if !(contains(&s, b"trust") && contains(&s, b"No,exit") && contains(&s, b"Entertoconfirm")) {
        return None;
    }
    let sel = "❯".as_bytes();
    let k = s.windows(sel.len()).rposition(|w| w == sel)? + sel.len();
    // older versions number the options: "❯ 1. Yes, proceed"
    let rest = &s[k..];
    let rest = &rest[rest.iter().take_while(|c| c.is_ascii_digit() || **c == b'.').count()..];
    Some(rest.starts_with(b"Yes"))
}

/// Answer yes to the trust dialog instead of showing it (CLAUDIO_ASK_TRUST=1 keeps it).
pub fn auto_trust() -> bool {
    std::env::var_os("CLAUDIO_ASK_TRUST").is_none_or(|v| v.is_empty())
}

pub fn kept_sequences(b: &[u8]) -> Vec<u8> {
    KEEP_RE.find_iter(b).flat_map(|m| m.as_bytes().to_vec()).collect()
}

/// Terminal modes in effect (mouse, focus, bracketed paste, alternate screen), in the order first seen.
#[derive(Clone, Default)]
pub struct Modes(pub Vec<(String, bool)>);

impl Modes {
    pub fn set(&mut self, m: &str, on: bool) {
        match self.0.iter_mut().find(|(k, _)| k == m) {
            Some(e) => e.1 = on,
            None => self.0.push((m.to_string(), on)),
        }
    }
    pub fn get(&self, m: &str) -> bool {
        self.0.iter().any(|(k, v)| k == m && *v)
    }
    pub fn apply(&mut self, b: &[u8]) {
        if !contains(b, b"\x1b[?") {
            return;
        }
        for c in MODE_RE.captures_iter(b) {
            let m = String::from_utf8_lossy(&c[1]).into_owned();
            self.set(&m, &c[2] == b"h");
        }
    }
    /// Sequences that switch off every mode that is on (the alternate screen last).
    pub fn off_seq(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (m, v) in &self.0 {
            if *v && m != "1049" {
                out.extend_from_slice(format!("\x1b[?{m}l").as_bytes());
            }
        }
        if self.get("1049") {
            out.extend_from_slice(ALT_OFF);
        }
        out
    }
    /// Sequences that switch every mode back on (the alternate screen first).
    #[cfg_attr(windows, allow(dead_code))]
    pub fn on_seq(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if self.get("1049") {
            out.extend_from_slice(ALT_ON);
        }
        for (m, v) in &self.0 {
            if *v && m != "1049" {
                out.extend_from_slice(format!("\x1b[?{m}h").as_bytes());
            }
        }
        out
    }
}

// ---------------------------------------------------------------- text width
pub fn cw(c: char) -> usize {
    if (c as u32) < 32 {
        return 0;
    }
    unicode_width::UnicodeWidthChar::width(c).unwrap_or(1)
}

pub fn swidth(s: &str) -> usize {
    s.chars().map(cw).sum()
}

/// First `n` characters of `s`.
pub fn take_chars(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((k, _)) => &s[..k],
        None => s,
    }
}

/// `s` without its first `n` characters.
pub fn skip_chars(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((k, _)) => &s[k..],
        None => "",
    }
}

/// The last run of ASCII letters and digits in `s`, at most 10 characters long.
pub fn last_word(s: &str) -> Option<String> {
    let mut words = s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty());
    let w = words.next_back()?;
    Some(w[w.len().saturating_sub(10)..].to_string())
}

// ---------------------------------------------------------------- input tokenizer
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    Key,
    Enter,
    Newline,
    Paste,
    Resp,
    Drop,
}

/// ESC [ params intermediates final, starting at `i`: (end, params, intermediates, final).
fn match_csi(b: &[u8], i: usize) -> Option<(usize, &[u8], &[u8], u8)> {
    if b.len() < i + 3 || b[i] != 0x1b || b[i + 1] != b'[' {
        return None;
    }
    let mut j = i + 2;
    while j < b.len() && (0x30..=0x3f).contains(&b[j]) {
        j += 1;
    }
    let mut k = j;
    while k < b.len() && (0x20..=0x2f).contains(&b[k]) {
        k += 1;
    }
    if k < b.len() && (0x40..=0x7e).contains(&b[k]) {
        Some((k + 1, &b[i + 2..j], &b[j..k], b[k]))
    } else {
        None
    }
}

fn utf8_len(c: u8) -> usize {
    if c < 0x80 {
        1
    } else if c < 0xe0 {
        2
    } else if c < 0xf0 {
        3
    } else {
        4
    }
}

/// Split terminal input into keystrokes. Returns the tokens and any incomplete tail.
pub fn tokenize(b: &[u8]) -> (Vec<(Kind, Vec<u8>)>, Vec<u8>) {
    let mut toks = Vec::new();
    let (mut i, n) = (0, b.len());
    while i < n {
        let c = b[i];
        if c == 0x1b {
            if i + 1 >= n {
                break; // maybe incomplete
            }
            let d = b[i + 1];
            if d == b'[' {
                if b[i..].starts_with(b"\x1b[200~") {
                    match find_from(b, b"\x1b[201~", i + 6) {
                        Some(e) => {
                            toks.push((Kind::Paste, b[i..e + 6].to_vec()));
                            i = e + 6;
                            continue;
                        }
                        None => break,
                    }
                }
                if i + 2 < n && b[i + 2] == b'M' {
                    // X10 mouse: ESC [ M b x y
                    if i + 6 > n {
                        break;
                    }
                    toks.push((Kind::Drop, b[i..i + 6].to_vec()));
                    i += 6;
                    continue;
                }
                match match_csi(b, i) {
                    None => {
                        if n - i < 32 {
                            break;
                        }
                        toks.push((Kind::Key, b[i..i + 1].to_vec()));
                        i += 1;
                    }
                    Some((end, p, inter, f)) => {
                        let raw = b[i..end].to_vec();
                        let p0 = p.first().copied();
                        let kind = if (b"Mm".contains(&f) && p0 == Some(b'<')) || (b"IO".contains(&f) && p.is_empty()) {
                            Kind::Drop
                        } else if (f == b'c' && matches!(p0, Some(b'?' | b'>' | b'=')))
                            || f == b'R'
                            || (f == b'u' && p0 == Some(b'?'))
                            || (f == b'y' && inter == b"$")
                            || (f == b'n' && p0 == Some(b'?'))
                            || (f == b't' && p0.is_some_and(|c| c.is_ascii_digit()) && p.contains(&b';'))
                        {
                            Kind::Resp
                        } else {
                            Kind::Key
                        };
                        toks.push((kind, raw));
                        i = end;
                    }
                }
                continue;
            }
            if d == b']' || d == b'P' || d == b'_' {
                // OSC, DCS, APC
                let mut end = None;
                let mut j = i + 2;
                while j < n {
                    if b[j] == 0x07 && d == b']' {
                        end = Some(j + 1);
                        break;
                    }
                    if b[j] == 0x1b && j + 1 < n && b[j + 1] == b'\\' {
                        end = Some(j + 2);
                        break;
                    }
                    j += 1;
                }
                match end {
                    Some(e) => {
                        toks.push((Kind::Resp, b[i..e].to_vec()));
                        i = e;
                        continue;
                    }
                    None => break,
                }
            }
            if d == b'O' {
                // SS3
                if i + 2 >= n {
                    break;
                }
                toks.push((Kind::Key, b[i..i + 3].to_vec()));
                i += 3;
                continue;
            }
            if d == b'\r' {
                toks.push((Kind::Newline, b[i..i + 2].to_vec()));
                i += 2;
                continue;
            }
            if d == 0x1b {
                toks.push((Kind::Key, b[i..i + 1].to_vec()));
                i += 1;
                continue;
            }
            // meta + character
            let ln = if d < 0x80 {
                1
            } else if (0xc0..0xe0).contains(&d) {
                2
            } else if d < 0xf0 {
                3
            } else {
                4
            };
            if i + 1 + ln > n {
                break;
            }
            toks.push((Kind::Key, b[i..i + 1 + ln].to_vec()));
            i += 1 + ln;
            continue;
        }
        if c == b'\r' {
            toks.push((Kind::Enter, b"\r".to_vec()));
            i += 1;
            continue;
        }
        if c == b'\n' {
            toks.push((Kind::Newline, b"\n".to_vec()));
            i += 1;
            continue;
        }
        if c < 0x20 || c == 0x7f {
            toks.push((Kind::Key, vec![c]));
            i += 1;
            continue;
        }
        let ln = utf8_len(c);
        if i + ln > n {
            break;
        }
        toks.push((Kind::Text, b[i..i + ln].to_vec()));
        i += ln;
    }
    (toks, b[i..].to_vec())
}

// ---------------------------------------------------------------- tiny VT emulator (for analysing a frame)
const WIDE_TAIL: char = '\0'; // right half of a double-width character

struct Vt {
    rows: usize,
    cols: usize,
    g: Vec<Vec<char>>,
    y: usize,
    x: usize,
    saved: (usize, usize),
    top: usize,
    bot: usize,
}

impl Vt {
    fn new(rows: usize, cols: usize) -> Vt {
        let (rows, cols) = (rows.max(1), cols.max(1));
        Vt {
            rows,
            cols,
            g: vec![vec![' '; cols]; rows],
            y: 0,
            x: 0,
            saved: (0, 0),
            top: 0,
            bot: rows - 1,
        }
    }

    fn blank(&self) -> Vec<char> {
        vec![' '; self.cols]
    }

    fn lf(&mut self) {
        if self.y == self.bot {
            self.g.remove(self.top);
            let b = self.blank();
            self.g.insert(self.bot, b);
        } else {
            self.y = (self.y + 1).min(self.rows - 1);
        }
    }

    fn feed(&mut self, t: &[char]) {
        let n = t.len();
        let mut i = 0;
        while i < n {
            let c = t[i];
            if c == '\x1b' {
                if let Some(end) = self.csi_at(t, i) {
                    i = end;
                    continue;
                }
                if let Some(end) = string_seq_end(t, i) {
                    i = end;
                    continue;
                }
                if i + 1 < n {
                    match t[i + 1] {
                        '7' => self.saved = (self.y, self.x),
                        '8' => (self.y, self.x) = self.saved,
                        'M' => {
                            if self.y == self.top {
                                self.g.remove(self.bot);
                                let b = self.blank();
                                self.g.insert(self.top, b);
                            } else {
                                self.y = self.y.saturating_sub(1);
                            }
                        }
                        _ => {}
                    }
                    i += 2;
                    continue;
                }
                i += 1;
                continue;
            }
            match c {
                '\r' => self.x = 0,
                '\n' => self.lf(),
                '\x08' => self.x = self.x.saturating_sub(1),
                '\t' => self.x = ((self.x / 8 + 1) * 8).min(self.cols - 1),
                _ if (c as u32) >= 32 => {
                    let w = cw(c);
                    if w > 0 {
                        if self.x + w > self.cols {
                            self.x = 0;
                            self.lf();
                        }
                        let (y, x) = (self.y, self.x.min(self.cols - 1));
                        self.g[y][x] = c;
                        if w == 2 && x + 1 < self.cols {
                            self.g[y][x + 1] = WIDE_TAIL;
                        }
                        self.x = x + w;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    /// Parse and apply a CSI sequence at `i`; returns where it ends.
    fn csi_at(&mut self, t: &[char], i: usize) -> Option<usize> {
        if i + 1 >= t.len() || t[i + 1] != '[' {
            return None;
        }
        let in_range = |c: char, a: u32, b: u32| (a..=b).contains(&(c as u32));
        let mut j = i + 2;
        while j < t.len() && in_range(t[j], 0x30, 0x3f) {
            j += 1;
        }
        let p: String = t[i + 2..j].iter().collect();
        while j < t.len() && in_range(t[j], 0x20, 0x2f) {
            j += 1;
        }
        if j >= t.len() || !in_range(t[j], 0x40, 0x7e) {
            return None;
        }
        self.csi(&p, t[j]);
        Some(j + 1)
    }

    fn csi(&mut self, p: &str, f: char) {
        if p.starts_with(['?', '>', '<', '=']) {
            return;
        }
        let a: Vec<usize> = if p.is_empty() {
            vec![]
        } else {
            p.split(';').map(|x| x.parse().unwrap_or(0)).collect()
        };
        let g = |k: usize, d: usize| a.get(k).copied().filter(|v| *v != 0).unwrap_or(d);
        let (rows, cols) = (self.rows, self.cols);
        if !"HfABCDGdKJXr".contains(f) {
            return; // colours and the like: they must not cancel a pending wrap
        }
        if self.x >= cols {
            self.x = cols - 1;
        }
        match f {
            'H' | 'f' => {
                self.y = (g(0, 1) - 1).min(rows - 1);
                self.x = (g(1, 1) - 1).min(cols - 1);
            }
            'A' => self.y = self.y.saturating_sub(g(0, 1)),
            'B' => self.y = (self.y + g(0, 1)).min(rows - 1),
            'C' => self.x = (self.x + g(0, 1)).min(cols - 1),
            'D' => self.x = self.x.saturating_sub(g(0, 1)),
            'G' => self.x = (g(0, 1) - 1).min(cols - 1),
            'd' => self.y = (g(0, 1) - 1).min(rows - 1),
            'K' => {
                let m = a.first().copied().unwrap_or(0);
                let (s, e) = match m {
                    0 => (self.x, cols),
                    1 => (0, (self.x + 1).min(cols)),
                    _ => (0, cols),
                };
                let y = self.y;
                self.g[y][s..e].fill(' ');
            }
            'X' => {
                let (y, x) = (self.y, self.x);
                let e = (x + g(0, 1)).min(cols);
                self.g[y][x..e].fill(' ');
            }
            'J' => {
                let m = a.first().copied().unwrap_or(0);
                if m == 0 {
                    let (y, x) = (self.y, self.x);
                    self.g[y][x..].fill(' ');
                    for r in y + 1..rows {
                        self.g[r] = self.blank();
                    }
                } else if m == 2 || m == 3 {
                    self.g = vec![self.blank(); rows];
                }
            }
            'r' => {
                let top = (g(0, 1) - 1).min(rows - 1);
                let bot = (g(1, rows) - 1).min(rows - 1);
                if top < bot {
                    (self.top, self.bot) = (top, bot);
                }
                self.y = 0;
                self.x = 0;
            }
            _ => {}
        }
    }

    /// The row as text (a double-width character counts once).
    fn row(&self, r: usize) -> Vec<char> {
        self.g[r].iter().copied().filter(|c| *c != WIDE_TAIL).collect()
    }
}

/// End of an OSC (ESC ] ... BEL | ESC \) or DCS (ESC P ... ESC \) string starting at `i`.
fn string_seq_end(t: &[char], i: usize) -> Option<usize> {
    let kind = *t.get(i + 1)?;
    if kind != ']' && kind != 'P' {
        return None;
    }
    let mut j = i + 2;
    while j < t.len() {
        if kind == ']' && t[j] == '\x07' {
            return Some(j + 1);
        }
        if t[j] == '\x1b' {
            if t.get(j + 1) == Some(&'\\') {
                return Some(j + 2);
            }
            if kind == ']' {
                return None;
            }
        }
        j += 1;
    }
    None
}

fn find_chars(hay: &[char], needle: &str) -> Option<usize> {
    let nd: Vec<char> = needle.chars().collect();
    if nd.is_empty() || nd.len() > hay.len() {
        return None;
    }
    hay.windows(nd.len()).position(|w| w == nd.as_slice())
}

fn to_string(cs: &[char]) -> String {
    cs.iter().collect()
}

// ---------------------------------------------------------------- frame cache
/// Layout of a Claude first frame: where the prompt, footer, spinner and so on are.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Meta {
    pub rows: usize,
    pub cols: usize,
    pub caret: [i64; 2],
    pub border: i64,
    pub footer_row: Option<i64>,
    pub footer_ins_col: Option<i64>,
    pub footer_tail: String,
    pub footer_text: String,
    pub header_bottom: i64,
    pub header_lines: Vec<String>,
    pub effort_text: String,
    pub spinner_row: Option<i64>,
    pub placeholder: String,
    pub cwd: String,
}

impl Default for Meta {
    fn default() -> Meta {
        Meta {
            rows: 0,
            cols: 0,
            caret: [0, 0],
            border: 0,
            footer_row: None,
            footer_ins_col: None,
            footer_tail: String::new(),
            footer_text: String::new(),
            header_bottom: 3,
            header_lines: vec![],
            effort_text: String::new(),
            spinner_row: None,
            placeholder: String::new(),
            cwd: String::new(),
        }
    }
}

/// Derive layout metadata from a real Claude first frame.
fn analyse(frame: &[u8], rows: usize, cols: usize, cwd: &str) -> Option<Meta> {
    let mut v = Vt::new(rows, cols);
    let chars: Vec<char> = String::from_utf8_lossy(frame).chars().collect();
    v.feed(&chars);
    let (rows, cols) = (v.rows, v.cols);
    let (cr, cc) = (v.y, v.x.min(cols - 1));
    let text: Vec<Vec<char>> = (0..rows).map(|r| v.row(r)).collect();
    if !text[cr].contains(&'❯') || cr < 1 {
        return None;
    }
    let border = cr - 1;
    let (mut footer_row, mut ins_col, mut tail) = (None, None, String::new());
    for r in cr + 1..rows {
        let cells = &v.g[r];
        let s = v.row(r);
        let (k, klen) = match find_chars(&s, "(shift+tab to cycle)") {
            Some(k) => (k, "(shift+tab to cycle)".len()),
            None => match find_chars(&s, "? for shortcuts") {
                Some(k) => (k, "? for shortcuts".len()),
                None => continue,
            },
        };
        let (mut col, mut idx) = (0, 0);
        while idx < k + klen && col < cols {
            if cells[col] != WIDE_TAIL {
                idx += 1;
            }
            col += 1;
        }
        footer_row = Some(r as i64);
        ins_col = Some(col as i64);
        tail = to_string(
            &cells[col..]
                .iter()
                .copied()
                .filter(|c| *c != WIDE_TAIL)
                .collect::<Vec<_>>(),
        )
        .trim_end()
        .to_string();
        break;
    }
    let mut hb = 0;
    for (r, line) in text.iter().enumerate().take(border.saturating_sub(1)) {
        if !to_string(line).trim().is_empty() {
            hb = r;
        }
    }
    let effort = if border >= 1 {
        to_string(&text[border - 1]).trim().to_string()
    } else {
        String::new()
    };
    let footer_text = footer_row
        .map(|r| to_string(&text[r as usize]).trim_end().to_string())
        .unwrap_or_default();
    let placeholder = to_string(text[cr].get(cc..).unwrap_or(&[])).trim_end().to_string();
    Some(Meta {
        rows,
        cols,
        caret: [cr as i64, cc as i64],
        border: border as i64,
        footer_row,
        footer_ins_col: ins_col,
        footer_tail: tail,
        footer_text,
        header_bottom: hb as i64,
        header_lines: (0..=hb).map(|r| to_string(&text[r]).trim_end().to_string()).collect(),
        spinner_row: Some(if effort.is_empty() {
            border as i64 - 1
        } else {
            border as i64 - 2
        }),
        effort_text: effort,
        placeholder,
        cwd: cwd.to_string(),
    })
}

/// What a launch needs to know about where it runs.
pub struct Ctx {
    pub args: Vec<String>,
    pub cwd: String,
    /// The working directory as Claude shows it in its header.
    pub cwd_disp: String,
    pub cache: PathBuf,
    /// Default header lines for the lookalike screen when nothing is cached yet.
    pub default_header: Vec<String>,
}

impl Ctx {
    fn key(&self, cols: usize, rows: usize) -> String {
        // FNV-1a: a stable name for this folder + arguments
        let mut h: u64 = 0xcbf29ce484222325;
        for b in self.cwd.bytes().chain([0u8]).chain(self.args.join(" ").bytes()) {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        format!("{cols}x{rows}-{h:016x}")
    }

    fn path(&self, name: &str) -> PathBuf {
        self.cache.join(name)
    }
}

fn save_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

/// Set while a panic is caught and ignored (the panic hook must not end the program then).
pub static QUIET_PANICS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Save the real first frame (and its layout) for the next launch in this folder at this size.
/// Best effort: a failure here must never disturb the session.
pub fn save_cache(ctx: &Ctx, snapshot: Option<&[u8]>, rows: usize, cols: usize) {
    let Some(snapshot) = snapshot else { return };
    QUIET_PANICS.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> std::io::Result<()> {
        if !contains(snapshot, ALT_ON) {
            return Ok(()); // only cache the fullscreen renderer
        }
        let Some(meta) = analyse(snapshot, rows, cols, &ctx.cwd) else {
            return Ok(());
        };
        std::fs::create_dir_all(&ctx.cache)?;
        let frame = replace_first(snapshot, ALT_ON, b"");
        let frame = MOUSE_RE.replace_all(&frame, &b""[..]).into_owned();
        let frame = KBD_RE.replace_all(&frame, &b""[..]).into_owned();
        let mj = serde_json::to_vec(&meta).unwrap_or_default();
        let key = ctx.key(cols, rows);
        save_atomic(&ctx.path(&format!("{key}.bin")), &frame)?;
        save_atomic(&ctx.path(&format!("{key}.json")), &mj)?;
        save_atomic(&ctx.path("template.json"), &mj)?;
        let cd = ctx.cwd_disp.as_bytes();
        if let Some(k) = find(&frame, cd).filter(|k| *k > 0) {
            if let Some(e) = find_from(&frame, b"\r", k) {
                save_atomic(&ctx.path("head.bin"), &[&frame[..e], RST.as_bytes()].concat())?;
                save_atomic(&ctx.path("head.cwd"), cd)?;
            }
        }
        Ok(())
    }));
    QUIET_PANICS.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// The fake screen: the cached real frame, or a lookalike.
pub fn load_frame(ctx: &Ctx, rows: usize, cols: usize) -> (Vec<u8>, Meta) {
    let key = ctx.key(cols, rows);
    let meta = std::fs::read(ctx.path(&format!("{key}.json")))
        .ok()
        .and_then(|b| serde_json::from_slice::<Meta>(&b).ok());
    if let (Some(meta), Ok(frame)) = (meta, std::fs::read(ctx.path(&format!("{key}.bin")))) {
        let frame = if !meta.cwd.is_empty() && meta.cwd != ctx.cwd {
            replace_all(&frame, meta.cwd.as_bytes(), ctx.cwd.as_bytes())
        } else {
            frame
        };
        return (frame, meta);
    }
    synth(ctx, rows, cols)
}

/// Lookalike first frame for a folder or window size with nothing cached yet.
fn synth(ctx: &Ctx, rows: usize, cols: usize) -> (Vec<u8>, Meta) {
    let t: Meta = std::fs::read(ctx.path("template.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let (r, c) = (rows as i64, cols as i64);
    let mut hl = if t.header_lines.is_empty() {
        ctx.default_header.clone()
    } else {
        t.header_lines.clone()
    };
    if !t.cwd.is_empty() && t.cwd != ctx.cwd {
        hl = hl.iter().map(|l| l.replace(&t.cwd, &ctx.cwd)).collect();
    }
    let mut out: Vec<u8> = b"\x1b]0;\xe2\x9c\xb3 Claude Code\x07\x1b[?2004h\x1b[?1004h\x1b[2J\x1b[H\x1b[?25l".to_vec();
    let head = std::fs::read(ctx.path("head.bin"))
        .ok()
        .zip(std::fs::read(ctx.path("head.cwd")).ok());
    if let Some((head, hcwd)) = &head {
        out = replace_all(head, hcwd, ctx.cwd_disp.as_bytes());
        hl.truncate(4);
    } else {
        for (i, line) in hl.iter().take((rows.saturating_sub(6)).max(1)).enumerate() {
            let line = take_chars(line, cols);
            let s = if (1..=3).contains(&i) {
                // the mascot (block elements) in orange, the text after it in grey
                let k = line
                    .char_indices()
                    .find(|(_, ch)| !(ch.is_whitespace() || ('\u{2580}'..='\u{259f}').contains(ch)))
                    .map_or(line.len(), |(k, _)| k);
                let rest = line[k..].replacen("Claude Code", &format!("{RST}\x1b[1mClaude Code\x1b[22m{GREY}"), 1);
                format!("{}{ORANGE}{}{GREY}{rest}{RST}", cup(i as i64, 0), &line[..k])
            } else {
                format!("{}{GREY}{line}{RST}", cup(i as i64, 0))
            };
            out.extend_from_slice(s.as_bytes());
        }
    }
    let mut s = String::new();
    let eff = &t.effort_text;
    if !eff.is_empty() {
        s += &cup(r - 5, (c - swidth(eff) as i64 - 2).max(0));
        s += eff;
    }
    let rule = "─".repeat(cols);
    s += &format!("{}{HRC}{rule}{RST}", cup(r - 4, 0));
    let ph = if t.placeholder.is_empty() {
        "Try \"how does <filepath> work?\"".to_string()
    } else {
        t.placeholder.clone()
    };
    s += &format!(
        "{}❯\u{a0}\x1b[2m{}\x1b[22m",
        cup(r - 3, 0),
        take_chars(&ph, cols.saturating_sub(3))
    );
    s += &format!("{}{HRC}{rule}{RST}", cup(r - 2, 0));
    let ft = if !t.footer_text.is_empty() {
        t.footer_text.clone()
    } else if ctx.args.iter().any(|a| a == "--dangerously-skip-permissions") {
        "  ⏵⏵ bypass permissions on (shift+tab to cycle)".to_string()
    } else {
        "  ? for shortcuts".to_string()
    };
    let ft = take_chars(&ft, cols.saturating_sub(1)).to_string();
    match ft.find(" (") {
        Some(k) if ft.contains("⏵⏵") => s += &format!("{}{PINK}{}{GREY}{}{RST}", cup(r - 1, 0), &ft[..k], &ft[k..]),
        _ => s += &format!("{}{GREY}{ft}{RST}", cup(r - 1, 0)),
    }
    s += &cup(r - 3, 2);
    s += "\x1b[?25h";
    out.extend_from_slice(s.as_bytes());
    let fchars: Vec<char> = ft.chars().collect();
    let ins = find_chars(&fchars, "(shift+tab to cycle)").map(|k| k + "(shift+tab to cycle)".len());
    let meta = Meta {
        rows,
        cols,
        caret: [r - 3, 2],
        border: r - 4,
        footer_row: Some(r - 1),
        footer_ins_col: ins.map(|k| k as i64),
        footer_tail: ins
            .map(|k| to_string(fchars.get(k..).unwrap_or(&[])).trim_end().to_string())
            .unwrap_or_default(),
        header_bottom: (hl.len() as i64 - 1).min(3),
        spinner_row: Some(if eff.is_empty() { r - 5 } else { r - 6 }),
        placeholder: ph,
        ..Meta::default()
    };
    (out, meta)
}

/// The "Resume this session with" lines claude prints on exit, when the session has messages.
pub fn resume_hint(home: &Path, pid: u32) -> Vec<u8> {
    let hint = || -> Option<Vec<u8>> {
        let j: serde_json::Value = serde_json::from_slice(
            &std::fs::read(home.join(".claude").join("sessions").join(format!("{pid}.json"))).ok()?,
        )
        .ok()?;
        let sid = j.get("sessionId")?.as_str()?.to_string();
        if sid.len() != 36 || !sid.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') {
            return None;
        }
        for d in std::fs::read_dir(home.join(".claude").join("projects")).ok()?.flatten() {
            let tp = d.path().join(format!("{sid}.jsonl"));
            if tp.exists() {
                if !contains(&std::fs::read(tp).ok()?, b"\"type\":\"user\"") {
                    return None;
                }
                return Some(
                    format!("\x1b[2m\x1b[22m\r\n\x1b[2mResume this session with:\x1b[22m\r\n\x1b[2mclaude --resume {sid}\x1b[22m\r\n\x1b[2m\x1b[22m")
                        .into_bytes(),
                );
            }
        }
        None
    };
    hint().unwrap_or_default()
}

// ---------------------------------------------------------------- arguments
const SAFE_FLAGS: [&str; 5] = [
    "--dangerously-skip-permissions",
    "--chrome",
    "--no-chrome",
    "--verbose",
    "--ide",
];
const SAFE_VALUE_FLAGS: [&str; 10] = [
    "--model",
    "--permission-mode",
    "--add-dir",
    "--agent",
    "--settings",
    "--mcp-config",
    "--append-system-prompt",
    "--fallback-model",
    "--effort",
    "--plugin-dir",
];

/// True if these arguments just start an interactive session (anything else runs plain claude).
pub fn trick_ok(args: &[String]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if SAFE_FLAGS.contains(&a) {
            i += 1;
        } else if SAFE_VALUE_FLAGS.contains(&a) {
            i += 2;
        } else if a.split_once('=').is_some_and(|(f, _)| SAFE_VALUE_FLAGS.contains(&f)) {
            i += 1;
        } else {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizer() {
        let (t, rest) = tokenize(b"ab\x1b[A\r\x1b[200~x\ny\x1b[201~\x1b[?1;2c\x1b");
        let kinds: Vec<Kind> = t.iter().map(|x| x.0).collect();
        assert_eq!(
            kinds,
            vec![Kind::Text, Kind::Text, Kind::Key, Kind::Enter, Kind::Paste, Kind::Resp]
        );
        assert_eq!(rest, b"\x1b");
    }

    #[test]
    fn quit_hint() {
        assert!(quit_hint_in(b"Press Ctrl-C again to\x1b[25Gexit"));
        assert!(quit_hint_in(b"again\x1b[1Cto exit"));
        assert!(!quit_hint_in(b"again to quit"));
    }

    #[test]
    fn queries() {
        let mut b = b"x\x1b[c y\x1b[>0q z".to_vec();
        let (q, da) = take_queries(&mut b);
        assert_eq!(q, b"\x1b[c\x1b[>0q");
        assert!(da);
        assert_eq!(b, b"x y z");
    }

    #[test]
    fn analyse_frame() {
        let f = "\x1b[2J\x1b[H header\r\n\r\n\x1b[5;1H────\r\n❯ \x1b[2mTry it\x1b[22m\r\n────\r\n  ⏵⏵ bypass permissions on (shift+tab to cycle) · x\x1b[6;3H";
        let m = analyse(f.as_bytes(), 10, 80, "/x").unwrap();
        assert_eq!(m.caret, [5, 2]);
        assert_eq!(m.footer_row, Some(7));
        assert_eq!(m.placeholder, "Try it");
        assert_eq!(m.footer_tail, " · x");
    }

    #[test]
    fn colour_keeps_pending_wrap() {
        // ConPTY: a full-width rule, a colour change, then the prompt relying on the automatic wrap
        let f = format!(
            "\x1b[2J\x1b[3;1H{}\x1b[m❯ Try\x1b[K\r\n{}\r\n  ? for shortcuts\x1b[4;3H",
            "─".repeat(20),
            "─".repeat(20)
        );
        let m = analyse(f.as_bytes(), 8, 20, "/x").expect("frame not recognised");
        assert_eq!(m.caret, [3, 2]);
        assert_eq!(m.placeholder, "Try");
    }

    #[test]
    fn mascot_is_orange() {
        let dir = std::env::temp_dir().join(format!("claudio-test-{}", std::process::id()));
        let ctx = Ctx {
            args: vec![],
            cwd: "C:\\x".into(),
            cwd_disp: "C:\\x".into(),
            cache: dir.clone(),
            default_header: vec![
                String::new(),
                " ▐▛███▜▌   Claude Code v1".into(),
                "▝▜█████▛▘".into(),
                "  ▘▘ ▝▝    C:\\x".into(),
            ],
        };
        let (frame, _) = synth(&ctx, 30, 100);
        let s = String::from_utf8(frame).unwrap();
        assert!(
            s.contains(&format!("{ORANGE}▝▜█████▛▘{GREY}")),
            "middle mascot line must be orange"
        );
        assert!(s.contains(&format!("{ORANGE} ▐▛███▜▌   {GREY}")));
        assert!(s.contains(&format!("{ORANGE}  ▘▘ ▝▝    {GREY}C:\\x")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn trust() {
        // Claude Code 2.1.340 in a real pty: words placed with cursor moves, "No" preselected
        let first = b"\x1b[2GQuick\x1b[8Gsafety\x1b[15Gcheck:\x1b[22GIs\x1b[25Gthis\x1b[30Ga\x1b[32Gproject\r\r\n\
            \x1b[2G\xe2\x9d\xaf\x1b[4GNo,\x1b[8Gexit\r\r\n\x1b[4GYes,\x1b[9GI\x1b[11Gtrust\x1b[17Gthis\x1b[22Gfolder\r\r\n\r\r\n\
            \x1b[2GEnter\x1b[8Gto\x1b[11Gconfirm\x1b[19G\xc2\xb7\x1b[21GEsc\x1b[25Gto\x1b[28Gcancel\r\r\n";
        assert_eq!(trust_dialog(first), Some(false));
        // after Down: only the two option lines are redrawn
        let down = b"\x1b(B\x0f\x1b[?2004h\x1b[1D\x1b[4B\r\x1b[1C\x1b[4A \x1b[4GNo, exit\r\x1b[1C\x1b[1B\
            \x1b[38;5;153m\xe2\x9d\xaf\x1b[4GYes, I trust this folder\x1b[39m\r\r\n";
        assert_eq!(trust_dialog(&[&first[..], down].concat()), Some(true));
        // older versions: numbered, "Yes" first
        let old = "Do you trust the files in this folder?\r\n❯ 1. Yes, proceed\r\n  2. No, exit\r\nEnter to confirm · Esc to exit";
        assert_eq!(trust_dialog(old.as_bytes()), Some(true));
        assert_eq!(trust_dialog("❯ Try \"fix the bug\"  ? for shortcuts".as_bytes()), None);
    }

    #[test]
    fn words() {
        assert_eq!(last_word("hello wonderful-world!").as_deref(), Some("world"));
        assert_eq!(last_word("x abcdefghijklmno").as_deref(), Some("fghijklmno"));
        assert_eq!(last_word("¿?"), None);
    }
}
