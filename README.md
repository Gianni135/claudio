# claudio ⚡

**Claude Code that opens and closes instantly.**

```
$ claudio          →  Claude Code on screen in ~50 ms, ready to type
/exit              →  shell back in ~10–40 ms
```

`claudio` is a tiny wrapper around `claude`: one Python file, standard library only, no dependencies.
Same commands, same flags, same sessions: it just removes the wait.

| File | Platform | Built on |
| --- | --- | --- |
| `claudio.py` | macOS, Linux (and WSL) | Unix pty |
| `claudio_win.py` | Windows 10 1809+ / Windows 11 | Windows pseudo console (ConPTY) |

---

## How it works

### Opening

1. `claudio` instantly draws a Claude Code screen. It's an exact copy of the real first frame,
   saved from your last launch in the same folder at the same window size.
2. You can start typing, and even send a message, right away.
3. Meanwhile the real `claude` starts in a hidden pseudo-terminal. When it's ready, `claudio`
   replays your keystrokes into it, waits until it shows them (or shows it's working on your
   message), and swaps in the real screen with a single write.

From then on everything passes through unchanged.

### Closing

On a second Ctrl-C / Ctrl-D, or on `/exit` / `/quit`, you get your shell back as soon as Claude
restores the screen. `claudio` prints the usual `Resume this session with: claude --resume <id>`
line itself, and a detached background process lets Claude finish its shutdown quietly.

---

## Install

You need **Python 3** and **Claude Code** installed as `claude` on your `PATH`.

### macOS / Linux

```sh
gh repo clone Gianni135/claudio ~/claudio
sh ~/claudio/install.sh
```

The installer copies `claudio.py` to `~/.local/share/claudio/` and adds a `claudio` alias to your
`~/.zshrc` / `~/.bashrc` between `# >>> claudio >>>` markers. Open a new shell and run `claudio`.

<details>
<summary>Manual install</summary>

```sh
mkdir -p ~/.local/share/claudio && cp ~/claudio/claudio.py ~/.local/share/claudio/
echo 'alias claudio="python3 -I -S $HOME/.local/share/claudio/claudio.py --dangerously-skip-permissions"' >> ~/.zshrc
```

Use `~/.bashrc` for bash.
</details>

### Windows

Requires Python 3 from python.org and a VT terminal (Windows Terminal recommended).

```powershell
gh repo clone Gianni135/claudio $HOME\claudio
powershell -ExecutionPolicy Bypass -File $HOME\claudio\install.ps1
```

The installer copies `claudio_win.py` to `~\.local\share\claudio\`, writes `~\.local\bin\claudio.cmd`
for cmd.exe and other shells, and adds a `claudio` function to your PowerShell profile(s).

### Options

- **Update:** `git pull`, then run the installer again.
- **No bypass mode:** `sh install.sh --no-bypass` / `install.ps1 -NoBypass` leaves out
  `--dangerously-skip-permissions`.
- **Uninstall:** delete the `# >>> claudio >>>` block from your rc file / PowerShell profile, plus
  `~/.local/share/claudio` (and `~\.local\bin\claudio.cmd` on Windows).

---

## Good to know

- **Extra arguments.** `-c`, `--resume`, `-p`, a prompt and subcommands work as usual. With anything
  more exotic, `claudio` just runs plain `claude`.
- **Turn it off for one run:** `CLAUDIO_OFF=1 claudio` (PowerShell: `$env:CLAUDIO_OFF=1; claudio`).
- **Saved screens** live in `~/.cache/claudio` (Windows: `%LOCALAPPDATA%\claudio\cache`). Deleting
  that folder is always safe.
- **First launch** in a new folder or window size shows a close lookalike screen; the real frame is
  saved for next time.
- **Classic renderer.** With `CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN=1` frames aren't cached, so you
  always get the lookalike screen. It's still instant.
- **The swap.** The only visible changes are the bits Claude picks at random: the spinner word and
  the placeholder suggestion.
- **Ctrl-Z.** On macOS/Linux, suspend and `fg` are handled by the wrapper. On Windows, Ctrl-Z goes to
  Claude.

<details>
<summary>Windows internals</summary>

- **Which Claude.** `claudio_win.py` finds `claude.exe` on your `PATH`. For the npm `claude.cmd` shim
  it runs the native binary behind it. Set `CLAUDIO_CLAUDE` to a path to override.
- **ConPTY.** ConPTY sometimes draws blank cells as cursor moves, so text markers ("for shortcuts",
  "again to exit") are matched after undoing that. ConPTY also asks for win32-input-mode, which
  `claudio` strips, so Claude gets plain VT input.
- **Fast close.** Windows has no `fork`. To keep Claude's pseudo console alive after your shell is
  back, `claudio` passes the console's handles to a detached copy of itself, which waits for Claude
  to exit and then closes the console. If those handles don't look like a ConPTY's, `claudio` waits
  for Claude itself: slower to close, still clean.
- **Leaving fullscreen.** When Claude leaves the alternate screen on its own, ConPTY repaints its
  empty main screen. `claudio` holds that blank repaint back so it doesn't wipe your terminal, and
  prints the resume hint itself.
</details>
