#!/bin/sh
# Restores the previous statusLine and removes the installed files.
# A statusLine the user changed after installing is left alone.
set -eu

BIN_DIR="$HOME/.local/bin"
DATA_DIR="$HOME/.local/share/mclaude-statusbar"
CONFIG_DIR="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
STATE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/mclaude-statusbar"

python3 -I - "$CONFIG_DIR/settings.json" "$BIN_DIR/mclaude-statusbar" "$DATA_DIR/previous-statusline.json" <<'PY'
import json, os, shlex, shutil, sys

settings_path, target, previous_path = sys.argv[1:]
if os.path.exists(settings_path):
    with open(settings_path, encoding="utf-8") as f:
        settings = json.load(f)
    current = settings.get("statusLine")
    if isinstance(current, dict) and current.get("command") == shlex.quote(target):
        previous = None
        if os.path.exists(previous_path):
            with open(previous_path, encoding="utf-8") as f:
                previous = json.load(f).get("statusLine")
        if previous is None:
            settings.pop("statusLine", None)
        else:
            settings["statusLine"] = previous
        real_path = os.path.realpath(settings_path)
        tmp = f"{real_path}.mclaude-tmp"
        with os.fdopen(os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w", encoding="utf-8") as f:
            json.dump(settings, f, indent=2, ensure_ascii=False)
            f.write("\n")
        shutil.copymode(real_path, tmp)
        os.replace(tmp, real_path)
        print("statusLine restaurado")
    else:
        print("statusLine foi alterado depois da instalacao; mantido como esta")
PY

rm -f "$BIN_DIR/mclaude-statusbar" "$BIN_DIR/mclaude-status-refresh"
rm -f "$DATA_DIR/previous-statusline.json"
rmdir "$DATA_DIR" 2>/dev/null || true
echo "removido. O estado (reconstruivel) continua em $STATE_DIR; apague-o se quiser."
