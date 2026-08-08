#!/usr/bin/env bash
# Close every beads pane so they respawn on the latest release build.
# Run after `cargo build --release` while iterating on the binary.
set -uo pipefail
export PATH="/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:${PATH:-}"
BIN="${HERDR_BIN_PATH:-herdr}"

mapfile -t ids < <("$BIN" pane list 2>/dev/null | python3 -c '
import json, os, sys
try:
    d = json.load(sys.stdin)
except Exception:
    sys.exit(0)
for p in (d.get("result") or {}).get("panes") or []:
    title = (p.get("terminal_title") or "") + " " + (p.get("terminal_title_stripped") or "")
    if "herdr-beads-" not in title:
        continue
    pid = p.get("pane_id")
    if pid:
        print(pid)
' 2>/dev/null || true)

for pid in "${ids[@]}"; do
  [ -n "$pid" ] && "$BIN" pane close "$pid" >/dev/null 2>&1
done
echo "closed ${#ids[@]} beads pane(s)"