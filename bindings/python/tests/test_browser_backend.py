"""Shared engine contracts; set BRIMP_WEBKIT_EXECUTABLE to test the local helper."""

import asyncio
import base64
import os
import shlex
import signal
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import brimp
import pytest


def test_runtime_engine_name_is_rejected():
    with pytest.raises(brimp.InvalidInput, match="engine must be 'rust', 'webkit' or 'webkit-wpe'"):
        brimp.Session(engine="runtime")


def test_headed_requires_platform_webkit():
    with pytest.raises(brimp.InvalidInput, match="headless=false"):
        brimp.Session(headless=False)
    with pytest.raises(brimp.InvalidInput, match="headless=false"):
        brimp.Session(engine="webkit-wpe", executable_path="unused", headless=False)


@pytest.mark.skipif(sys.platform != "darwin", reason="macOS WebKit windows")
def test_webkit_headed_input_and_close(tmp_path):
    executable = os.environ.get("BRIMP_WEBKIT_EXECUTABLE")
    if not executable:
        pytest.skip("BRIMP_WEBKIT_EXECUTABLE is not configured")
    # Hidden pages also report visible to JavaScript. Check the launch mode
    # as well as the first click, before the app necessarily has focus.
    wrapper = tmp_path / "webkit"
    wrapper.write_text(
        f'#!/bin/sh\n[ "$1" = "--headed" ] || exit 1\nexec {shlex.quote(executable)} "$@"\n'
    )
    wrapper.chmod(0o755)
    with brimp.Session(engine="webkit", executable_path=wrapper, headless=False) as session:
        page = session.new_page()
        page.evaluate(
            """document.body.innerHTML = '<button>Go</button><input>';
            document.querySelector('button').onclick = e => window.clicked = e.isTrusted;
            void 0"""
        )
        # macOS can refresh hover at the same position as the window becomes key.
        page.evaluate("""
            window.moves = [];
            addEventListener('mousemove', e => {
                const last = moves.at(-1);
                if (last?.[0] !== e.clientX || last?.[1] !== e.clientY)
                    moves.push([e.clientX, e.clientY, e.isTrusted]);
            });
        """)
        page.mouse.move(42, 42, steps=3)
        assert page.evaluate("window.moves") == [[x, x, True] for x in (14, 28, 42)]
        page.locator("button").click()
        assert page.evaluate("window.clicked") is True
        page.locator("input").fill("hello")
        assert page.evaluate("document.querySelector('input').value") == "hello"
        page.close()
        assert not session.pages
        assert session.new_page().evaluate("6 * 7") == 42


@pytest.fixture(params=["rust", "webkit", "webkit-wpe"])
def engine_options(request):
    options = {"engine": request.param, "plugins": [], "timeout": 15}
    if request.param != "rust":
        executable = os.environ.get(
            "BRIMP_WEBKIT_WPE_EXECUTABLE"
            if request.param == "webkit-wpe"
            else "BRIMP_WEBKIT_EXECUTABLE"
        )
        if not executable:
            pytest.skip("BRIMP_WEBKIT_EXECUTABLE is not configured")
        options["executable_path"] = executable
    return options


@pytest.fixture(params=["webkit", "webkit-wpe"])
def webkit_options(request):
    executable = os.environ.get(
        "BRIMP_WEBKIT_WPE_EXECUTABLE"
        if request.param == "webkit-wpe"
        else "BRIMP_WEBKIT_EXECUTABLE"
    )
    if not executable:
        pytest.skip("BRIMP_WEBKIT_EXECUTABLE is not configured")
    return {"engine": request.param, "executable_path": executable, "timeout": 15}


@pytest.fixture(scope="module")
def backend_server():
    class Handler(BaseHTTPRequestHandler):
        def do_POST(self):
            body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
            if self.path == "/post-redirect":
                self.send_response(303)
                self.send_header("Location", "/page")
                self.end_headers()
                return
            result = b"<title>posted</title>" + base64.b64encode(body)
            self.send_response(201)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(result)))
            self.send_header("X-Client", self.headers.get("X-Client", ""))
            self.end_headers()
            self.wfile.write(result)

        def do_GET(self):
            if self.path == "/redirect":
                self.send_response(302)
                self.send_header("Location", "/page")
                self.end_headers()
                return
            body = (
                b"<meta charset=windows-1252><title>caf\xe9</title>"
                b"<input id=field style='width:150px;height:30px'><button id=go style='width:100px;height:40px'>Go</button>"
                b"<script>window.fromPage = 7; document.querySelector('#go').onclick = e => "
                b"{ window.clicked = e.isTrusted; };</script>"
            )
            if self.path == "/framed":
                body += b"<iframe src='/page?iframe'></iframe>"
            self.send_response(201)
            self.send_header("Content-Type", "text/html; charset=windows-1252")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Set-Cookie", "server_cookie=present; Path=/; HttpOnly")
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    yield f"http://127.0.0.1:{server.server_port}"
    server.shutdown()
    server.server_close()
    thread.join()


def test_navigation_bytes_scripts_input_and_cookies(engine_options, backend_server):
    with brimp.Session(**engine_options) as session:
        page = session.new_page()
        page.get(backend_server + "/page")
        assert page.status_code == 201
        assert b"caf\xe9" in page.content
        assert page.evaluate("document.title") == "caf\xe9"
        assert page.evaluate("fromPage") == 7
        assert "<button" in page.html()
        page.locator("#field").fill("hello")
        assert page.evaluate("document.querySelector('#field').value") == "hello"
        page.locator("#go").click()
        assert page.evaluate("clicked") is True
        assert page.evaluate("navigator.webdriver") is False
        if engine_options["engine"] == "webkit" and sys.platform == "darwin":
            assert page.evaluate("outerHeight > innerHeight") is True
            assert page.evaluate("document.visibilityState") == "visible"
        assert any(cookie["name"] == "server_cookie" for cookie in session.cookies)
        session.set_cookie(backend_server, "shared", "yes")
        other = session.new_page()
        other.get(backend_server + "/page")
        assert "shared=yes" in other.evaluate("document.cookie")
        session.clear_cookies()
        assert session.cookies == []


def test_binary_request_body_and_redirect_metadata(engine_options, backend_server):
    with brimp.Session(**engine_options) as session:
        page = session.new_page()
        body = bytes([0, 255, 128, 65])
        page.post(backend_server + "/posted", content=body, headers={"X-Client": "brimp"})
        assert page.content == b"<title>posted</title>" + base64.b64encode(body)
        assert ("x-client", "brimp") in [(name.lower(), value) for name, value in page.headers]
        assert page.request_info["body"] == body
        page.post(backend_server + "/post-redirect", content=body)
        assert page.request_info["method"] == "GET"
        assert page.request_info["body"] is None
        assert len(page.history) == 1


def test_handles_navigation_waits_and_private_state(engine_options, backend_server):
    with brimp.Session(**engine_options) as session:
        page = session.new_page()
        page.get(backend_server + "/page")
        handle = page.evaluate_handle("({value: 41})")
        assert handle.call("object => object.value + 1").value() == 42
        assert handle.json_value() == {"value": 41}
        handle.dispose()
        with pytest.raises(brimp.StaleHandle):
            handle.json_value()
        old = page.evaluate_handle("({old: true})")
        page.get(backend_server + "/page?again")
        with pytest.raises(brimp.StaleHandle):
            old.json_value()
        assert (
            page.evaluate("Object.getOwnPropertyNames(window).filter(k => k.startsWith('__brimp'))")
            == []
        )
        with pytest.raises(brimp.Timeout):
            page.wait_for_selector("#absent", timeout=0.05)
        assert page.evaluate("2 + 2") == 4
        page.close()
        assert page not in session.pages


def test_async_cancellation_keeps_page_usable(engine_options, backend_server):
    async def run():
        async with brimp.AsyncSession(**engine_options) as session:
            page = await session.new_page()
            await page.get(backend_server + "/page")
            task = asyncio.create_task(page.wait_for_function("false", timeout=None))
            await asyncio.sleep(0.05)
            task.cancel()
            with pytest.raises(asyncio.CancelledError):
                await task
            assert await page.evaluate("42") == 42

    asyncio.run(run())


def test_document_identity_redirects_and_popup_ownership(engine_options, backend_server):
    with brimp.Session(**engine_options) as session:
        page = session.new_page()
        page.get(backend_server + "/framed")
        assert page.url == backend_server + "/framed"
        assert b"<iframe" in page.content
        page.get(backend_server + "/redirect")
        assert page.url == backend_server + "/page"
        assert len(page.history) == 1
        with page.expect_popup(timeout=10) as opened:
            page.evaluate(
                "void (window.child = window.open(" + repr(backend_server + "/page") + "))"
            )
        child = opened.value
        assert child in session.pages
        assert child.evaluate("document.title") == "caf\xe9"
        child.close()
        assert child not in session.pages
        # WebKit closes the host page immediately, then notifies the opener's
        # content process on a subsequent run-loop turn.
        page.wait_for_function("child.closed", timeout=10)
        assert page.evaluate("child.closed") is True
        destination = backend_server.replace("127.0.0.1", "localhost") + "/page"
        page.get(destination)
        assert page.url == destination
        assert page.evaluate("document.title") == "caf\xe9"


def test_html_loading_skips_scripts_and_handles_remain_private(engine_options):
    with brimp.Session(**engine_options) as session:
        page = session.new_page()
        page.load_html(
            "<title>loaded</title><script>window.shouldNotRun = true</script>",
            url="https://fixture.test/document",
        )
        assert page.current_url() == "https://fixture.test/document"
        assert page.evaluate("typeof window.shouldNotRun") == "undefined"
        assert page.evaluate("document.title") == "loaded"
        page.evaluate("setTimeout(() => window.afterLoad = 42, 10)")
        assert page.wait_for_function("() => window.afterLoad", timeout=5) == 42
        assert page.evaluate("({value: 42, bytes: new Uint8Array([0, 255])})") == {
            "value": 42,
            "bytes": bytes([0, 255]),
        }


def test_closed_shadow_roots_are_queryable(engine_options):
    """Page queries reach into shadow roots, including closed ones."""
    with brimp.Session(**engine_options) as session:
        page = session.new_page()
        page.load_html(
            '<body style="margin:0"><div id="host"></div><div class="light">l</div></body>'
        )
        page.evaluate(
            """(() => {
              const root = document.getElementById('host').attachShadow({mode: 'closed'});
              root.innerHTML =
                "<iframe id='frame' data-kind='widget' style='width:300px;height:65px'></iframe>";
              window.__closed = root.querySelector('iframe');
            })()"""
        )
        # Untouched page semantics: light queries only see the light tree.
        assert page.evaluate("document.querySelectorAll('iframe').length") == 0
        assert page.evaluate("document.getElementById('host').shadowRoot") is None
        handles = page.query_selector_all("iframe")
        assert len(handles) == 1
        assert handles[0].get_attribute("id") == "frame"
        assert handles[0].get_attribute("data-kind") == "widget"
        assert "data-kind=" in handles[0].html()
        assert page.query_selector("iframe").get_attribute("id") == "frame"
        assert page.query_selector_all("iframe[data-kind='widget']")
        assert page.query_selector_all("iframe[data-kind='other']") == []
        if engine_options["engine"] != "rust":
            # The Rust engine does not lay out shadow trees yet, so geometry
            # is only meaningful where the browser owns layout.
            box = handles[0].bounding_box()
            assert (box["width"], box["height"]) == (304, 69)
        # Light DOM results still come first and stay strict for single queries.
        assert page.query_selector("div").get_attribute("id") == "host"
        assert len(page.query_selector_all("div")) == 2


def test_webkit_stops_synchronous_infinite_script(webkit_options, backend_server):
    with brimp.Session(**webkit_options) as session:
        page = session.new_page()
        page.get(backend_server + "/page")
        started = time.monotonic()
        with pytest.raises(brimp.Timeout):
            page.evaluate("while (true) {}", timeout=0.1)
        assert time.monotonic() - started < 5
        with pytest.raises(brimp.Closed):
            page.evaluate("42")


def test_webkit_init_scripts_frames_and_session_isolation(webkit_options, backend_server):
    with brimp.Session(**webkit_options) as session:
        page = session.new_page()
        page.add_init_script("window.initializedBeforePage = typeof window.fromPage")
        page.get(backend_server + "/framed")
        assert page.evaluate("initializedBeforePage") == "undefined"
        assert page.evaluate("frames[0].initializedBeforePage") == "undefined"
        page.get(backend_server + "/page?again")
        assert page.evaluate("initializedBeforePage") == "undefined"
        other = session.new_page()
        other.get(backend_server + "/page")
        assert other.evaluate("'initializedBeforePage' in window") is False
        session.set_cookie(backend_server, "isolated", "yes")
        page.clear_cache()
        assert any(cookie["name"] == "isolated" for cookie in session.cookies)
        with brimp.Session(**webkit_options) as separate:
            assert separate.cookies == []
        session.clear_cookies()
        assert page.evaluate("document.cookie") == ""


def test_webkit_process_exit_rejects_pending_calls(webkit_options, backend_server, tmp_path):
    pid_file = tmp_path / "pid"
    wrapper = tmp_path / "webkit"
    wrapper.write_text(
        "#!/bin/sh\n"
        f"echo $$ > {shlex.quote(str(pid_file))}\n"
        f"exec {shlex.quote(webkit_options['executable_path'])}\n"
    )
    wrapper.chmod(0o755)
    webkit_options["executable_path"] = str(wrapper)
    with brimp.Session(**webkit_options) as session, ThreadPoolExecutor() as executor:
        page = session.new_page()
        page.get(backend_server + "/page")
        pending = executor.submit(page.wait_for_function, "false", timeout=None)
        time.sleep(0.05)
        os.kill(int(pid_file.read_text()), signal.SIGKILL)
        with pytest.raises(brimp.Closed):
            pending.result(timeout=5)


def mouse_page(session):
    page = session.new_page()
    page.load_html(
        '<div id="target" style="position:absolute;left:80px;top:80px;'
        'width:40px;height:40px"></div>',
        url="https://fixture.test/mouse",
    )
    page.evaluate("""
        globalThis.moves = [];
        addEventListener('mousemove', e => {
            const sample = [e.clientX, e.clientY, e.buttons, e.isTrusted,
                e.altKey, e.ctrlKey, e.metaKey, e.shiftKey];
            // WebKit may refresh hover at the same position during rendering.
            if (JSON.stringify(moves.at(-1)) !== JSON.stringify(sample))
                moves.push(sample);
        });
    """)
    return page


def test_webkit_mouse_interpolation_and_dragging(webkit_options):
    with brimp.Session(**webkit_options) as session:
        page = mouse_page(session)
        page.mouse.move(40, 40)
        page.evaluate("moves = []")
        page.mouse.move(100, 100, steps=3)
        assert page.evaluate("moves") == [
            [x, x, 0, True, False, False, False, False] for x in (60, 80, 100)
        ]
        page.mouse.down(modifiers=1 | 8)
        page.evaluate("moves = []")
        page.mouse.move(160, 100, steps=3)
        assert page.evaluate("moves") == [
            [x, 100, 1, True, True, False, False, True] for x in (120, 140, 160)
        ]
        page.mouse.up()
        page.evaluate("moves = []")
        page.mouse.move(180, 100)
        assert page.evaluate("moves") == [[180, 100, 0, True, False, False, False, False]]
        page.mouse.down(modifiers=4)
        page.evaluate("moves = []")
        page.mouse.move(200, 100)
        assert page.evaluate("moves") == [[200, 100, 1, True, False, False, True, False]]
        page.mouse.up()


@pytest.mark.parametrize("dx, dy", [(0, 120), (-40, 60)])
def test_webkit_mouse_wheel_pixel_deltas(webkit_options, dx, dy):
    with brimp.Session(**webkit_options) as session:
        page = mouse_page(session)
        page.mouse.move(180, 100)
        page.evaluate("""
            document.body.style.height = '2000px';
            globalThis.wheels = [];
            addEventListener('wheel', e => {
                e.preventDefault();
                wheels.push([e.deltaX, e.deltaY, e.deltaMode, e.isTrusted]);
            }, {passive: false});
        """)
        # Flush the updated wheel-event region through native rendering.
        page.evaluate(
            "new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))"
        )
        page.mouse.wheel(dx, dy)
        page.wait_for_function("wheels.length > 0", timeout=2)
        assert page.evaluate("wheels") == [[dx, dy, 0, True]]


def test_webkit_mouse_starts_at_selector_position_and_is_per_page(webkit_options):
    with brimp.Session(**webkit_options) as session:
        page = mouse_page(session)
        other = mouse_page(session)
        other.mouse.move(200, 200)
        for action in (page.hover, page.click):
            action("#target")
            page.evaluate("moves = []")
            page.mouse.move(160, 100, steps=3)
            assert page.evaluate("moves.map(e => e.slice(0, 2))") == [
                [120, 100],
                [140, 100],
                [160, 100],
            ]
        other.evaluate("moves = []")
        other.mouse.move(240, 200, steps=2)
        assert other.evaluate("moves.map(e => e.slice(0, 2))") == [[220, 200], [240, 200]]


def test_webkit_concurrent_mouse_moves_do_not_interleave(webkit_options):
    with brimp.Session(**webkit_options) as session, ThreadPoolExecutor(2) as executor:
        page = mouse_page(session)
        page.mouse.move(40, 40)
        page.evaluate("moves = []")
        barrier = threading.Barrier(2)

        def move(x):
            barrier.wait(timeout=5)
            page.mouse.move(x, 40, steps=4)

        pending = [executor.submit(move, x) for x in (120, 200)]
        for future in pending:
            future.result(timeout=10)
        xs = page.evaluate("moves.map(e => e[0])")
        assert xs in (
            [60, 80, 100, 120, 140, 160, 180, 200],
            [80, 120, 160, 200, 180, 160, 140, 120],
        )


def test_webkit_mouse_cancellation_stops_samples_and_releases_lock(webkit_options):
    from brimp._brimp import _Cancellation

    with brimp.Session(**webkit_options) as session, ThreadPoolExecutor(2) as executor:
        page = mouse_page(session)
        page.mouse.move(40, 40)
        page.evaluate("moves = []")
        token = _Cancellation()
        pending = executor.submit(token.run, lambda: page.mouse.move(400, 400, steps=10000))
        time.sleep(0.1)
        token.cancel()
        with pytest.raises(brimp.RuntimeError, match="cancelled"):
            pending.result(timeout=5)
        # A command already dispatched can finish after cancellation. A subsequent
        # move must acquire the released lock and restore a known position.
        page.mouse.move(100, 100)
        page.evaluate("moves = []")
        page.mouse.move(140, 100, steps=2)
        assert page.evaluate("moves.map(e => e.slice(0, 2))") == [[120, 100], [140, 100]]


def test_webkit_mouse_samples_share_one_deadline(webkit_options):
    with brimp.Session(**{**webkit_options, "timeout": 2}) as session:
        page = mouse_page(session)
        page.mouse.move(40, 40)
        started = time.monotonic()
        with pytest.raises(brimp.Timeout):
            page.mouse.move(400, 400, steps=10000)
        assert time.monotonic() - started < 5
        page.mouse.move(100, 100)
        assert page.evaluate("moves.at(-1).slice(0, 2)") == [100, 100]
