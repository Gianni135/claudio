# claudio ⚡

**Claude Code that opens and closes instantly.**

One Python file, standard library only, no dependencies. Same flags and sessions as `claude`:
it just removes the wait.

## How much faster

| | `claude` | `claudio` | |
| --- | ---: | ---: | --- |
| **Open** (prompt on screen) | 3.7 s | 0.10 s | **36× faster** |
| **Close** (shell back) | 1.3 s | 0.12 s | **11× faster** |

<sub>Medians of 10 runs each: Claude Code 2.1.334 on a 6-core Linux VPS, in a real pseudo-terminal.
Open is measured from launch until the prompt screen is drawn, close from the second Ctrl-C until
the process has exited. Run `python3 bench.py` to measure on your machine.</sub>

## How it works

**Opening.** `claudio` instantly draws a Claude Code screen: an exact copy of the real first frame,
saved from your last launch in the same folder at the same window size. You can type, and even send
a message, right away. Meanwhile the real `claude` starts in a hidden pseudo-terminal. When it's
ready, `claudio` replays your keystrokes into it and swaps in the real screen with a single write.
From then on everything passes through unchanged.

**Closing.** On a second Ctrl-C / Ctrl-D, or on `/exit` / `/quit`, you get your shell back as soon
as Claude restores the screen. `claudio` prints the usual `claude --resume <id>` hint itself and
lets Claude finish shutting down in the background.

## Install

You need **Python 3** and **Claude Code** installed as `claude` on your `PATH`.

| File | Platform | Built on |
| --- | --- | --- |
| `claudio.py` | macOS, Linux, WSL | Unix pty |
| `claudio_win.py` | Windows 10 1809+ / 11 | ConPTY (Windows pseudo console) |

**macOS / Linux**

```sh
git clone https://github.com/Gianni135/claudio ~/claudio
sh ~/claudio/install.sh
```

This copies `claudio.py` to `~/.local/share/claudio/` and adds a `claudio` alias to `~/.zshrc` /
`~/.bashrc`. Open a new shell and run `claudio`.

**Windows** (a VT terminal such as Windows Terminal, Python from python.org)

```powershell
git clone https://github.com/Gianni135/claudio $HOME\claudio
powershell -ExecutionPolicy Bypass -File $HOME\claudio\install.ps1
```

This copies `claudio_win.py` to `~\.local\share\claudio\`, writes `~\.local\bin\claudio.cmd` and adds
a `claudio` function to your PowerShell profile(s).

**Options**

- **Update:** `git pull`, then run the installer again.
- **Without bypass mode:** `install.sh --no-bypass` / `install.ps1 -NoBypass` leaves out
  `--dangerously-skip-permissions`.
- **Uninstall:** delete the `# >>> claudio >>>` block from your rc file or PowerShell profile, and
  `~/.local/share/claudio` (plus `~\.local\bin\claudio.cmd` on Windows).

## Good to know

- **Arguments.** Plain startup flags (`--model`, `--effort`, `--add-dir`, …) keep the trick. With
  anything else (`-c`, `--resume`, `-p`, a prompt, subcommands) `claudio` just runs plain `claude`.
- **Off for one run:** `CLAUDIO_OFF=1 claudio` (PowerShell: `$env:CLAUDIO_OFF=1; claudio`).
- **First launch** in a new folder or window size shows a close lookalike screen; the real one is
  saved for next time. Frames live in `~/.cache/claudio` (Windows: `%LOCALAPPDATA%\claudio\cache`),
  and deleting that folder is always safe.
- **Classic renderer.** With `CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN=1` no frames are cached, so you
  always get the lookalike. It's still instant.
- **The swap** is invisible except for what Claude picks at random: the spinner word and the
  placeholder suggestion.
- **Ctrl-Z.** On macOS/Linux suspend and `fg` work. On Windows Ctrl-Z goes to Claude.

<details>
<summary>Windows internals</summary>

- **Which Claude.** `claudio_win.py` runs `claude.exe` from your `PATH`, or the native binary behind
  the npm `claude.cmd` shim. Set `CLAUDIO_CLAUDE` to a path to override.
- **ConPTY** sometimes draws blank cells as cursor moves, so text markers are matched after undoing
  that. It also asks for win32-input-mode, which `claudio` strips so Claude gets plain VT input.
- **Fast close.** Windows has no `fork`, so `claudio` hands the pseudo console's handles to a detached
  copy of itself, which waits for Claude to exit and then closes the console. If that isn't possible
  it waits for Claude itself: slower, still clean.
- **Leaving fullscreen.** When Claude leaves the alternate screen, ConPTY repaints its empty main
  screen. `claudio` holds that blank repaint back so it doesn't wipe your terminal.
</details>
