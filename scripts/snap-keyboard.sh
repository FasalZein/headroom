#!/usr/bin/env bash
# Headless keyboard proof (Rune --script + --tree, no window): Tab reaches every kit control in
# Settings, the popup and the Dashboard; the Add account sheet keeps Tab inside, Done is a Tab stop
# and Escape closes it. Usage: scripts/snap-keyboard.sh <out-dir>
set -euo pipefail
out=${1:?out dir}
mkdir -p "$out"
cargo build -q -p headroom --features test-endpoints
bin=${CARGO_TARGET_DIR:-target}/debug/headroom
tmp=$(mktemp -d)
printf '[{"t":0.3,"type":"key","name":"Tab"},{"t":0.5,"type":"key","name":"Tab"},{"t":0.7,"type":"key","name":"Tab"}]' >"$tmp/tab.json"
printf '[{"t":0.3,"type":"key","name":"Escape"}]' >"$tmp/esc.json"
# Four Tabs reach the popup's first Provider header (refresh, tab-0, tab-1, prov-…), then Shift+F10.
printf '[{"t":0.3,"type":"key","name":"Tab"},{"t":0.4,"type":"key","name":"Tab"},{"t":0.5,"type":"key","name":"Tab"},{"t":0.6,"type":"key","name":"Tab"},{"t":0.8,"type":"key","name":"F10","shift":true}]' >"$tmp/menu-popup.json"
# Five Tabs reach the Dashboard's first limit row (3 ranges, Refresh, row), then the Menu key.
printf '[{"t":0.3,"type":"key","name":"Tab"},{"t":0.4,"type":"key","name":"Tab"},{"t":0.5,"type":"key","name":"Tab"},{"t":0.6,"type":"key","name":"Tab"},{"t":0.7,"type":"key","name":"Tab"},{"t":0.9,"type":"key","name":"ContextMenu"}]' >"$tmp/menu-dash.json"
menu_open() { # <tree> <item title>: the keyboard opened a pop-up menu holding the item
  python3 - "$1" "$2" <<'EOF' || { echo "FAIL: no menu with $2 in $1"; exit 1; }
import json, sys
m = json.load(open(sys.argv[1])).get("popupMenu") or {}
titles = [i.get("title") for i in m.get("items", [])]
print("menu:", titles)
sys.exit(0 if m.get("open") and sys.argv[2] in titles else 1)
EOF
}
run() { # <env assignment> <script> <tree>
  env -u OPENROUTER_API_KEY -u OPENAI_API_KEY -u ANTHROPIC_API_KEY HOME="$tmp/home" RUNE_DIRS_ROOT="$tmp/root" \
    RUNE_CREDENTIALS=memory RUNE_LOGIN_ITEM=memory RUNE_PERF_WARN=0 "$1" \
    timeout 120 "$bin" --script "$2" --at 1.0 --tree "$3" >>"$tmp/log" 2>&1 || { tail -20 "$tmp/log"; exit 1; }
}
need() { # <tree> <key...>: every key is a Tab stop
  local tree=$1; shift
  python3 scripts/headless-focus.py "$tree" | tee -a "$out/focus.txt"
  for k in "$@"; do
    python3 - "$tree" "$k" <<'EOF' || { echo "FAIL: $k is not focusable in $1"; exit 1; }
import json, sys
def walk(n):
    if isinstance(n, dict):
        if n.get("key") == sys.argv[2] and n.get("focusable"): return True
        return any(walk(v) for v in n.values())
    if isinstance(n, list): return any(walk(v) for v in n)
    return False
sys.exit(0 if walk(json.load(open(sys.argv[1]))) else 1)
EOF
  done
}
run HEADROOM_SNAP_SETTINGS=general "$tmp/tab.json" "$out/settings-general.json"
need "$out/settings-general.json" tab-Accounts tab-General refresh launch-switch privacy-switch appearance-0 update-check
run HEADROOM_SNAP_SETTINGS=add "$tmp/tab.json" "$out/settings-add.json"
need "$out/settings-add.json" signin-codex hub-connect sheet-done
if grep -q '"tab-Accounts"' "$out/settings-add.json" && python3 scripts/headless-focus.py "$out/settings-add.json" | grep -q "'tab-Accounts'"; then
  echo "FAIL: background tabs are Tab stops behind the Add account sheet"; exit 1
fi
run HEADROOM_SNAP_SETTINGS=add "$tmp/esc.json" "$out/settings-add-esc.json"
if grep -q '"add-sheet"' "$out/settings-add-esc.json"; then echo "FAIL: Escape left the Add account sheet open"; exit 1; fi
run HEADROOM_SNAP_POPUP=priority "$tmp/tab.json" "$out/popup.json"
need "$out/popup.json" refresh tab-0 tab-1 dashboard settings footer-more
run HEADROOM_SNAP_DASHBOARD=table "$tmp/tab.json" "$out/dashboard.json"
need "$out/dashboard.json" dash-range-0 dash-refresh
run HEADROOM_SNAP_POPUP=default "$tmp/menu-popup.json" "$out/popup-menu-key.json"
menu_open "$out/popup-menu-key.json" "Unify accounts"
run HEADROOM_SNAP_DASHBOARD=table "$tmp/menu-dash.json" "$out/dashboard-menu-key.json"
menu_open "$out/dashboard-menu-key.json" "Hide"
/bin/rm -rf "$tmp"
echo "keyboard: ok"
