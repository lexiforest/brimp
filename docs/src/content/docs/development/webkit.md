---
title: WebKit backend
description: Build the macOS or Linux WebKit host and exercise the shared Python and Node APIs.
---

The WebKit backend runs a full browser in a separate process. Python and Node
share a Rust adapter, which starts a small embedding host and exchanges
length-prefixed JSON over private pipes. WebKit owns navigation, JavaScript,
layout, cookies and input. The default engine is `rust`.

If you [installed Brimp](/install/), skip the build steps and
[select WebKit](#select-webkit). The `brimp-webkit` and `@brimp/webkit`
packages include the helper and engine libraries. To build your own host,
use the Brimp WebKit fork and the
[pinned SDK](/development/packaging/#webkit-companion-packages).

## Build on macOS

The pinned Brimp fork revision is recorded in `tools/webkit/REVISION`. It is
based on Safari 27.2 (`WebKit-7625.2.8`, upstream commit
`7dc13736dc3c83fcb8bb837c0c681eaa3da8b16c`) and already includes the local
Automation connection and byte-preserving Inspector response access. The
Automation connection explicitly opts into Inspector access; it opens no port.
`tools/webkit/local-automation.patch` records that final commit for review or
replay on its parent, `2cb482246e0f7294d1489e026e6f5c6ed2135ec3`.
The pinned revision also includes the WebKitSettings change from commit
`2742d07f6183`, which lets the GTK host hide `navigator.webdriver` while
keeping the automation page flag.

From the Brimp repository root, using the adjacent checkout:

```sh
git -C ../WebKit checkout "$(cat tools/webkit/REVISION)"
cd ../WebKit
Tools/Scripts/build-webkit --release '--only=Everything up to WebKit' -jobs 8 MACOSX_DEPLOYMENT_TARGET=26.0 DEBUG_INFORMATION_FORMAT=dwarf COMPILATION_CACHE_ENABLE_CACHING=NO
cd ../brimp
python3 tools/webkit/build.py --webkit ../WebKit
cargo build -p brimp-python -p brimp-node
python3 bindings/prepare_local.py
```

Do not apply the patch again to the pinned revision. Rebuild after changing
revisions; binaries from the earlier development baseline do not validate this
Safari release baseline. Build the complete dependency
graph: a framework-only build of a fresh checkout lacks generated WebCore
headers. The selected scheme includes dependencies and browser subprocesses,
without the unrelated WebKit test tools. The cache flag avoids invalid cached Swift/C++ modules encountered with
the local Xcode toolchain.

The helper builder creates `target/webkit/brimp-webkit`. This development launcher
selects the checkout's frameworks, then verifies the helper's handshake and the
framework it actually loaded. Keep that checkout and build directory available
while using the launcher.

## Build on Linux

For a fresh Ubuntu 26.04 development node, use `tools/linux/README.md` and
`tools/linux/setup.sh`. The default runner builds the engine, Brimp bindings and
embedding host natively, then runs the Python/Node backend contracts. Docker is
not required. Optional Ubuntu 24.04 packaging checks are documented separately
in `tools/linux/PACKAGING.md`. The commands below describe individual host steps.

The Linux host uses WebKitGTK 6.0 from the Brimp fork, with its curl-impersonate
network backend. Build and install the SDK using the adjacent WebKit checkout's
`Tools/Scripts/linux-webkit/build.sh`. The SDK must include the local Automation
connection, binary request setters, immediate page closure and nullable cookie
replacement APIs. A distribution WebKitGTK package cannot supply these APIs.

On the validated Ubuntu 26.04 x64 environment:

```sh
sudo apt-get install clang pkg-config nlohmann-json3-dev libgtk-4-dev libsoup-3.0-dev xvfb xauth dbus-x11
python3 tools/webkit/build.py --sdk /opt/brimp/sdk/webkit-curl
```

The builder compiles `main-glib.cpp`, creates `target/webkit/brimp-webkit`, and
checks the loaded library through a real protocol handshake under Xvfb. Keep
the SDK at its installation prefix, including its browser subprocesses and
resources. The launcher selects that SDK's libraries and directly executes the
host so Brimp owns its process lifetime. GTK, font and other SDK system
dependencies must also be installed; this development launcher is not a
self-contained distribution.

Run applications as a normal user. On a desktop the host uses the existing
display and D-Bus session. On a headless machine with `xvfb` and `dbus-daemon`
installed, Brimp starts a private Xvfb display, session bus and
`XDG_RUNTIME_DIR` automatically and removes them when the last session closes.
Concurrent sessions in one process share these helpers. Xvfb selects an unused
display and reports when it is ready; no `xvfb-run` wrapper is needed. The
application's environment is unchanged, and startup failures clean up any
helpers already started. Missing executables produce an installation hint.
Set `BRIMP_WEBKIT_HEADLESS=off` to require an existing display/bus, or
`require` to force private ones. `BRIMP_WEBKIT_XVFB` and
`BRIMP_WEBKIT_DBUS_DAEMON` select helper executables;
`BRIMP_WEBKIT_XVFB_SCREEN` overrides the default `1280x1024x24` screen.
The host retains WebKit's process sandbox. Its
Automation and Inspector connection uses inherited pipes and does not open a
debugging port.

## Select WebKit

These examples use the installed companion and the
[local tutorial server](/quick-start/#1-start-the-example-site).
Both print `200 Brimp tutorial`.

```python
import brimp

with brimp.Session(engine="webkit") as session:
    page = session.get("http://127.0.0.1:8765/")
    print(page.status_code, page.evaluate("document.title"))
```

```js
import { createSession } from '@brimp/brimp';

const session = await createSession({ engine: 'webkit' });
try {
  const page = await session.get('http://127.0.0.1:8765/');
  console.log(page.statusCode, await page.evaluate('document.title'));
} finally {
  await session.close();
}
```

`brimp.AsyncSession` accepts the same engine options. To test a local build,
pass `executable_path="target/webkit/brimp-webkit"` in Python or
`executablePath: 'target/webkit/brimp-webkit'` in Node.js.
Each session owns a helper and a persistent WebKit data store that is removed
when the session closes. Pages within a session share cookies and browser
storage.

### Open visible windows

Set `headless=False` in Python or `headless: false` in Node. Keep the session
open while inspecting the page.

```python
import brimp

with brimp.Session(engine="webkit", headless=False) as session:
    session.get("https://example.com")
    input("Press Enter to close the session…")
```

```js
import { createInterface } from 'node:readline/promises';
import { createSession } from '@brimp/brimp';

const session = await createSession({
  engine: 'webkit',
  headless: false,
});
const terminal = createInterface({ input: process.stdin, output: process.stdout });
try {
  await session.get('https://example.com');
  await terminal.question('Press Enter to close the session…');
} finally {
  terminal.close();
  await session.close();
}
```

On macOS, windows are hidden by default. Headed pages and popups each open
in a resizable window that accepts mouse and keyboard input. Closing a window
closes its page. Rebuild the macOS host for headed support. Custom launchers
must forward the `--headed` argument.

On Linux, GTK uses the desktop when available and starts Xvfb when needed.
Explicit `false` requires `DISPLAY` or `WAYLAND_DISPLAY`. Explicit `true`
uses a private Xvfb display even on a desktop. Both override automatic display
selection and the display preference in `BRIMP_WEBKIT_HEADLESS`.
The `rust` and `webkit-wpe` engines reject headed mode.

### WebKit behavior and limitations

The host presents the Safari application token, hides
`navigator.webdriver` (the Cocoa policy on macOS and
`WebKitSettings:navigator-webdriver-enabled` on GTK/WPE). GTK uses a screen-sized
visible window; WPE uses a 1280×720 headless view.

WebKit sessions default to an empty plugin list. Logical clocks, diagnostics,
persistent runtime storage, runtime subsystem plugins and `network.fingerprint`
profiles are rejected. `profile`, `user_agent`, `languages` and `platform`
configure the page environment through the WebKit host's profile overrides. The
overridden fields are `identity` (`user_agent`, `app_name`, `app_code_name`,
`app_version`, `product`, `product_sub`, `vendor`, `vendor_sub`, `platform`,
`locale`, `languages`, `timezone`, `onLine`, `cookieEnabled`, `webdriver`),
`device` (`hardware_concurrency`, `max_touch_points`), `screen` (size, available
rect, depth, orientation, `device_pixel_ratio`), `window` (`inner_*`, `outer_*`,
`screen_x`, `screen_y`), `mediaQueries` (`prefers_color_scheme`,
`prefers_reduced_motion`, `prefers_contrast`, `pointer`, `hover`), `timing`
(`navigation_start_offset_ms`, `dom_content_loaded_ms`, `load_event_ms`),
`webgl` (`vendor`, `renderer`, `unmasked_vendor`, `unmasked_renderer`) and
`navigatorPlugins.pdfViewerEnabled`. Fields the WebKit build does not override
keep WebKit's native values.

WebKit uses its own network stack; curl proxy settings are rejected and a
network fingerprint does not configure it. The `impersonate` session option or
the profile's `network.impersonation` is forwarded to the host as
`WEBKIT_CURL_IMPERSONATE`, selecting the curl-impersonate profile used by the
WebKit network process instead of the `safari270` default. Per-request presets
are rejected because the WebKit transport belongs to the page.

The initial adapter covers navigation, response snapshots, evaluation and
handles, selectors and locators, waits, native mouse/keyboard input, page events,
popups, initialization scripts, cookies and cache clearing. Routing, streaming,
file uploads, drag-and-drop, extraction and cross-origin frame locators still
need backend implementations. Unsupported operations raise an error.
Mutation, WebSocket, EventSource and pre-creation popup event subscriptions are
also unsupported. Request snapshots require HTTP(S); custom redirect policies and
keyboard modifiers are not implemented yet.
Set page headers before navigation when changing an existing session header;
conflicting per-request overrides are rejected.
Inspector can coalesce repeated response headers. Byte access preserves the
resource bytes after transport decompression, before character decoding.

Mouse movement supports `steps` in both WebKit hosts. The adapter sends ordered
native samples from the last acknowledged pointer position, including positions
set by selector clicks and hovers. Held mouse buttons and their modifiers carry
through movement. Mouse operations on a page run serially, and all samples share
one operation timeout. Cancellation stops further samples; an event already sent
to WebKit may still complete. Native coordinate rounding and viewport bounds
apply to each sample; rendering can also produce repeated hover events at the
same position. Rebuild the hosts to include native command ordering after
cancellation.
The macOS host gives hidden windows virtual focus so WebKit delivers hover
events without activating the desktop application. In headed mode, bring the
window to the foreground for hover interactions.

Timeouts and cancellation stop polling and pending promise operations. If a
synchronous script blocks its content process, cancellation terminates that
process; affected pages close. This prevents an infinite loop from continuing
after its caller has returned. Private controller references stay in Inspector
and are never installed as `__brimp*` properties on the page.

## Run shared contracts

```sh
export BRIMP_WEBKIT_EXECUTABLE="$PWD/target/webkit/brimp-webkit"
PYTHONPATH=bindings/python/python python3 -m pytest bindings/python/tests/test_browser_backend.py
node --test bindings/node/test/browser-backend.test.mjs
```

These fixtures run against both engines and cover actual local HTTP responses,
non-UTF-8 response bytes, binary request bodies, redirects, script execution,
trusted input, cookies, handles, popups, process exit and cancellation.
Without the environment variable, WebKit cases are skipped. A configured but
broken helper fails the tests.

On Linux, after building the bindings and configuring their native SDK
environment, run both suites with automatic display/session startup:

```sh
bash tools/webkit/test-linux.sh target/webkit/brimp-webkit
```

Set `PYTHON` if the pytest environment uses a different Python executable.
The runner clears the inherited display and session environment so the tests
exercise Brimp's bootstrap, including concurrent sessions and helper cleanup.
The engine's separate `Tools/Scripts/linux-webkit/test.sh` verifies the HTTP,
TLS, HTTP/2, proxy and WebSocket transport against the installed SDK. Both
levels of tests are needed: an engine build alone does not validate Brimp's
`engine="webkit"` integration.

## Linux WPE

`engine="webkit-wpe"` selects the WPE 2.0 headless port on Linux. It shares
Brimp's WebKit protocol, curl-impersonate transport and page API. It uses WPE's
native headless display and requires no X server or Wayland compositor.
The runtime supplies a private D-Bus session and runtime directory when needed.

Build the fork with `BRIMP_WEBKIT_PORT=wpe` using the
[Linux development runner](https://github.com/lexiforest/brimp/blob/main/tools/linux/README.md),
then build the embedding host:

```sh
python3 tools/webkit/build.py --port wpe --sdk /opt/brimp/development/sdk/webkit-wpe-curl
```

```python
import brimp

with brimp.Session(
    engine="webkit-wpe",
    executable_path="target/webkit/brimp-webkit-wpe",
) as session:
    page = session.get("https://example.com")
    print(page.html())
```

Node uses `createSession({ engine: 'webkit-wpe', executablePath: '/absolute/path/to/brimp-webkit-wpe' })`.
Run the shared Python/Node contracts with
`BRIMP_WEBKIT_PORT=wpe bash tools/webkit/test-linux.sh target/webkit/brimp-webkit-wpe`.

To bundle both Linux backends, build both SDKs on Ubuntu 24.04 for the
companion's `manylinux_2_39` baseline, then pass the separately packaged WPE SDK with
`tools/webkit/package.py --sdk <gtk-sdk> --wpe-sdk <wpe-sdk> --out <directory>`.
The companion locators accept `brimp_webkit.executable_path(engine="webkit-wpe")`
and `require('@brimp/webkit').executablePath('webkit-wpe')`; Brimp calls these
automatically when `executable_path`/`executablePath` is omitted. A package
without WPE reports that the engine is unavailable. Linux companion releases
bundle and test both GTK and WPE from `webkit-v-27.2.post15`.
