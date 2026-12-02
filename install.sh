#!/bin/sh
# Installs claudio for macOS / Linux: copies claudio.py to ~/.local/share/claudio and adds a
# claudio alias to your shell rc file(s), between "# >>> claudio >>>" markers.
# Run it again to update; --no-bypass leaves out --dangerously-skip-permissions.
set -e

flags=' --dangerously-skip-permissions'
[ "$1" = "--no-bypass" ] && flags=''

command -v python3 >/dev/null 2>&1 || { echo 'claudio: python3 not found, install it first.' >&2; exit 1; }
command -v claude >/dev/null 2>&1 || echo 'claudio: warning: claude is not on PATH, install Claude Code first.' >&2

here=$(cd "$(dirname "$0")" && pwd)
dest="$HOME/.local/share/claudio"
mkdir -p "$dest"
cp "$here/claudio.py" "$dest/claudio.py"
echo "claudio: installed $dest/claudio.py"

start='# >>> claudio >>>'
end='# <<< claudio <<<'
alias_line="alias claudio=\"python3 -I -S \$HOME/.local/share/claudio/claudio.py$flags\""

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
