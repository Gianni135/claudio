#!/bin/sh
# Installs claudio for macOS / Linux: puts the claudio binary in ~/.local/share/claudio and adds a
# claudio alias to your shell rc file(s), between "# >>> claudio >>>" markers.
# The binary comes from the latest GitHub release; --build compiles it with cargo instead (from a clone).
# Run it again to update; --no-bypass leaves out --dangerously-skip-permissions.
set -e

flags=' --dangerously-skip-permissions'
build=''
for a in "$@"; do
  case "$a" in
    --no-bypass) flags='' ;;
    --build) build=1 ;;
    *) echo "claudio: unknown option $a" >&2; exit 2 ;;
  esac
done

command -v claude >/dev/null 2>&1 || echo 'claudio: warning: claude is not on PATH, install Claude Code first.' >&2

here=$(cd "$(dirname "$0")" && pwd)
dest="$HOME/.local/share/claudio"
mkdir -p "$dest"
new="$dest/claudio.new"

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) asset=claudio-x86_64-linux ;;
  Linux-aarch64 | Linux-arm64) asset=claudio-aarch64-linux ;;
  Darwin-arm64) asset=claudio-aarch64-macos ;;
  Darwin-x86_64) asset=claudio-x86_64-macos ;;
  *) asset='' ;;
esac

got=''
if [ -z "$build" ] && [ -n "$asset" ]; then
  url="https://github.com/Gianni135/claudio/releases/latest/download/$asset"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$url" -o "$new" && got=1
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$new" "$url" && got=1
  fi
  [ -n "$got" ] || echo 'claudio: download failed, building from source instead.' >&2
fi
if [ -z "$got" ]; then
  if [ ! -f "$here/Cargo.toml" ] || ! command -v cargo >/dev/null 2>&1; then
    echo 'claudio: no release binary: install Rust (https://rustup.rs) and run install.sh from a clone.' >&2
    exit 1
  fi
  (cd "$here" && cargo build --release --quiet)
  cp "$here/target/release/claudio" "$new"
fi
chmod +x "$new"
mv -f "$new" "$dest/claudio"
rm -f "$dest/claudio.py" # the old Python version
echo "claudio: installed $dest/claudio"

start='# >>> claudio >>>'
end='# <<< claudio <<<'
alias_line="alias claudio=\"\$HOME/.local/share/claudio/claudio$flags\""

# the rc of the login shell (created if missing), plus the other one if it exists
case "$SHELL" in
  */zsh) main="$HOME/.zshrc";  other="$HOME/.bashrc" ;;
  *)     main="$HOME/.bashrc"; other="$HOME/.zshrc" ;;
esac
[ -f "$main" ] || : > "$main"

for rc in "$main" "$other"; do
  [ -f "$rc" ] || continue
  tmp="$rc.claudio.tmp"
  awk -v s="$start" -v e="$end" '$0==s{skip=1;next} $0==e{skip=0;next} !skip' "$rc" > "$tmp"
  printf '%s\n%s\n%s\n' "$start" "$alias_line" "$end" >> "$tmp"
  cat "$tmp" > "$rc"   # keeps the rc file's permissions and symlinks
  rm -f "$tmp"
  echo "claudio: alias added to $rc"
done

echo "claudio: done. Open a new shell (or: . $main) and run claudio."
