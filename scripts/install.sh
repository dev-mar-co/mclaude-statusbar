#!/bin/sh
# Installs the binary and points Claude Code's statusLine at it, saving what was there.
# Usage: install.sh [prebuilt-binary]. Without an argument, builds from vendored sources.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
BIN_DIR="$HOME/.local/bin"
DATA_DIR="$HOME/.local/share/mclaude-statusbar"
CONFIG_DIR="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
SETTINGS="$CONFIG_DIR/settings.json"
TARGET="$BIN_DIR/mclaude-statusbar"

# Refuses broken settings before touching anything else.
if [ -f "$SETTINGS" ]; then
    python3 -I -c 'import json, sys; assert isinstance(json.load(open(sys.argv[1], encoding="utf-8")), dict)' "$SETTINGS" 2>/dev/null || {
        echo "erro: $SETTINGS nao e um JSON valido; nada foi alterado" >&2
        exit 1
    }
fi

if [ $# -ge 1 ]; then
    SOURCE=$1
else
    (cd "$ROOT" && cargo build --release --locked --offline)
    SOURCE="$ROOT/target/release/mclaude-statusbar"
fi

mkdir -p "$BIN_DIR" "$CONFIG_DIR"
mkdir -p -m 700 "$DATA_DIR"
# Copies then renames, so a running status line never sees a partial binary.
cp "$SOURCE" "$TARGET.tmp" && chmod 755 "$TARGET.tmp" && mv -f "$TARGET.tmp" "$TARGET"
# Left by versions that had the optional network refresh (ADR 0004).
rm -f "$BIN_DIR/mclaude-status-refresh"

python3 -I - "$SETTINGS" "$TARGET" "$DATA_DIR/previous-statusline.json" <<'PY'
import json, os, shlex, shutil, sys, time

settings_path, target, previous_path = sys.argv[1:]
command = shlex.quote(target)  # Claude Code runs this through a shell.
settings = {}
if os.path.exists(settings_path):
    with open(settings_path, encoding="utf-8") as f:
        settings = json.load(f)
    backup = f"{settings_path}.bak-mclaude-{time.strftime('%Y%m%d-%H%M%S')}"
    shutil.copy2(settings_path, backup)
    print(f"backup: {backup}")

current = settings.get("statusLine")
# On a reinstall the current value is ours, and the saved original must survive.
if not (isinstance(current, dict) and current.get("command") == command):
    with open(previous_path, "w", encoding="utf-8") as f:
        json.dump({"statusLine": current}, f, ensure_ascii=False)

settings["statusLine"] = {"type": "command", "command": command}
# Resolved so a symlinked settings file (dotfiles) stays a symlink.
real_path = os.path.realpath(settings_path)
tmp = f"{real_path}.mclaude-tmp"
with os.fdopen(os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w", encoding="utf-8") as f:
    json.dump(settings, f, indent=2, ensure_ascii=False)
    f.write("\n")
if os.path.exists(real_path):
    shutil.copymode(real_path, tmp)
os.replace(tmp, real_path)
PY

echo "instalado: $TARGET"
"$TARGET" selftest >/dev/null && echo "sandbox: ok" || echo "AVISO: selftest falhou; rode '$TARGET selftest'"
