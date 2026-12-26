#!/bin/zsh
# Whole-app measurements on macOS: startup, idle memory and CPU, and peak memory
# and time for builds. Usage: scripts/bench-app.sh <KnowZIP.app> <corpus folder>
# Needs the release CLI (target/release/knowzip) and Xcode command line tools (swiftc).
set -u
APP="${1:?path to KnowZIP.app}"; CORPUS="${2:?folder of text files}"
BIN="$APP/Contents/MacOS/knowzip-desktop"; CLI="$(dirname "$0")/../target/release/knowzip"
T=$(mktemp -d); trap 'pkill -x knowzip-desktop 2>/dev/null; rm -rf "$T"' EXIT

cat > $T/w.swift <<'SW'
import CoreGraphics
let l = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
print(l.filter { (($0[kCGWindowOwnerName as String] as? String) ?? "") == "KnowZIP" && (($0[kCGWindowLayer as String] as? Int) ?? 1) == 0 && (($0[kCGWindowName as String] as? String) ?? "") == "KnowZIP" }.count)
SW
swiftc -O $T/w.swift -o $T/w 2>/dev/null

echo "== startup (time until the window is on screen), 5 cold launches"
for i in 1 2 3 4 5; do
  pkill -x knowzip-desktop 2>/dev/null; sleep 1
  s=$(python3 -c 'import time;print(time.time())')
  "$BIN" >/dev/null 2>&1 &
  until [ "$($T/w)" -ge 1 ]; do sleep 0.05; done
  e=$(python3 -c 'import time;print(time.time())')
  python3 -c "print('  launch %d: %.2f s' % ($i, $e - $s))"
done

echo "== idle after launch (30 s)"
sleep 3; PID=$(pgrep -x knowzip-desktop | head -1)
ps -o rss=,pcpu= -p $PID | awk '{printf "  at  3 s: %.0f MB resident, %.1f%% CPU\n", $1/1024, $2}'
sleep 27; ps -o rss=,pcpu= -p $PID | awk '{printf "  at 30 s: %.0f MB resident, %.1f%% CPU (average since launch)\n", $1/1024, $2}'
pkill -x knowzip-desktop; sleep 1

for mode in "" "--embed"; do
  echo "== build ${mode:-(keyword only)}: $(find "$CORPUS" -type f | wc -l | tr -d ' ') files, $(du -sk "$CORPUS" | cut -f1) KB"
  rm -f $T/out.zip
  /usr/bin/time -l "$CLI" build "$CORPUS" $T/out.zip $mode 2>&1 >/dev/null | awk '/real/ {print "  time: " $1 " s"} /maximum resident/ {printf "  peak memory: %.0f MB\n", $1/1048576}'
done
