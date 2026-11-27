#!/bin/zsh
# Builds build/NZBsweeper.app and launches it, quitting any running instance first.
# Builds the egui app; ./run.sh -swift builds the SwiftUI app instead.
# Extra arguments are passed to the app, e.g. ./run.sh some.nzb or ./run.sh -swift some.nzb
set -euo pipefail
cd "$(dirname "$0")"

APP="build/NZBsweeper.app"

UI=egui
if [[ "${1:-}" == -swift ]]; then
  UI=swift
  shift
fi
UI=$UI ./scripts/bundle.sh

BUNDLE_ID="com.ceofraud.nzbsweeper"
# Running as far as the process list or Launch Services can tell: Launch Services lets go of a quit
# app a moment after its process ends, and opening the bundle before that fails with error -600.
running() { pgrep -xq NZBsweeper || [[ -n "$(lsappinfo find bundleid=$BUNDLE_ID 2>/dev/null)" ]]; }

if running; then
  echo "Quitting running NZBsweeper…"
  osascript -e "tell application id \"$BUNDLE_ID\" to quit" 2>/dev/null || true
  for _ in {1..50}; do running || break; sleep 0.1; done
  pkill -x NZBsweeper 2>/dev/null || true
  for _ in {1..30}; do running || break; sleep 0.1; done
fi

# Retries once more after a second, in case Launch Services still held on to the old instance.
launch() { "$@" || { sleep 1; "$@"; }; }

if (( $# > 0 )) && [[ $UI == swift ]]; then
  launch open -a "$PWD/$APP" "$@"
elif (( $# > 0 )); then
  # The egui app takes files from its command line, not from the open-document event, and starts
  # in / so relative paths need resolving here. Links pass through as they are.
  args=()
  for a in "$@"; do
    if [[ $a == *://* ]]; then args+=("$a"); else args+=("${a:A}"); fi
  done
  launch open "$APP" --args $args
else
  launch open "$APP"
fi
echo "Launched $APP"
