#!/usr/bin/env python3
"""claudio: instant-feeling launcher for Claude Code.

Shows a pixel-identical fake Claude screen immediately (cached from the last real
launch), lets you type and even send, while the real `claude` boots invisibly in a
pseudo-terminal. When the real one is ready, your keystrokes are replayed into it,
and once it has rendered them the real screen is swapped in with a single write.
After that it is a transparent pass-through.

Set CLAUDIO_OFF=1 to bypass the trick (plain exec of claude).
"""
import os, sys, re, time, json, select, signal, termios, tty, fcntl, struct, hashlib, random, unicodedata

ARGS = sys.argv[1:]
CACHE = os.path.expanduser('~/.cache/claudio')
SAFE_FLAGS = {'--dangerously-skip-permissions', '--chrome', '--no-chrome', '--verbose', '--ide'}
SAFE_VALUE_FLAGS = {'--model', '--permission-mode', '--add-dir', '--agent', '--settings', '--mcp-config',
                    '--append-system-prompt', '--fallback-model', '--effort'}


def passthrough():
    os.execvp('claude', ['claude'] + ARGS)


def trick_ok(args):
    i = 0
    while i < len(args):
        a = args[i]
        if a in SAFE_FLAGS:
            i += 1
        elif a in SAFE_VALUE_FLAGS:
            i += 2
        elif a.split('=', 1)[0] in SAFE_VALUE_FLAGS and '=' in a:
            i += 1
        else:
            return False
    return True


if os.environ.get('CLAUDIO_OFF') or not (os.isatty(0) and os.isatty(1)) or not trick_ok(ARGS):
    passthrough()

# ---------------------------------------------------------------- terminal helpers
OUT = 1


def wr(b):
    if isinstance(b, str):
        b = b.encode()
    mv = memoryview(b)
    while mv:
        try:
            n = os.write(OUT, mv)
            mv = mv[n:]
        except BlockingIOError:
            select.select([], [OUT], [], 0.05)
        except InterruptedError:
            pass


def wr_fd(fd, b):
    mv = memoryview(b)
    while mv:
        try:
            n = os.write(fd, mv)
            mv = mv[n:]
        except BlockingIOError:
            select.select([], [fd], [], 0.05)
        except InterruptedError:
            pass
        except OSError:
            return


def cw(ch):
    o = ord(ch)
    if o < 32 or unicodedata.combining(ch):
        return 0
    if unicodedata.east_asian_width(ch) in 'WF':
        return 2
    return 1


def swidth(s):
    return sum(cw(c) for c in s)


def cup(r, c):
    return f'\x1b[{r + 1};{c + 1}H'


GREY = '\x1b[38;2;153;153;153m'
HRC = '\x1b[38;2;136;136;136m'
ORANGE = '\x1b[38;2;215;119;87m'
PINK = '\x1b[38;2;255;107;128m'
RST = '\x1b[0m'

# ---------------------------------------------------------------- tiny VT emulator (for analysing a frame)
CSI_RE = re.compile(r'\x1b\[([\x30-\x3f]*)([\x20-\x2f]*)([\x40-\x7e])')
OSC_RE = re.compile(r'\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)')
DCS_RE = re.compile(r'\x1bP.*?\x1b\\', re.S)


class VT:
    def __init__(s, rows, cols):
        s.R, s.C = rows, cols
        s.g = [[' '] * cols for _ in range(rows)]
        s.y = s.x = 0
        s.sv = (0, 0)
        s.top, s.bot = 0, rows - 1

    def _scroll(s):
        del s.g[s.top]
        s.g.insert(s.bot, [' '] * s.C)

    def _lf(s):
        if s.y == s.bot:
            s._scroll()
        else:
            s.y = min(s.R - 1, s.y + 1)

    def feed(s, t):
        i, n = 0, len(t)
        while i < n:
            c = t[i]
            if c == '\x1b':
                m = CSI_RE.match(t, i)
                if m:
                    s._csi(m.group(1), m.group(3))
                    i = m.end()
                    continue
                m = OSC_RE.match(t, i) or DCS_RE.match(t, i)
                if m:
                    i = m.end()
                    continue
                if i + 1 < n:
                    d = t[i + 1]
                    if d == '7':
                        s.sv = (s.y, s.x)
                    elif d == '8':
                        s.y, s.x = s.sv
                    elif d == 'M':
                        if s.y == s.top:
                            s.g.pop(s.bot)
                            s.g.insert(s.top, [' '] * s.C)
                        else:
                            s.y = max(0, s.y - 1)
                    i += 2
                    continue
                i += 1
                continue
            if c == '\r':
                s.x = 0
            elif c == '\n':
                s._lf()
            elif c == '\b':
                s.x = max(0, s.x - 1)
            elif c == '\t':
                s.x = min(s.C - 1, (s.x // 8 + 1) * 8)
            elif ord(c) >= 32:
                w = cw(c)
                if w:
                    if s.x + w > s.C:
                        s.x = 0
                        s._lf()
                    s.g[s.y][s.x] = c
                    if w == 2 and s.x + 1 < s.C:
                        s.g[s.y][s.x + 1] = ''
                    s.x += w
            i += 1

    def _csi(s, p, f):
        if p[:1] in ('?', '>', '<', '='):
            return
        a = [int(x) if x.isdigit() else 0 for x in p.split(';')] if p else []
        g = lambda k, d=1: (a[k] if len(a) > k and a[k] else d)
        if s.x >= s.C:
            s.x = s.C - 1
        if f in 'Hf':
            s.y, s.x = min(s.R - 1, g(0) - 1), min(s.C - 1, g(1) - 1)
        elif f == 'A':
            s.y = max(0, s.y - g(0))
        elif f == 'B':
            s.y = min(s.R - 1, s.y + g(0))
        elif f == 'C':
            s.x = min(s.C - 1, s.x + g(0))
        elif f == 'D':
            s.x = max(0, s.x - g(0))
        elif f == 'G':
            s.x = min(s.C - 1, g(0) - 1)
        elif f == 'd':
            s.y = min(s.R - 1, g(0) - 1)
        elif f == 'K':
            m = a[0] if a else 0
            rng = range(s.x, s.C) if m == 0 else range(0, s.x + 1) if m == 1 else range(s.C)
            for k in rng:
                s.g[s.y][k] = ' '
        elif f == 'J':
            m = a[0] if a else 0
            if m == 0:
                for k in range(s.x, s.C):
                    s.g[s.y][k] = ' '
                for r in range(s.y + 1, s.R):
                    s.g[r] = [' '] * s.C
            elif m in (2, 3):
                s.g = [[' '] * s.C for _ in range(s.R)]
        elif f == 'r':
            s.top, s.bot = g(0) - 1, g(1, s.R) - 1
            s.y = s.x = 0

    def row(s, r):
        return ''.join(s.g[r])


def analyse(frame, rows, cols):
    """Derive layout metadata from a real Claude first frame."""
    v = VT(rows, cols)
    v.feed(frame.decode('utf8', 'replace'))
    cr, cc = v.y, min(v.x, cols - 1)
    text = [v.row(r) for r in range(rows)]
    if '❯' not in text[cr]:
        return None
    border = cr - 1
    footer_row, ins_col, tail = None, None, ''
    for r in range(cr + 1, rows):
        cells = v.g[r]
        s = ''.join(cells)
        k = s.find('(shift+tab to cycle)')
        if k < 0:
            k2 = s.find('? for shortcuts')
            if k2 >= 0:
                k, klen = k2, len('? for shortcuts')
            else:
                continue
        else:
            klen = len('(shift+tab to cycle)')
        col, idx = 0, 0
        while idx < k + klen and col < cols:
            if cells[col] != '':
                idx += len(cells[col])
            col += 1
        footer_row, ins_col, tail = r, col, ''.join(cells[col:]).rstrip()
        break
    hb = 0
    for r in range(0, max(0, border - 1)):
        if text[r].strip():
            hb = r
    effort = text[border - 1].strip() if border >= 1 else ''
    return {
        'rows': rows, 'cols': cols, 'caret': [cr, cc], 'border': border,
        'footer_row': footer_row, 'footer_ins_col': ins_col, 'footer_tail': tail,
        'footer_text': text[footer_row].rstrip() if footer_row is not None else '',
        'header_bottom': hb, 'header_lines': [text[r].rstrip() for r in range(hb + 1)],
        'effort_text': effort, 'spinner_row': border - 2 if effort else border - 1,
        'placeholder': text[cr][cc:].rstrip(), 'cwd': os.getcwd(),
    }


# ---------------------------------------------------------------- frame cache
QUERY_RE = re.compile(rb'\x1b\[(?:>0?q|\?u|[>=]?0?c|\?6n|6n|\?[0-9;]*\$p|1[468]t)|\x1b\][0-9]+;\?(?:\x07|\x1b\\)')
MOUSE_RE = re.compile(rb'\x1b\[\?(?:1000|1002|1003|1005|1006|1015)h')
ALT_ON = b'\x1b[?1049h'
READY_MARKS = (b'shift+tab', b'for shortcuts')


HOME = os.path.expanduser('~')


def cwd_disp(p):
    if p != HOME and p.startswith(HOME + '/'):
        return '~' + p[len(HOME):]
    return p


def cache_key(cols, rows):
    h = hashlib.sha1((os.getcwd() + '\0' + ' '.join(ARGS)).encode()).hexdigest()[:12]
    return f'{cols}x{rows}-{h}', f'size-{cols}x{rows}-' + hashlib.sha1(' '.join(ARGS).encode()).hexdigest()[:8]


def save_atomic(path, data):
    tmp = path + f'.tmp{os.getpid()}'
    with open(tmp, 'wb') as f:
        f.write(data)
    os.replace(tmp, path)


def save_cache(snapshot, rows, cols):
    try:
        if ALT_ON not in snapshot:
            return  # only cache the fullscreen renderer
        meta = analyse(snapshot, rows, cols)
        if not meta:
            return
        os.makedirs(CACHE, exist_ok=True)
        frame = MOUSE_RE.sub(b'', snapshot.replace(ALT_ON, b'', 1))
        mj = json.dumps(meta).encode()
        for k in cache_key(cols, rows):
            save_atomic(os.path.join(CACHE, k + '.bin'), frame)
            save_atomic(os.path.join(CACHE, k + '.json'), mj)
        save_atomic(os.path.join(CACHE, 'template.json'), mj)
        cd = cwd_disp(os.getcwd()).encode()
        k = frame.find(cd)
        if k > 0:
            e = frame.find(b'\r', k)
            if e > 0:
                save_atomic(os.path.join(CACHE, 'head.bin'), frame[:e] + b'\x1b[0m')
                save_atomic(os.path.join(CACHE, 'head.cwd'), cd)
    except Exception:
        pass


def claude_version():
    try:
        return os.path.basename(os.readlink(os.path.expanduser('~/.local/bin/claude')))
    except OSError:
        return ''


def synth(rows, cols):
    """Fallback fake frame when no cached frame for this terminal size exists."""
    try:
        with open(os.path.join(CACHE, 'template.json')) as f:
            t = json.load(f)
    except Exception:
        t = {}
    cwd = os.getcwd()
    hl = list(t.get('header_lines') or ['', '▗ ▗   ▖ ▖  Claude Code v' + claude_version(), '', ' ▘▘   ▝▝   ' + cwd])
    if t.get('cwd') and t['cwd'] != cwd:
        hl = [l.replace(t['cwd'], cwd) for l in hl]
    out = ['\x1b]0;✳ Claude Code\x07\x1b[?2004h\x1b[?1004h\x1b[2J\x1b[H\x1b[?25l']
    head = None
    try:
        with open(os.path.join(CACHE, 'head.bin'), 'rb') as f:
            head = f.read()
        with open(os.path.join(CACHE, 'head.cwd'), 'rb') as f:
            head = head.replace(f.read(), cwd_disp(cwd).encode())
        out = [head.decode('utf8', 'replace')]
        hl = hl[:4]
    except Exception:
        head = None
    for r, line in enumerate(hl[:max(1, rows - 6)] if head is None else []):
        line = line[:cols]
        if 1 <= r <= 3 and len(line) >= 10:
            rest = line[10:]
            if 'Claude Code' in rest:
                rest = rest.replace('Claude Code', RST + '\x1b[1mClaude Code\x1b[22m' + GREY, 1)
            out.append(cup(r, 0) + ORANGE + line[:10] + GREY + rest + RST)
        else:
            out.append(cup(r, 0) + GREY + line + RST)
    eff = t.get('effort_text', '')
    if eff:
        out.append(cup(rows - 5, max(0, cols - swidth(eff) - 2)) + eff)
    out.append(cup(rows - 4, 0) + HRC + '─' * cols + RST)
    ph = t.get('placeholder') or 'Try "how does <filepath> work?"'
    out.append(cup(rows - 3, 0) + '❯\xa0\x1b[2m' + ph[:max(0, cols - 3)] + '\x1b[22m')
    out.append(cup(rows - 2, 0) + HRC + '─' * cols + RST)
    ft = t.get('footer_text') or ('  ⏵⏵ bypass permissions on (shift+tab to cycle)'
                                  if '--dangerously-skip-permissions' in ARGS else '  ? for shortcuts')
    ft = ft[:cols - 1]
    if '⏵⏵' in ft and ' (' in ft:
        k = ft.index(' (')
        out.append(cup(rows - 1, 0) + PINK + ft[:k] + GREY + ft[k:] + RST)
    else:
        out.append(cup(rows - 1, 0) + GREY + ft + RST)
    out.append(cup(rows - 3, 2) + '\x1b[?25h')
    frame = ''.join(out).encode()
    k = ft.find('(shift+tab to cycle)')
    ins = k + len('(shift+tab to cycle)') if k >= 0 else None
    meta = {'rows': rows, 'cols': cols, 'caret': [rows - 3, 2], 'border': rows - 4, 'footer_row': rows - 1,
            'footer_ins_col': ins, 'footer_tail': ft[ins:].rstrip() if ins else '', 'header_bottom': min(3, len(hl) - 1),
            'spinner_row': rows - 6 if eff else rows - 5, 'placeholder': ph}
    return frame, meta


def load_frame(rows, cols):
    exact, size = cache_key(cols, rows)
    for k in (exact,):
        try:
            with open(os.path.join(CACHE, k + '.json')) as f:
                meta = json.load(f)
            with open(os.path.join(CACHE, k + '.bin'), 'rb') as f:
                frame = f.read()
            if meta.get('cwd') and meta['cwd'] != os.getcwd():
                frame = frame.replace(meta['cwd'].encode(), os.getcwd().encode())
            return frame, meta
        except Exception:
            continue
    return synth(rows, cols)


# ---------------------------------------------------------------- input tokenizer
# token: (kind, raw)  kinds: text, key, enter, paste, resp, drop
B_CSI = re.compile(rb'\x1b\[([\x30-\x3f]*)([\x20-\x2f]*)([\x40-\x7e])')


def tokenize(b):
    toks, i, n = [], 0, len(b)
    while i < n:
        c = b[i]
        if c == 0x1b:
            if i + 1 >= n:
                break  # maybe incomplete
            d = b[i + 1]
            if d == 0x5b:  # [
                if b.startswith(b'\x1b[200~', i):
                    e = b.find(b'\x1b[201~', i + 6)
                    if e < 0:
                        break
                    toks.append(('paste', b[i:e + 6]))
                    i = e + 6
                    continue
                if i + 2 < n and b[i + 2] == 0x4d:  # X10 mouse ESC [ M b x y
                    if i + 6 > n:
                        break
                    toks.append(('drop', b[i:i + 6]))
                    i += 6
                    continue
                m = B_CSI.match(b, i)
                if not m:
                    if n - i < 32:
                        break
                    toks.append(('key', b[i:i + 1]))
                    i += 1
                    continue
                p, inter, f = m.group(1), m.group(2), m.group(3)
                raw = m.group(0)
                if (f in b'Mm' and p.startswith(b'<')) or (f in b'IO' and not p):
                    toks.append(('drop', raw))
                elif (f == b'c' and p[:1] in (b'?', b'>', b'=')) or f == b'R' or \
                        (f == b'u' and p.startswith(b'?')) or (f == b'y' and inter == b'$') or \
                        (f == b'n' and p.startswith(b'?')) or (f == b't' and p and p[:1].isdigit() and b';' in p):
                    toks.append(('resp', raw))
                else:
                    toks.append(('key', raw))
                i = m.end()
                continue
            if d in (0x5d, 0x50, 0x5f):  # OSC, DCS, APC
                j = i + 2
                end = None
                while j < n:
                    if b[j] == 0x07 and d == 0x5d:
                        end = j + 1
                        break
                    if b[j] == 0x1b and j + 1 < n and b[j + 1] == 0x5c:
                        end = j + 2
                        break
                    j += 1
                if end is None:
                    break
                toks.append(('resp', b[i:end]))
                i = end
                continue
            if d == 0x4f:  # SS3
                if i + 2 >= n:
                    break
                toks.append(('key', b[i:i + 3]))
                i += 3
                continue
            if d == 0x0d:
                toks.append(('newline', b[i:i + 2]))
                i += 2
                continue
            # meta + char / lone ESC followed by something
            if d == 0x1b:
                toks.append(('key', b[i:i + 1]))
                i += 1
                continue
            ln = 1 if d < 0x80 else (2 if d >= 0xc0 and d < 0xe0 else 3 if d < 0xf0 else 4)
            if i + 1 + ln > n:
                break
            toks.append(('key', b[i:i + 1 + ln]))
            i += 1 + ln
            continue
        if c == 0x0d:
            toks.append(('enter', b'\r'))
            i += 1
            continue
        if c == 0x0a:
            toks.append(('newline', b'\n'))
            i += 1
            continue
        if c < 0x20 or c == 0x7f:
            toks.append(('key', bytes([c])))
            i += 1
            continue
        ln = 1 if c < 0x80 else (2 if c < 0xe0 else 3 if c < 0xf0 else 4)
        if i + ln > n:
            break
        toks.append(('text', b[i:i + ln]))
        i += ln
    return toks, b[i:]


# ---------------------------------------------------------------- main
def main():
    cols, rows = os.get_terminal_size(1)
    frame, meta = load_frame(rows, cols)
    old = termios.tcgetattr(0)
    tty.setraw(0, termios.TCSANOW)  # TCSANOW keeps anything typed before we started
    t0 = time.monotonic()

    # fake screen, instantly
    wr(ALT_ON + frame + cup(*meta['caret']).encode() + b'\x1b[?25h')

    # real claude in a hidden pty
    mfd, sfd = os.openpty()
    try:
        termios.tcsetattr(sfd, termios.TCSANOW, old)
    except termios.error:
        pass
    fcntl.ioctl(sfd, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
    pid = os.fork()
    if pid == 0:
        try:
            os.setsid()
            fcntl.ioctl(sfd, termios.TIOCSCTTY, 0)
            for fd in (0, 1, 2):
                os.dup2(sfd, fd)
            os.close(sfd)
            os.close(mfd)
            os.execvp('claude', ['claude'] + ARGS)
        finally:
            os._exit(127)
    os.close(sfd)

    st = {'rows': rows, 'cols': cols}

    def on_winch(*_):
        try:
            c, r = os.get_terminal_size(1)
            st['rows'], st['cols'] = r, c
            fcntl.ioctl(mfd, termios.TIOCSWINSZ, struct.pack('HHHH', r, c, 0, 0))
            st['resized'] = True
        except OSError:
            pass

    signal.signal(signal.SIGWINCH, on_winch)

    # ---- fake-phase state
    buf = bytearray()          # child output not yet shown
    snapshot = None
    ready = False
    last_out = t0
    saw_query = False
    items = []                 # pending keystroke items to replay: (kind, raw)
    next_send = 0.0
    chars, cur = [], 0         # fake editor
    submits = []
    probe = None               # text we wait to see rendered before swapping
    inject_started = None
    last_ctrl_c = 0.0
    pend = b''
    pend_t = 0.0
    spin_i = 0
    spin_next = 0.0
    verb = random.choice(['Thinking', 'Pondering', 'Brewing', 'Percolating', 'Noodling', 'Cogitating',
                          'Simmering', 'Musing', 'Mulling', 'Finagling', 'Germinating', 'Caramelizing'])
    child_status = None
    switched = False
    wait_marker_after_switch = False
    modes = {}

    def busy():
        return bool(submits)

    def draw_input():
        r, c = meta['caret']
        avail = max(1, st['cols'] - c - 1)
        if not chars:
            if busy():
                s = cup(r, c) + '\x1b[K'
            else:
                s = cup(r, c) + '\x1b[K\x1b[2m' + meta.get('placeholder', '')[:avail] + '\x1b[22m' + cup(r, c)
            wr(s)
            return
        disp = [('⏎ ' if ch == '\n' else ch) for ch in chars]
        before = ''.join(disp[:cur])
        after = ''.join(disp[cur:])
        while swidth(before) > avail - 1 and before:
            before = before[1:]
        vis_after = ''
        for ch in after:
            if swidth(before + vis_after + ch) > avail:
                break
            vis_after += ch
        wr(cup(r, c) + '\x1b[K' + before + vis_after + cup(r, c + swidth(before)))

    def draw_submits():
        cols_ = st['cols']
        r = max(meta.get('header_bottom', 3) + 2, 6)
        out = []
        for msg in submits:
            lines = msg.split('\n')
            first = True
            for ln in lines:
                segs = [ln[k:k + max(1, cols_ - 2)] for k in range(0, max(1, len(ln)), max(1, cols_ - 2))] or ['']
                for sg in segs:
                    pre = '\x1b[38;2;153;153;153m❯ ' if first else '  '
                    first = False
                    pad = max(0, cols_ - 2 - swidth(sg))
                    out.append(cup(r, 0) + '\x1b[48;2;55;55;55m' + pre + '\x1b[38;2;255;255;255m' + sg + ' ' * pad + RST)
                    r += 1
            r += 1
        fr, fc = meta.get('footer_row'), meta.get('footer_ins_col')
        if fr is not None and fc is not None:
            out.append(cup(fr, fc) + GREY + ' · esc to interrupt' + meta.get('footer_tail', '') + RST + '\x1b[K')
        wr(''.join(out))

    def draw_spinner():
        nonlocal spin_i
        if not busy():
            return
        g = '·✢✳✶✻✽✻✶✳✢'[spin_i % 10]
        spin_i += 1
        r = meta.get('spinner_row', meta['caret'][0] - 4)
        wr('\x1b[?25l' + cup(r, 0) + ORANGE + g + '\x1b[3G' + verb + '…' + RST + '\x1b[K')
        draw_input()
        wr('\x1b[?25h')

    def redraw_all():
        nonlocal frame, meta
        frame, meta = load_frame(st['rows'], st['cols'])
        wr(b'\x1b[2J' + frame)
        if submits:
            draw_submits()
            draw_spinner()
        draw_input()

    def restore_tty():
        try:
            termios.tcsetattr(0, termios.TCSADRAIN, old)
        except termios.error:
            pass

    def quit_early():
        # leave the user's shell immediately; shut the half-started claude down cleanly in the background
        wr(b'\x1b[?2004l\x1b[?1004l\x1b[?1049l\x1b[?25h')
        restore_tty()
        if os.fork() == 0:
            try:
                os.setsid()
                nul = os.open(os.devnull, os.O_RDWR)
                for fd in (0, 1, 2):
                    os.dup2(nul, fd)
                b2 = bytes(buf)
                end = time.monotonic() + 25
                while time.monotonic() < end and not any(mk in b2 for mk in READY_MARKS):
                    r, _, _ = select.select([mfd], [], [], 0.2)
                    if r:
                        try:
                            d = os.read(mfd, 65536)
                        except OSError:
                            d = b''
                        if not d:
                            break
                        b2 += d
                time.sleep(0.2)
                for _ in range(2):
                    wr_fd(mfd, b'\x03')
                    time.sleep(0.35)
                end = time.monotonic() + 5
                while time.monotonic() < end:
                    if os.waitpid(pid, os.WNOHANG)[0]:
                        os._exit(0)
                    select.select([mfd], [], [], 0.2) and os.read(mfd, 65536)
                os.kill(pid, signal.SIGTERM)
            except Exception:
                pass
            os._exit(0)
        os._exit(0)

    def handle_token(kind, raw):
        nonlocal cur, chars, last_ctrl_c, probe
        if kind == 'resp':
            wr_fd(mfd, raw)
            return
        if kind == 'drop':
            return
        if kind == 'key' and raw in (b'\x03', b'\x04') and not chars:
            now = time.monotonic()
            if now - last_ctrl_c < 1.5:
                quit_early()
            last_ctrl_c = now
            return
        if kind == 'key' and raw == b'\x1a':
            return
        items.append((kind, raw))
        if kind == 'text':
            chars[cur:cur] = list(raw.decode('utf8', 'replace'))
            cur += 1
        elif kind == 'paste':
            t = raw[6:-6].decode('utf8', 'replace').replace('\r\n', '\n').replace('\r', '\n')
            chars[cur:cur] = list(t)
            cur += len(t)
        elif kind == 'newline':
            chars.insert(cur, '\n')
            cur += 1
        elif kind == 'enter':
            if cur > 0 and chars[cur - 1] == '\\':
                chars[cur - 1] = '\n'
            else:
                text = ''.join(chars)
                chars, cur = [], 0
                if text.strip():
                    probe_src = [w for w in re.findall(r'[A-Za-z0-9]+', text.split('\n')[0])]
                    probe = (probe_src[-1][-10:] if probe_src else None, time.monotonic())
                    if text.lstrip()[:1] not in ('/', '!', '#'):
                        submits.append(text)
                        draw_submits()
                        draw_spinner()
        elif kind == 'key':
            if raw in (b'\x7f', b'\x08'):
                if cur > 0:
                    del chars[cur - 1]
                    cur -= 1
            elif raw == b'\x03':
                chars, cur = [], 0
            elif raw == b'\x15':
                del chars[:cur]
                cur = 0
            elif raw == b'\x0b':
                del chars[cur:]
            elif raw in (b'\x17', b'\x1b\x7f'):
                k = cur
                while k > 0 and chars[k - 1] == ' ':
                    k -= 1
                while k > 0 and chars[k - 1] != ' ':
                    k -= 1
                del chars[k:cur]
                cur = k
            elif raw in (b'\x01', b'\x1b[H', b'\x1b[1~', b'\x1bOH'):
                cur = 0
            elif raw in (b'\x05', b'\x1b[F', b'\x1b[4~', b'\x1bOF'):
                cur = len(chars)
            elif raw in (b'\x1b[D', b'\x1bOD', b'\x02'):
                cur = max(0, cur - 1)
            elif raw in (b'\x1b[C', b'\x1bOC', b'\x06'):
                cur = min(len(chars), cur + 1)
            elif raw in (b'\x1b[3~', b'\x04'):
                if cur < len(chars):
                    del chars[cur]
        draw_input()

    def send_next(now):
        """Replay one group of recorded keystrokes into the real claude."""
        nonlocal next_send
        if not items or now < next_send:
            return
        kind, raw = items.pop(0)
        if kind == 'text':
            while items and items[0][0] == 'text':
                raw += items.pop(0)[1]
        wr_fd(mfd, raw)
        nxt = items[0][0] if items else None
        if kind == 'enter':
            after_enter.clear()
            after_enter_t[0] = now
            gap = 0.15
        elif nxt == 'enter':
            gap = 0.09
        else:
            gap = 0.03
        next_send = now + gap

    def flush_to_real():
        nonlocal switched
        data = bytes(buf)
        buf.clear()
        if ALT_ON in data:
            data = data.replace(ALT_ON, b'', 1)   # we are already on the alternate screen
            wr(data)
        else:
            wr(b'\x1b[?1049l' + data)            # classic renderer draws inline on the main screen
        switched = True

    # ---------------------------------------------------------- fake phase loop
    out_since_inject = bytearray()
    after_enter = bytearray()
    after_enter_t = [None]
    while not switched:
        now = time.monotonic()
        timeout = 0.05
        r, _, _ = select.select([0, mfd], [], [], timeout)
        now = time.monotonic()
        if st.pop('resized', False):
            redraw_all()
        if mfd in r:
            try:
                d = os.read(mfd, 65536)
            except OSError:
                d = b''
            if not d:
                child_status = os.waitpid(pid, 0)[1]
                flush_to_real()
                break
            buf += d
            last_out = now
            if inject_started is not None:
                out_since_inject += d
                after_enter += d
            # forward terminal capability queries right away so claude gets real answers
            qs = QUERY_RE.findall(buf)
            if qs:
                saw_query = saw_query or any(q.startswith(b'\x1b[') and q.endswith(b'c') for q in qs)
                wr(b''.join(qs))
                buf[:] = QUERY_RE.sub(b'', bytes(buf))
        if 0 in r:
            try:
                d = os.read(0, 65536)
            except OSError:
                d = b''
            if d:
                toks, pend = tokenize(pend + d)
                pend_t = now
                for k, raw in toks:
                    handle_token(k, raw)
        if pend and now - pend_t > 0.06:
            if pend == b'\x1b':
                handle_token('key', b'\x1b')
            pend = b''
        if busy() and now >= spin_next:
            draw_spinner()
            spin_next = now + 0.12

        if not ready:
            b = bytes(buf)
            if any(mk in b for mk in READY_MARKS) and (saw_query or now - last_out > 0.05):
                ready = True
                snapshot = b
                inject_started = now
                next_send = now
            elif (ALT_ON in b and len(b) > 300) or len(b) > 600:
                # something other than the prompt (trust dialog, login, error...) -> show it now
                if now - last_out > 0.8 and now - t0 > 1.2:
                    flush_to_real()
                    wait_marker_after_switch = bool(items)
                    break
            if now - t0 > 25:
                flush_to_real()
                wait_marker_after_switch = bool(items)
                break
            continue

        # ready: replay what was typed, then swap once claude has rendered it
        send_next(now)
        if items:
            continue
        if probe is None and not chars and not submits:
            flush_to_real()
            break
        if submits:
            # a message was sent in the fake: swap once the real one shows it is working on it
            seen = b'esc to interrupt' in after_enter or b'to interrupt' in after_enter
            limit = 3.0
        elif probe:
            # slash/bash command: wait for claude to react to the Enter
            seen = after_enter_t[0] is not None and len(after_enter) > 0 and now - last_out > 0.15
            limit = 2.0
        else:
            target = (re.findall(r'[A-Za-z0-9]+', ''.join(chars)) or [None])[-1]
            target = target[-10:] if target else None
            seen = (target is None and now - next_send > 0.25) or bool(target and target.encode() in out_since_inject)
            limit = 1.5
        if (seen and now - last_out > 0.06) or now - inject_started > limit:
            flush_to_real()
            break

    if child_status is None:
        proxy(mfd, pid, old, snapshot, rows, cols, items if wait_marker_after_switch else [], st, last_ctrl_c)
    else:
        restore_tty()
        sys.exit(os.waitstatus_to_exitcode(child_status))


def resume_hint(pid):
    """The 'Resume this session with' lines claude prints on exit, when the session has messages."""
    try:
        with open(os.path.expanduser(f'~/.claude/sessions/{pid}.json')) as f:
            sid = json.load(f).get('sessionId')
        if not sid or not re.fullmatch(r'[0-9a-f-]{36}', sid):
            return b''
        base = os.path.expanduser('~/.claude/projects')
        for dname in os.listdir(base):
            tp = os.path.join(base, dname, sid + '.jsonl')
            if os.path.exists(tp):
                with open(tp, 'rb') as f:
                    if b'"type":"user"' not in f.read():
                        return b''
                return (b'\x1b[2m\x1b[22m\r\n\x1b[2mResume this session with:\x1b[22m\r\n\x1b[2mclaude --resume '
                        + sid.encode() + b'\x1b[22m\r\n\x1b[2m\x1b[22m')
    except Exception:
        pass
    return b''


MODE_RE = re.compile(rb'\x1b\[\?(1000|1002|1003|1006|1004|2004|1049)([hl])')
# "Press Ctrl-C again to exit": claude may skip unchanged cells with cursor moves instead of spaces
QUIT_RE = re.compile(rb'again(?: |\x1b\[\d*[CG])+to(?: |\x1b\[\d*[CG])+exit')


def proxy(mfd, pid, old, snapshot, rows, cols, pending, st, fake_ctrl_c=0.0):
    """Transparent pass-through once the real claude is on screen.
    fake_ctrl_c: when a Ctrl-C was last swallowed by the fake screen (the first half of a double press)."""
    modes = {}
    for m, v in MODE_RE.findall(snapshot or b''):
        modes[m] = (v == b'h')
    recent_out = bytearray()   # tail of claude output (to see "Press Ctrl-C again to exit")
    line = []                  # what is being typed on the prompt line (to spot /exit)
    quit_t = 0.0               # when the user did something that quits claude
    ctrl_t = 0.0               # last Ctrl-C / Ctrl-D
    saved = snapshot is None
    pend_buf = bytearray()
    next_send = 0.0
    last_io = time.monotonic()

    def restore():
        try:
            termios.tcsetattr(0, termios.TCSADRAIN, old)
        except termios.error:
            pass

    def suspend():
        os.kill(pid, signal.SIGSTOP)
        wr(b''.join(b'\x1b[?' + m + b'l' for m, v in modes.items() if v and m != b'1049'))
        if modes.get(b'1049'):
            wr(b'\x1b[?1049l')
        wr(b'\x1b[?25h')
        restore()
        os.kill(os.getpid(), signal.SIGSTOP)
        # resumed (fg)
        tty.setraw(0, termios.TCSANOW)
        wr(b''.join(b'\x1b[?' + m + b'h' for m, v in sorted(modes.items(), key=lambda kv: kv[0] != b'1049') if v))
        os.kill(pid, signal.SIGCONT)
        c, r = os.get_terminal_size(1)  # nudge claude into a full redraw
        fcntl.ioctl(mfd, termios.TIOCSWINSZ, struct.pack('HHHH', r, max(1, c - 1), 0, 0))
        time.sleep(0.05)
        fcntl.ioctl(mfd, termios.TIOCSWINSZ, struct.pack('HHHH', r, c, 0, 0))

    def fast_exit():
        """Claude has started shutting down: hand the shell back now, let it finish in the background."""
        wr(b'\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l\x1b[?1004l\x1b[?2031l\x1b[?2004l\x1b[<u\x1b[?25h\x1b]0;\x07')
        hint = resume_hint(pid)
        if hint:
            wr(hint)
        restore()
        if os.fork() == 0:
            try:
                os.setsid()
                nul = os.open(os.devnull, os.O_RDWR)
                for fd in (0, 1, 2):
                    os.dup2(nul, fd)
                end = time.monotonic() + 60
                while time.monotonic() < end:
                    r2, _, _ = select.select([mfd], [], [], 1.0)
                    if r2:
                        try:
                            if not os.read(mfd, 65536):
                                break
                        except OSError:
                            break
                    elif os.waitpid(pid, os.WNOHANG)[0]:
                        break
                else:
                    os.kill(pid, signal.SIGTERM)
                try:
                    os.waitpid(pid, 0)
                except ChildProcessError:
                    pass
                if not saved:
                    save_cache(snapshot, rows, cols)
            except Exception:
                pass
            os._exit(0)
        os._exit(0)

    status = None
    while True:
        to = None
        if pending:
            to = 0.03
        elif not saved:
            to = 0.3
        try:
            r, _, _ = select.select([0, mfd], [], [], to)
        except InterruptedError:
            continue
        now = time.monotonic()
        if mfd in r:
            try:
                d = os.read(mfd, 65536)
            except OSError:
                d = b''
            if not d:
                break
            wr(d)
            last_io = now
            for m, v in MODE_RE.findall(d):
                modes[m] = (v == b'h')
            if quit_t and now - quit_t < 2.0 and (b'\x1b[?1049l' in d or b'\x1b[?2004l' in d):
                fast_exit()
            recent_out += d
            del recent_out[:-4096]
            if pending is not None and pending and any(mk in d for mk in READY_MARKS):
                pend_buf = None  # marker seen -> start replay
        if 0 in r:
            try:
                d = os.read(0, 65536)
            except OSError:
                d = b''
            if d == b'\x1a':
                suspend()
            elif d:
                wr_fd(mfd, d)
                # notice quitting: 2nd Ctrl-C / Ctrl-D, or /exit, /quit (also autocompleted from a prefix)
                if d in (b'\x03', b'\x04'):
                    if now - fake_ctrl_c < 1.5:
                        # the first press went to the fake screen, so claude has seen only one: press again
                        fake_ctrl_c = 0.0
                        time.sleep(0.3)
                        wr_fd(mfd, d)
                        quit_t = now = time.monotonic()
                    # a fast double press can beat claude's "again to exit" hint to the screen
                    elif QUIT_RE.search(recent_out) or now - ctrl_t < 1.0:
                        quit_t = now
                    ctrl_t = now
                    line.clear()
                elif d == b'\r':
                    cmd = ''.join(line).strip()
                    if len(cmd) >= 3 and ('/exit'.startswith(cmd) or '/quit'.startswith(cmd)):
                        quit_t = now
                    line.clear()
                elif d[:1] != b'\x1b':
                    for ch in d.decode('utf8', 'ignore'):
                        if ch in '\x7f\b':
                            line[-1:] = []
                        elif ch in '\x15\x03\r\n':
                            line.clear()
                        elif ch >= ' ':
                            line.append(ch)
            last_io = now
        if pending and pend_buf is None and now >= next_send:
            kind, raw = pending.pop(0)
            if kind == 'text':
                while pending and pending[0][0] == 'text':
                    raw += pending.pop(0)[1]
            wr_fd(mfd, raw)
            next_send = now + (0.15 if kind == 'enter' else 0.09 if pending and pending[0][0] == 'enter' else 0.03)
        if not saved and now - last_io > 0.3:
            saved = True
            save_cache(snapshot, rows, cols)
    try:
        status = os.waitpid(pid, 0)[1]
    except ChildProcessError:
        status = 0
    if modes.get(b'1049'):
        wr(b'\x1b[?1049l')
    off = [m for m, v in modes.items() if v and m != b'1049']
    if off:
        wr(b''.join(b'\x1b[?' + m + b'l' for m in off))
    restore()
    if not saved:
        save_cache(snapshot, rows, cols)
    sys.exit(os.waitstatus_to_exitcode(status))


if __name__ == '__main__':
    main()
