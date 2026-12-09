# claudio ⚡

**Claude Code that opens and closes instantly.**

A small native binary (Rust, ~1.5 MB, no runtime) that wraps `claude`. Same flags, same sessions:
it just removes the wait. macOS, Linux and Windows.

## How much faster

| | `claude` | `claudio` | |
| --- | ---: | ---: | --- |
| **Open** (prompt on screen) | 4.0 s | 0.013 s | **~300× faster** |
| **Close** (shell back) | 1.4 s | 0.07 s | **20× faster** |

<sub>Medians of 10 runs each: Claude Code 2.1.334 on a 6-core Linux VPS, in a real pseudo-terminal.
Open is measured from launch until the prompt screen is drawn, close from the second Ctrl-C until
the process has exited. Run `cargo build --release && python3 bench.py` to measure on your machine.</sub>

## How it works

**Opening.** `claudio` instantly draws a Claude Code screen: an exact copy of the real first frame,
saved from your last launch in the same folder at the same window size. You can type, and even send
a message, right away. Meanwhile the real `claude` starts in a hidden pseudo-terminal. When it's
ready, `claudio` replays your keystrokes into it, in as few writes as possible, and swaps in the
real screen with a single write. From then on everything passes through unchanged.

**New folders.** The first time you open Claude in a folder it asks whether you trust it. `claudio`
answers "Yes, I trust this folder" for you inside the hidden terminal, so you go straight from the
instant screen to the real one. Set `CLAUDIO_ASK_TRUST=1` to get the question as usual.

**Closing.** On a second Ctrl-C / Ctrl-D, or on `/exit` / `/quit`, you get your shell back as soon
as Claude restores the screen. `claudio` prints the usual `claude --resume <id>` hint itself and
lets Claude finish shutting down in the background.

## Install

You need **Claude Code** installed as `claude` on your `PATH`.

**macOS / Linux**

```sh
curl -fsSL https://raw.githubusercontent.com/Gianni135/claudio/main/install.sh | sh
```

This downloads the binary for your system to `~/.local/share/claudio/` and adds a `claudio` alias to
`~/.zshrc` / `~/.bashrc`. Open a new shell and run `claudio`.

**Windows** (Windows 10 1809+ and a VT terminal such as Windows Terminal)

```powershell
git clone https://github.com/Gianni135/claudio $HOME\claudio
powershell -ExecutionPolicy Bypass -File $HOME\claudio\install.ps1
```

This puts `claudio.exe` in `~\.local\share\claudio\`, writes `~\.local\bin\claudio.cmd` and adds a
`claudio` function to your PowerShell profile(s).

**From source:** clone the repo, then `sh install.sh --build` or `install.ps1 -Build` (needs
[Rust](https://rustup.rs)).

**Options**

- **Update:** run the installer again.
- **Without bypass mode:** `--no-bypass` / `-NoBypass` leaves out `--dangerously-skip-permissions`.
- **Uninstall:** delete the `# >>> claudio >>>` block from your rc file or PowerShell profile, and
  `~/.local/share/claudio` (plus `~\.local\bin\claudio.cmd` on Windows).

## Good to know

- **Arguments.** Plain startup flags (`--model`, `--effort`, `--add-dir`, …) keep the trick. With
  anything else (`-c`, `--resume`, `-p`, a prompt, subcommands) `claudio` just runs plain `claude`.
- **Off for one run:** `CLAUDIO_OFF=1 claudio` (PowerShell: `$env:CLAUDIO_OFF=1; claudio`).
- **Folder trust.** Trusting a folder lets its project settings (hooks, MCP servers) run, so only
  use `claudio` in new folders whose contents you know, or set `CLAUDIO_ASK_TRUST=1`. Other
  questions at startup (login, MCP server approval…) are shown to you as usual.
- **Another claude:** `CLAUDIO_CLAUDE=/path/to/claude claudio`.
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

- **Which Claude.** `claudio` runs `claude.exe` from your `PATH`, or the native binary behind the npm
  `claude.cmd` shim.
- **ConPTY** sometimes draws blank cells as cursor moves, so text markers are matched after undoing
  that. It also asks for win32-input-mode, which `claudio` strips so Claude gets plain VT input.
- **Fast close.** To keep Claude's pseudo console alive after your shell is back, `claudio` hands its
  handles to a detached copy of itself, which waits for Claude to exit and then closes the console.
  If that isn't possible it waits for Claude itself: slower, still clean.
- **Leaving fullscreen.** When Claude leaves the alternate screen, ConPTY repaints its empty main
  screen. `claudio` holds that blank repaint back so it doesn't wipe your terminal.
</details>
