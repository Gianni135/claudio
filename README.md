# claudio

`claudio` makes Claude Code open and close instantly.

There are two versions with the same behaviour:

| File | Platform | Built on |
| --- | --- | --- |
| `claudio.py` | macOS, Linux (and WSL) | Unix pty |
| `claudio_win.py` | Windows 10 1809+ / Windows 11 | Windows pseudo console (ConPTY) |

## What it does

**Opening.** `claudio` shows a Claude Code screen within about 50 ms. That screen is an exact copy of the real first frame, saved from your last launch in the same folder at the same window size. You can start typing, and even send a message, right away. Meanwhile the real `claude` starts in a hidden pseudo-terminal. Once it's ready, `claudio`:

1. replays your keystrokes into it,
2. waits until it shows them (or shows it's working on your sent message),
3. swaps in the real screen with a single write.

After that it passes everything through unchanged.

**Closing.** On a second Ctrl-C/Ctrl-D, or on `/exit` or `/quit`, you get your shell back as soon as Claude restores the screen, in about 10–40 ms. `claudio` prints the usual "Resume this session with: claude --resume <id>" line itself. A detached background process lets Claude finish its shutdown.

## Install on macOS / Linux

Requires Python 3 (standard library only) and Claude Code installed as `claude` on your PATH.

```sh
git clone https://github.com/<you>/claudio ~/Documents/dev/claudio
mkdir -p ~/.local/share/claudio && cp ~/Documents/dev/claudio/claudio.py ~/.local/share/claudio/
echo 'alias claudio="python3 -I -S $HOME/.local/share/claudio/claudio.py --dangerously-skip-permissions"' >> ~/.zshrc
```

Use `~/.bashrc` instead of `~/.zshrc` for bash. Leave out `--dangerously-skip-permissions` if you don't want bypass mode.

## Install on Windows

Requires Python 3 from python.org (standard library only), Claude Code installed as `claude` on your PATH (native installer or npm), and a VT terminal. Windows Terminal is recommended.

```powershell
git clone https://github.com/<you>/claudio $HOME\claudio
powershell -ExecutionPolicy Bypass -File $HOME\claudio\install.ps1
```

The installer:

- copies `claudio_win.py` to `~\.local\share\claudio\`,
- writes `~\.local\bin\claudio.cmd` for cmd.exe and other shells,
- adds a `claudio` function to your PowerShell profile(s), between `# >>> claudio >>>` markers.

Run it again after a `git pull` to update. Add `-NoBypass` if you don't want bypass mode. To uninstall, delete the marked block from your profile, `~\.local\bin\claudio.cmd`, and `~\.local\share\claudio`.

## Notes

- **Extra arguments.** With anything beyond a few startup flags (`-c`, `--resume`, `-p`, a prompt, subcommands), `claudio` just runs plain `claude`.
- **Turning it off.** Run `CLAUDIO_OFF=1 claudio` to bypass the trick (on PowerShell: `$env:CLAUDIO_OFF=1; claudio`).
- **Saved screens.** Frames are cached in `~/.cache/claudio` (on Windows `%LOCALAPPDATA%\claudio\cache`). Deleting that folder is always safe.
- **First launch.** The first launch in a new folder or window size shows a close lookalike screen. The real frame is saved for next time.
- **The swap.** The only visible changes are the bits the real Claude picks itself: the spinner's random word and the placeholder suggestion.
- **Ctrl-Z.** On macOS/Linux, suspend and `fg` are handled by the wrapper. On Windows, Ctrl-Z is passed to Claude.

## Windows notes

- **How it runs Claude.** `claudio_win.py` finds `claude.exe` on your PATH. For the npm `claude.cmd` shim, it runs the native binary behind it. Set `CLAUDIO_CLAUDE` to a path to override this.
- **ConPTY.** ConPTY sometimes draws blank cells as cursor moves, so text markers ("for shortcuts", "again to exit") are matched after undoing that. ConPTY also asks for win32-input-mode, which `claudio` strips, so Claude gets plain VT input.
- **Fast close.** Windows has no `fork`. To keep Claude's pseudo console alive after `claudio` has returned your shell, `claudio` passes the console's handles to a detached copy of itself, which waits for Claude to exit and then closes the console. If those handles don't look like a ConPTY's, `claudio` waits for Claude itself instead, which closes more slowly but still cleanly.
- **Leaving fullscreen.** When Claude leaves the alternate screen on its own, ConPTY repaints its empty main screen. `claudio` holds that blank repaint back so it doesn't wipe your terminal, and prints the resume hint itself.
