# claudio

`claudio` makes Claude Code open and close instantly.

## What it does

**Opening.** `claudio` shows a Claude Code screen within about 50 ms. That screen is an exact copy of the real first frame, saved from your last launch in the same folder at the same window size. You can start typing, and even send a message, right away. Meanwhile the real `claude` starts in a hidden pseudo-terminal. Once it's ready, `claudio`:

1. replays your keystrokes into it,
2. waits until it shows them (or shows it's working on your sent message),
3. swaps in the real screen with a single write.

After that it passes everything through unchanged.

**Closing.** On a second Ctrl-C/Ctrl-D, or on `/exit` or `/quit`, you get your shell back as soon as Claude restores the screen, in about 10–30 ms. `claudio` prints the usual "Resume this session with: claude --resume <id>" line itself. A detached background process lets Claude finish its roughly 1.5 s shutdown.

## Install

Requires Python 3 (standard library only), macOS or Linux, and Claude Code installed as `claude` on your PATH.

```sh
git clone https://github.com/<you>/claudio ~/Documents/dev/claudio
echo 'alias claudio="python3 -I -S $HOME/.local/share/claudio/claudio.py --dangerously-skip-permissions"' >> ~/.zshrc
```

Leave out `--dangerously-skip-permissions` if you don't want bypass mode.

## Notes

- **Extra arguments.** With anything beyond a few startup flags (`-c`, `--resume`, `-p`, a prompt, subcommands), `claudio` just runs plain `claude`.
- **Turning it off.** Run `CLAUDIO_OFF=1 claudio` to bypass the trick.
- **Saved screens.** Frames are cached in `~/.cache/claudio`. Deleting that folder is always safe.
- **First launch.** The first launch in a new folder or window size shows a close lookalike screen. The real frame is saved for next time.
- **The swap.** The only visible change is the spinner's random word, which the real Claude picks itself.
- **Ctrl-Z.** Suspend and `fg` are handled by the wrapper.
