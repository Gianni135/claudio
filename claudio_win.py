#!/usr/bin/env python3
"""claudio for Windows: instant-feeling launcher for Claude Code.

The same trick as claudio.py, built on the Windows pseudo console (ConPTY) instead of a
Unix pty. It shows a pixel-identical fake Claude screen immediately (cached from the
last real launch) and lets you type and even send while the real `claude` boots
invisibly in a pseudo console. When the real one is ready, your keystrokes are replayed
into it, and once it has rendered them the real screen is swapped in with a single
write. After that it is a transparent pass-through.

On quit, the shell comes back as soon as Claude restores the screen; a detached helper
process keeps the pseudo console alive so Claude can finish shutting down.

Standard library only. Needs Windows 10 1809+ (Windows 11 recommended) and a VT
terminal such as Windows Terminal. Set CLAUDIO_OFF=1 to bypass the trick.
"""
import os, sys, re, time, json, hashlib, random, unicodedata, threading, queue, codecs, ctypes
from ctypes import wintypes as wt

ARGS = sys.argv[1:]
CACHE = os.path.join(os.environ.get('LOCALAPPDATA') or os.path.expanduser('~'), 'claudio', 'cache')
SAFE_FLAGS = {'--dangerously-skip-permissions', '--chrome', '--no-chrome', '--verbose', '--ide'}
SAFE_VALUE_FLAGS = {'--model', '--permission-mode', '--add-dir', '--agent', '--settings', '--mcp-config',
                    '--append-system-prompt', '--fallback-model', '--effort', '--plugin-dir'}


def qarg(a):
    """Quote one argument for a Windows command line (MS C runtime rules)."""
    if a and not re.search(r'[\s"]', a):
        return a
    out, bs = ['"'], 0
    for ch in a:
        if ch == '\\':
            bs += 1
            continue
        if ch == '"':
            out.append('\\' * (bs * 2 + 1) + '"')
        else:
            out.append('\\' * bs + ch)
        bs = 0
    out.append('\\' * (bs * 2) + '"')
    return ''.join(out)


def find_claude():
    """Path of the real claude executable (CLAUDIO_CLAUDE overrides)."""
    p = os.environ.get('CLAUDIO_CLAUDE')
    if p:
        return p
    for d in os.environ.get('PATH', '').split(os.pathsep):
        if not d:
            continue
        exe = os.path.join(d, 'claude.exe')
        if os.path.isfile(exe):
            return exe
        cmd = os.path.join(d, 'claude.cmd')
        if os.path.isfile(cmd):
            # npm shim: run the native binary it points at directly
            exe = os.path.join(d, 'node_modules', '@anthropic-ai', 'claude-code', 'bin', 'claude.exe')
            return exe if os.path.isfile(exe) else cmd
    return None


CLAUDE = find_claude()


def claude_cmdline(args):
    if CLAUDE and CLAUDE.lower().endswith(('.cmd', '.bat')):
        return 'cmd.exe /d /c ' + ' '.join(qarg(a) for a in [CLAUDE] + args)
    return ' '.join(qarg(a) for a in [CLAUDE or 'claude.exe'] + args)


def passthrough():
    import subprocess, signal
    signal.signal(signal.SIGINT, signal.SIG_IGN)
    try:
        if CLAUDE:
            rc = subprocess.call([CLAUDE] + ARGS)
        else:
            rc = subprocess.call('claude ' + ' '.join(qarg(a) for a in ARGS), shell=True)
    except OSError as e:
        sys.stderr.write(f'claudio: cannot run claude: {e}\n')
        rc = 127
    sys.exit(rc)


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


# ---------------------------------------------------------------- Win32 API
k32 = ctypes.WinDLL('kernel32', use_last_error=True)
H = wt.HANDLE


class COORD(ctypes.Structure):
    _fields_ = [('X', wt.SHORT), ('Y', wt.SHORT)]


class STARTUPINFOW(ctypes.Structure):
    _fields_ = [('cb', wt.DWORD), ('lpReserved', wt.LPWSTR), ('lpDesktop', wt.LPWSTR), ('lpTitle', wt.LPWSTR),
                ('dwX', wt.DWORD), ('dwY', wt.DWORD), ('dwXSize', wt.DWORD), ('dwYSize', wt.DWORD),
                ('dwXCountChars', wt.DWORD), ('dwYCountChars', wt.DWORD), ('dwFillAttribute', wt.DWORD),
                ('dwFlags', wt.DWORD), ('wShowWindow', wt.WORD), ('cbReserved2', wt.WORD),
                ('lpReserved2', ctypes.c_void_p), ('hStdInput', H), ('hStdOutput', H), ('hStdError', H)]


class STARTUPINFOEXW(ctypes.Structure):
    _fields_ = [('StartupInfo', STARTUPINFOW), ('lpAttributeList', ctypes.c_void_p)]


class PROCESS_INFORMATION(ctypes.Structure):
    _fields_ = [('hProcess', H), ('hThread', H), ('dwProcessId', wt.DWORD), ('dwThreadId', wt.DWORD)]


class PSEUDOCONSOLE(ctypes.Structure):
    # what an HPCON points at (conpty.cpp in microsoft/terminal); validated before use
    _fields_ = [('hSignal', H), ('hPtyReference', H), ('hConPtyProcess', H)]


def _fn(name, res, *args):
    f = getattr(k32, name)
    f.restype = res
    f.argtypes = list(args)
    return f


LPDW = ctypes.POINTER(wt.DWORD)
GetStdHandle = _fn('GetStdHandle', H, wt.DWORD)
GetConsoleMode = _fn('GetConsoleMode', wt.BOOL, H, LPDW)
SetConsoleMode = _fn('SetConsoleMode', wt.BOOL, H, wt.DWORD)
SetConsoleCtrlHandler = _fn('SetConsoleCtrlHandler', wt.BOOL, ctypes.c_void_p, wt.BOOL)
ReadConsoleW = _fn('ReadConsoleW', wt.BOOL, H, ctypes.c_void_p, wt.DWORD, LPDW, ctypes.c_void_p)
WriteConsoleW = _fn('WriteConsoleW', wt.BOOL, H, ctypes.c_void_p, wt.DWORD, LPDW, ctypes.c_void_p)
CreatePipe = _fn('CreatePipe', wt.BOOL, ctypes.POINTER(H), ctypes.POINTER(H), ctypes.c_void_p, wt.DWORD)
ReadFile = _fn('ReadFile', wt.BOOL, H, ctypes.c_void_p, wt.DWORD, LPDW, ctypes.c_void_p)
WriteFile = _fn('WriteFile', wt.BOOL, H, ctypes.c_void_p, wt.DWORD, LPDW, ctypes.c_void_p)
CloseHandle = _fn('CloseHandle', wt.BOOL, H)
CreatePseudoConsole = _fn('CreatePseudoConsole', ctypes.c_long, COORD, H, H, wt.DWORD, ctypes.POINTER(H))
ResizePseudoConsole = _fn('ResizePseudoConsole', ctypes.c_long, H, COORD)
ClosePseudoConsole = _fn('ClosePseudoConsole', None, H)
InitializeProcThreadAttributeList = _fn('InitializeProcThreadAttributeList', wt.BOOL, ctypes.c_void_p, wt.DWORD,
                                        wt.DWORD, ctypes.POINTER(ctypes.c_size_t))
UpdateProcThreadAttribute = _fn('UpdateProcThreadAttribute', wt.BOOL, ctypes.c_void_p, wt.DWORD, ctypes.c_size_t,
                                ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p, ctypes.c_void_p)
CreateProcessW = _fn('CreateProcessW', wt.BOOL, wt.LPCWSTR, wt.LPWSTR, ctypes.c_void_p, ctypes.c_void_p, wt.BOOL,
                     wt.DWORD, ctypes.c_void_p, wt.LPCWSTR, ctypes.POINTER(STARTUPINFOEXW),
                     ctypes.POINTER(PROCESS_INFORMATION))
WaitForSingleObject = _fn('WaitForSingleObject', wt.DWORD, H, wt.DWORD)
GetExitCodeProcess = _fn('GetExitCodeProcess', wt.BOOL, H, LPDW)
TerminateProcess = _fn('TerminateProcess', wt.BOOL, H, wt.UINT)
GetProcessId = _fn('GetProcessId', wt.DWORD, H)
QueryFullProcessImageNameW = _fn('QueryFullProcessImageNameW', wt.BOOL, H, wt.DWORD, wt.LPWSTR, LPDW)

PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE = 0x20016
EXTENDED_STARTUPINFO_PRESENT = 0x80000
CREATE_UNICODE_ENVIRONMENT = 0x400
STARTF_USESTDHANDLES = 0x100
INFINITE = 0xFFFFFFFF


def pipe_write(h, b):
    b = bytes(b)
    n = wt.DWORD()
    off = 0
    while off < len(b):
        if not WriteFile(h, b[off:], len(b) - off, ctypes.byref(n), None):
            return False
        off += n.value
    return True


def pipe_reader(h, put):
    buf = ctypes.create_string_buffer(65536)
    n = wt.DWORD()
    while ReadFile(h, buf, 65536, ctypes.byref(n), None) and n.value:
        put(buf.raw[:n.value])


class Pty:
    """claude running in a Windows pseudo console."""

    def __init__(s, cmdline, rows, cols):
        in_r, in_w, out_r, out_w = H(), H(), H(), H()
        if not (CreatePipe(ctypes.byref(in_r), ctypes.byref(in_w), None, 0) and
                CreatePipe(ctypes.byref(out_r), ctypes.byref(out_w), None, 0)):
            raise ctypes.WinError(ctypes.get_last_error())
        hpc = H()
        hr = CreatePseudoConsole(COORD(cols, rows), in_r, out_w, 0, ctypes.byref(hpc))
        if hr != 0:
            raise OSError(f'CreatePseudoConsole failed: 0x{hr & 0xffffffff:08x}')
        size = ctypes.c_size_t()
        InitializeProcThreadAttributeList(None, 1, 0, ctypes.byref(size))
        s._attrs = ctypes.create_string_buffer(size.value)
        if not (InitializeProcThreadAttributeList(s._attrs, 1, 0, ctypes.byref(size)) and
                UpdateProcThreadAttribute(s._attrs, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, hpc,
                                          ctypes.sizeof(H), None, None)):
            raise ctypes.WinError(ctypes.get_last_error())
        si = STARTUPINFOEXW()
        si.StartupInfo.cb = ctypes.sizeof(STARTUPINFOEXW)
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES  # null std handles: use the pseudo console
        si.lpAttributeList = ctypes.cast(s._attrs, ctypes.c_void_p)
        pi = PROCESS_INFORMATION()
        if not CreateProcessW(None, ctypes.create_unicode_buffer(cmdline), None, None, False,
                              EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT, None, None,
                              ctypes.byref(si), ctypes.byref(pi)):
            err = ctypes.get_last_error()
            ClosePseudoConsole(hpc)
            raise ctypes.WinError(err)
        CloseHandle(pi.hThread)
        CloseHandle(in_r)
        CloseHandle(out_w)
        s.hpc, s.hproc, s.pid = hpc.value, pi.hProcess, pi.dwProcessId
        s.inw, s.outr = in_w.value, out_r.value
        s._closed = False

    def write(s, b):
        if b:
            pipe_write(s.inw, b)

    def resize(s, rows, cols):
        ResizePseudoConsole(s.hpc, COORD(cols, rows))

    def start(s, q):
        def rd():
            pipe_reader(s.outr, lambda d: q.put(('out', d)))
            q.put(('eof', None))

        def wait():
            WaitForSingleObject(s.hproc, INFINITE)
            q.put(('exit', None))

        threading.Thread(target=rd, daemon=True).start()
        threading.Thread(target=wait, daemon=True).start()

    def close_soon(s):
        """claude has exited: shut the pseudo console down so the output pipe reaches EOF."""
        if s._closed:
            return
        s._closed = True

        def go():
            time.sleep(0.05)
            ClosePseudoConsole(s.hpc)

        threading.Thread(target=go, daemon=True).start()

    def exit_code(s):
        c = wt.DWORD()
        return c.value if GetExitCodeProcess(s.hproc, ctypes.byref(c)) else 1

    def conpty_handles(s):
        """The handles that keep the pseudo console alive, or None if they don't look right."""
        try:
            pc = PSEUDOCONSOLE.from_address(s.hpc)
            hs = [pc.hSignal, pc.hPtyReference, pc.hConPtyProcess]
            if not all(hs) or not GetProcessId(hs[2]):
                return None
            buf = ctypes.create_unicode_buffer(1024)
            n = wt.DWORD(1024)
            if not QueryFullProcessImageNameW(hs[2], 0, buf, ctypes.byref(n)):
                return None
            if os.path.basename(buf.value).lower() not in ('conhost.exe', 'openconsole.exe'):
                return None
            return [int(h) for h in hs]
        except Exception:
            return None


def detach(pty, mode):
    """Hand the running claude to a detached helper process, so this one can exit right away."""
    hs = pty.conpty_handles()
    if not hs:
        return False
    try:
        import subprocess
        handles = [int(pty.hproc), pty.outr, pty.inw] + hs
        for h in handles:
            os.set_handle_inheritable(h, True)
        si = subprocess.STARTUPINFO(lpAttributeList={'handle_list': handles})
        subprocess.Popen([sys.executable, '-I', '-S', os.path.abspath(__file__), '--claudio-reaper', mode] +
                         [str(h) for h in handles],
                         stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                         close_fds=True, startupinfo=si,
                         creationflags=0x00000008 | 0x00000200)  # DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
        return True
    except Exception:
        return False


# ---------------------------------------------------------------- terminal helpers
STDIN, STDOUT = GetStdHandle(-10 & 0xFFFFFFFF), GetStdHandle(-11 & 0xFFFFFFFF)
_dec = codecs.getincrementaldecoder('utf-8')('replace')


def wr(b):
    s = b if isinstance(b, str) else _dec.decode(bytes(b))
    if not s:
        return
    buf = ctypes.create_unicode_buffer(s)
    total, off, n = len(buf) - 1, 0, wt.DWORD()
    while off < total:
        if not WriteConsoleW(STDOUT, ctypes.byref(buf, off * 2), min(total - off, 16384), ctypes.byref(n), None) \
                or not n.value:
            return
        off += n.value


def console_mode(h):
    m = wt.DWORD()
    return m.value if GetConsoleMode(h, ctypes.byref(m)) else None


CON = {}


def console_raw():
    CON['in'], CON['out'] = console_mode(STDIN), console_mode(STDOUT)
    SetConsoleMode(STDIN, 0x0200 | 0x0080)  # VT input only (no line/echo/processed input), extended flags
    # processed output, wrap at EOL, VT processing, no auto CR on LF
    SetConsoleMode(STDOUT, (CON['out'] or 0) | 0x1 | 0x2 | 0x4 | 0x8)
    SetConsoleCtrlHandler(None, True)


def console_restore():
    if CON.get('in') is not None:
        SetConsoleMode(STDIN, CON['in'])
    if CON.get('out') is not None:
        SetConsoleMode(STDOUT, CON['out'])


def stdin_reader(q):
    buf = ctypes.create_unicode_buffer(4096)
    n = wt.DWORD()
    hi = ''
    while True:
        if not ReadConsoleW(STDIN, buf, 4096, ctypes.byref(n), None):
            time.sleep(0.05)
            continue
        s = hi + buf[:n.value]
        hi = ''
        if s and '\ud800' <= s[-1] <= '\udbff':
            hi, s = s[-1], s[:-1]
        if s:
            q.put(('in', s.encode('utf-16-le', 'surrogatepass').decode('utf-16-le', 'replace').encode('utf-8')))


def poll(q, timeout):
    evs = []
    try:
        evs.append(q.get(timeout=timeout))
    except queue.Empty:
        return evs
    while True:
        try:
            evs.append(q.get_nowait())
        except queue.Empty:
            return evs


def term_size():
    try:
        s = os.get_terminal_size(1)
        return s.columns, s.lines
    except OSError:
        return 120, 30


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

# ConPTY renders runs of blank cells as cursor-forward moves: undo that before looking for text
CUF_RE = re.compile(rb'\x1b\[(\d*)C')


def plain(b):
    return CUF_RE.sub(lambda m: b' ' * min(int(m.group(1) or 1), 512), bytes(b))


# "Press Ctrl-C again to exit": claude may also jump to a column (CSI n G) instead of writing a space
QUIT_RE = re.compile(rb'again(?: |\x1b\[\d*G)+to(?: |\x1b\[\d*G)+exit')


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
# keyboard protocol switches (kitty, modifyOtherKeys): the fake editor wants plain keys
KBD_RE = re.compile(rb'\x1b\[(?:[<>=][0-9;]*u|>4;?[0-9]*m)')
# ConPTY asks its terminal for win32-input-mode; we feed it plain VT input instead
W32IN_RE = re.compile(rb'\x1b\[\?9001[hl]')
ALT_ON = b'\x1b[?1049h'
ALT_OFF = b'\x1b[?1049l'
READY_MARKS = (b'shift+tab', b'for shortcuts')


def ready_in(b):
    p = plain(b)
    return any(mk in p for mk in READY_MARKS)


def cwd_disp(p):
    return p  # Claude Code on Windows shows the full path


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
        if not snapshot or ALT_ON not in snapshot:
            return  # only cache the fullscreen renderer
        meta = analyse(snapshot, rows, cols)
        if not meta:
            return
        os.makedirs(CACHE, exist_ok=True)
        frame = KBD_RE.sub(b'', MOUSE_RE.sub(b'', snapshot.replace(ALT_ON, b'', 1)))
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
        with open(os.path.join(os.path.dirname(os.path.dirname(CLAUDE)), 'package.json')) as f:
            return json.load(f).get('version', '')
    except Exception:
        return ''


def synth(rows, cols):
    """Fallback fake frame when no cached frame for this terminal size exists."""
    try:
        with open(os.path.join(CACHE, 'template.json')) as f:
            t = json.load(f)
    except Exception:
        t = {}
    cwd = os.getcwd()
    hl = list(t.get('header_lines') or ['', ' ▐▛███▜▌   Claude Code v' + claude_version(), '▝▜█████▛▘', '  ▘▘ ▝▝    ' + cwd])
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
RESET_MODES = b'\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l\x1b[?1004l\x1b[?2031l\x1b[?2004l\x1b[<u\x1b[>4m\x1b[?25h'


def main():
    cols, rows = term_size()
    frame, meta = load_frame(rows, cols)
    console_raw()
    t0 = time.monotonic()

    # fake screen, instantly
    wr(ALT_ON + frame + cup(*meta['caret']).encode() + b'\x1b[?25h')

    # real claude in a hidden pseudo console
    try:
        pty = Pty(claude_cmdline(ARGS), rows, cols)
    except OSError:
        wr(ALT_OFF + b'\x1b[?2004l\x1b[?1004l\x1b[?25h')
        console_restore()
        passthrough()
    q = queue.Queue()
    pty.start(q)
    threading.Thread(target=stdin_reader, args=(q,), daemon=True).start()

    st = {'rows': rows, 'cols': cols}

    def check_resize():
        c, r = term_size()
        if (r, c) == (st['rows'], st['cols']):
            return False
        st['rows'], st['cols'] = r, c
        pty.resize(r, c)
        return True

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
    switched = False
    dead = False
    exited_t = None
    wait_marker_after_switch = False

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

    def quit_early():
        # leave the user's shell immediately; shut the half-started claude down cleanly in the background
        wr(b'\x1b[?2004l\x1b[?1004l\x1b[?1049l\x1b[?25h')
        console_restore()
        if not detach(pty, 'quit-ready' if ready else 'quit'):
            TerminateProcess(pty.hproc, 1)  # nothing to hand over to: it hasn't done anything yet
        os._exit(0)

    def handle_token(kind, raw):
        nonlocal cur, chars, last_ctrl_c, probe
        if kind == 'resp':
            pty.write(raw)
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
        pty.write(raw)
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
            flushed[0] = data
            wr(data.replace(ALT_ON, b'', 1))      # we are already on the alternate screen
        else:
            flushed[0] = ALT_OFF + data           # something drawn inline on the main screen (trust dialog...)
            wr(flushed[0])
        switched = True

    # ---------------------------------------------------------- fake phase loop
    out_since_inject = bytearray()
    after_enter = bytearray()
    after_enter_t = [None]
    flushed = [b'']
    while not switched:
        evs = poll(q, 0.05)
        now = time.monotonic()
        if check_resize():
            redraw_all()
        for k, d in evs:
            if k == 'out':
                d = W32IN_RE.sub(b'', d)
                buf += d
                last_out = now
                if inject_started is not None:
                    out_since_inject += d
                    after_enter += d
                # forward terminal capability queries right away so claude gets real answers
                qs = QUERY_RE.findall(buf)
                if qs:
                    saw_query = saw_query or any(x.startswith(b'\x1b[') and x.endswith(b'c') for x in qs)
                    wr(b''.join(qs))
                    buf[:] = QUERY_RE.sub(b'', bytes(buf))
            elif k == 'in':
                toks, pend = tokenize(pend + d)
                pend_t = now
                for kind, raw in toks:
                    handle_token(kind, raw)
            elif k == 'exit':
                exited_t = exited_t or now
                pty.close_soon()
            elif k == 'eof':
                dead = True
        if dead or (exited_t and now - exited_t > 1.5):
            flush_to_real()
            break
        if pend and now - pend_t > 0.06:
            if pend == b'\x1b':
                handle_token('key', b'\x1b')
            pend = b''
        if busy() and now >= spin_next:
            draw_spinner()
            spin_next = now + 0.12

        if not ready:
            b = bytes(buf)
            if ready_in(b) and (saw_query or now - last_out > 0.05):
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
            seen = b'to interrupt' in plain(after_enter)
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

    # terminal modes now in effect: the fake screen's, then whatever the real output switched
    modes = {b'1049': True, b'2004': True, b'1004': True}
    for m, v in MODE_RE.findall(flushed[0]):
        modes[m] = (v == b'h')
    if dead or exited_t:
        finish(pty, q, modes, None, True, eof=dead)
    proxy(pty, q, modes, snapshot, rows, cols, items if wait_marker_after_switch else [], st, check_resize,
          last_ctrl_c)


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
KEEP_RE = re.compile(rb'\x1b\[\?[0-9;]*[hl]|\x1b\[[<>=][0-9;]*[um]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)')
ANYSEQ_RE = re.compile(rb'\x1b\[[\x30-\x3f]*[\x20-\x2f]*[\x40-\x7e]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b.')


def is_blank(b):
    """True if this output draws nothing but empty space (or claude's own resume hint)."""
    t = ANYSEQ_RE.sub(b'', bytes(b))
    t = re.sub(rb'Resume this session with:|claude --resume [0-9a-f-]+', b'', t)
    return not t.strip(b' \r\n\t')


def finish(pty, q, modes, held, saved, snapshot=None, rows=0, cols=0, eof=False):
    """claude has exited: show its last output, put the terminal back and leave with its exit code."""
    pty.close_soon()
    end = time.monotonic() + 1.5
    while not eof and time.monotonic() < end:
        for k, d in poll(q, 0.1):
            if k == 'eof':
                eof = True
            elif k == 'out' and held is None:
                d = W32IN_RE.sub(b'', d)
                j = d.find(ALT_OFF)
                if j >= 0:
                    d, held = d[:j + len(ALT_OFF)], bytearray()
                wr(d)
                for m, v in MODE_RE.findall(d):
                    modes[m] = (v == b'h')
    if modes.get(b'1049'):
        wr(ALT_OFF)
    off = [m for m, v in modes.items() if v and m != b'1049']
    if off:
        wr(b''.join(b'\x1b[?' + m + b'l' for m in off))
    if held is not None:
        wr(resume_hint(pty.pid))  # we swallowed claude's own (it would land at the top of the screen)
    wr(b'\x1b[?25h')
    console_restore()
    if not saved:
        save_cache(snapshot, rows, cols)
    sys.exit(pty.exit_code())


def proxy(pty, q, modes, snapshot, rows, cols, pending, st, check_resize, fake_ctrl_c=0.0):
    """Transparent pass-through once the real claude is on screen.
    fake_ctrl_c: when a Ctrl-C was last swallowed by the fake screen (the first half of a double press)."""
    recent_out = bytearray()   # tail of claude output (to see "Press Ctrl-C again to exit")
    line = []                  # what is being typed on the prompt line (to spot /exit)
    quit_t = 0.0               # when the user did something that quits claude
    ctrl_t = 0.0               # last Ctrl-C / Ctrl-D
    saved = snapshot is None
    pend_buf = bytearray()
    next_send = 0.0
    last_io = time.monotonic()
    held = None               # output held back after claude left the alternate screen
    held_t = 0.0

    def fast_exit():
        """Claude has started shutting down: hand the shell back now, let it finish in the background."""
        wr(RESET_MODES + b'\x1b]0;\x07')
        wr(resume_hint(pty.pid))
        console_restore()
        if not saved:
            save_cache(snapshot, rows, cols)
        if detach(pty, 'drain'):
            os._exit(0)
        # no helper: wait for claude here, out of sight
        end = time.monotonic() + 60
        while time.monotonic() < end:
            if any(k == 'exit' for k, _ in poll(q, 0.2)):
                break
        os._exit(0)

    while True:
        if pending:
            to = 0.03
        elif held is not None:
            to = 0.1
        else:
            to = 0.3 if not saved else 0.25
        evs = poll(q, to)
        now = time.monotonic()
        check_resize()
        for k, d in evs:
            if k == 'out':
                d = W32IN_RE.sub(b'', d)
                for m, v in MODE_RE.findall(d):
                    modes[m] = (v == b'h')
                last_io = now
                recent_out += d
                del recent_out[:-4096]
                if quit_t and now - quit_t < 2.0 and (ALT_OFF in d or b'\x1b[?2004l' in d):
                    j = d.find(ALT_OFF)
                    wr(d[:j + len(ALT_OFF)] if j >= 0 else d)
                    fast_exit()
                if held is not None:
                    held += d
                else:
                    j = d.find(ALT_OFF)
                    if j >= 0:
                        # claude left fullscreen: whatever ConPTY paints next lands on the user's shell screen
                        wr(d[:j + len(ALT_OFF)])
                        held, held_t = bytearray(d[j + len(ALT_OFF):]), now
                    else:
                        wr(d)
                if pending and ready_in(d):
                    pend_buf = None  # marker seen -> start replay
            elif k == 'in':
                pty.write(d)
                # notice quitting: 2nd Ctrl-C / Ctrl-D, or /exit, /quit (also autocompleted from a prefix)
                if d in (b'\x03', b'\x04', b'\x1b[99;5u', b'\x1b[100;5u'):
                    if now - fake_ctrl_c < 1.5:
                        # the first press went to the fake screen, so claude has seen only one: press again
                        fake_ctrl_c = 0.0
                        time.sleep(0.3)
                        pty.write(d)
                        quit_t = now = time.monotonic()
                    # a fast double press can beat claude's "again to exit" hint to the screen
                    elif QUIT_RE.search(plain(recent_out)) or now - ctrl_t < 1.0:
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
            elif k in ('exit', 'eof'):
                finish(pty, q, modes, held, saved, snapshot, rows, cols, eof=(k == 'eof'))
        if held is not None and now - held_t > 0.6:
            if ALT_ON in held or not is_blank(held):
                wr(held)  # still running and drawing (an external editor, say): show it
                held = None
            else:
                wr(b''.join(KEEP_RE.findall(held)))
                held = bytearray()
        if pending and pend_buf is None and now >= next_send:
            kind, raw = pending.pop(0)
            if kind == 'text':
                while pending and pending[0][0] == 'text':
                    raw += pending.pop(0)[1]
            pty.write(raw)
            next_send = now + (0.15 if kind == 'enter' else 0.09 if pending and pending[0][0] == 'enter' else 0.03)
        if not saved and now - last_io > 0.3:
            saved = True
            save_cache(snapshot, rows, cols)


# ---------------------------------------------------------------- background helper
def reaper(mode, hs):
    """Runs detached after claudio has returned the shell: lets claude shut down, then closes its console."""
    hproc, outr, inw, hsig, _href, hcon = hs
    seen = threading.Event()
    tail = bytearray()

    def got(d):
        if not seen.is_set():
            tail.extend(d)
            if ready_in(tail):
                seen.set()
            del tail[:-16384]

    threading.Thread(target=pipe_reader, args=(outr, got), daemon=True).start()
    if mode.startswith('quit'):
        if mode == 'quit':
            end = time.monotonic() + 25
            while time.monotonic() < end and not seen.is_set():
                if WaitForSingleObject(hproc, 200) == 0:
                    break
        if WaitForSingleObject(hproc, 0) != 0:
            time.sleep(0.2)
            for _ in range(2):
                pipe_write(inw, b'\x03')
                time.sleep(0.35)
            if WaitForSingleObject(hproc, 5000) != 0:
                TerminateProcess(hproc, 1)
    elif WaitForSingleObject(hproc, 60000) != 0:
        TerminateProcess(hproc, 1)
    CloseHandle(hsig)  # tells the pseudo console to shut down
    WaitForSingleObject(hcon, 3000)
    os._exit(0)


if __name__ == '__main__':
    if ARGS[:1] == ['--claudio-reaper']:
        try:
            reaper(ARGS[1], [int(x) for x in ARGS[2:8]])
        finally:
            os._exit(0)
    if os.environ.get('CLAUDIO_OFF') or not (os.isatty(0) and os.isatty(1)) or not trick_ok(ARGS) \
            or console_mode(STDIN) is None or console_mode(STDOUT) is None:
        passthrough()
    main()
