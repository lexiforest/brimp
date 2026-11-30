#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/../.." && pwd)
export BRIMP_WEBKIT_EXECUTABLE
BRIMP_WEBKIT_EXECUTABLE=$(realpath "${1:?usage: test-linux.sh HOST_EXECUTABLE}")
[[ -x "$BRIMP_WEBKIT_EXECUTABLE" ]]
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
