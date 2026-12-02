#!/usr/bin/env python3
"""Benchmark claude vs claudio in a real pseudo-terminal (macOS / Linux).

open  = from launch until the prompt screen is drawn
close = from the second Ctrl-C until the process has exited (your shell is back)

Usage: cargo build --release && python3 bench.py [runs]     (default 10; runs in the current folder)
Set CLAUDIO_BIN to benchmark another claudio binary.
"""
import os, pty, time, select, struct, fcntl, termios, statistics, sys

RUNS = int(sys.argv[1]) if len(sys.argv) > 1 else 10
CLAUDIO = os.environ.get('CLAUDIO_BIN') or \
    os.path.join(os.path.dirname(os.path.abspath(__file__)), 'target', 'release', 'claudio')
CMDS = {
    'claude':  ['claude', '--dangerously-skip-permissions'],
    'claudio': [CLAUDIO, '--dangerously-skip-permissions'],
}


def one(cmd):
    pid, fd = pty.fork()
    if pid == 0:
        os.execvp(cmd[0], cmd)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 120, 0, 0))
    buf = bytearray()

    def pump(sec):
        end = time.monotonic() + sec
        while time.monotonic() < end:
            if select.select([fd], [], [], 0.002)[0]:
                try:
                    buf.extend(os.read(fd, 65536))
                except OSError:
                    return

    t0 = time.monotonic(); t_open = None
    while t_open is None and time.monotonic() - t0 < 30:
        pump(0.005)
        if b'shift+tab' in buf:
            t_open = time.monotonic() - t0
    pump(6)                      # let the real claude settle before closing
    os.write(fd, b'\x03'); pump(0.4); os.write(fd, b'\x03')
    tc = time.monotonic(); t_close = None
    while t_close is None and time.monotonic() - tc < 15:
        pump(0.002)
        if os.waitpid(pid, os.WNOHANG)[0] == pid:
            t_close = time.monotonic() - tc
    if t_close is None:
        os.kill(pid, 9)
        os.waitpid(pid, 0)
    os.close(fd)
    time.sleep(2)                # let a detached claude finish shutting down
    return t_open, t_close


def med(xs):
    xs = [x for x in xs if x is not None]
    return statistics.median(xs) if xs else float('nan')


res = {k: ([], []) for k in CMDS}
one(CMDS['claudio'])             # warm-up: saves claudio's frame for this folder and size
for i in range(RUNS):
    for name, cmd in CMDS.items():
        o, c = one(cmd)
        res[name][0].append(o); res[name][1].append(c)
        fmt = lambda x: f'{x * 1000:6.0f} ms' if x is not None else '   (none)'
        print(f'{name:8} run {i + 1:2}: open {fmt(o)}   close {fmt(c)}', flush=True)

print()
for name, (opens, closes) in res.items():
    print(f'{name:8} median: open {med(opens) * 1000:6.0f} ms   close {med(closes) * 1000:6.0f} ms')
print(f'claudio is {med(res["claude"][0]) / med(res["claudio"][0]):.0f}x faster to open, '
      f'{med(res["claude"][1]) / med(res["claudio"][1]):.0f}x faster to close')
