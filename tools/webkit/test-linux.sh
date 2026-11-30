#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/../.." && pwd)
executable=$(realpath "${1:?usage: test-linux.sh HOST_EXECUTABLE}")
[[ -x "$executable" ]]
if [[ ${BRIMP_WEBKIT_PORT:-gtk} == wpe ]]; then
    export BRIMP_WEBKIT_WPE_EXECUTABLE="$executable"
else
    export BRIMP_WEBKIT_EXECUTABLE="$executable"
fi
cd "$root"
export PYTHONPATH="$root/bindings/python/python"
# Exercise the runtime's automatic bootstrap, even when invoked on a desktop.
unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS XDG_RUNTIME_DIR
unset BRIMP_WEBKIT_HEADLESS

# Set the native SDK environment and build the bindings before invoking this
# script. Every WebKit contract is enabled; a missing or broken host fails.
"${PYTHON:-python3}" -m pytest \
    bindings/python/tests/test_browser_backend.py \
    bindings/python/tests/test_webkit_headless.py -v
node --test bindings/node/test/browser-backend.test.mjs
