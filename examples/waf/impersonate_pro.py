"""Pass the Cloudflare managed challenge on fp-cf.impersonate.pro.

The Turnstile widget lives in a closed shadow root. page.query_selector_all()
sees into closed shadow roots through WebKit's DOM inspector, so the widget
iframe can be located and clicked without reading its internals.

Two details decide the result:
- the click must arrive after a dwell of roughly 6-10 seconds; an immediate
  click never clears the challenge;
- the pointer is moved to the checkbox (30 px in from the frame's left edge at
  mid-height) before pressing.
"""

import random
import time

import brimp

URL = "https://fp-cf.impersonate.pro/cloudflare/protected"
CHECKBOX_INSET = 30
MIN_WIDTH = 100
MIN_HEIGHT = 40
DWELL = (6, 10)


def widget_box(page, timeout=60):
    deadline = time.monotonic() + timeout
    while True:
        for frame in page.query_selector_all("iframe"):
            box = frame.bounding_box()
            if box and box["width"] >= MIN_WIDTH and box["height"] >= MIN_HEIGHT:
                return box
        if time.monotonic() >= deadline:
            raise TimeoutError("the Turnstile widget frame never appeared")
        time.sleep(0.1)


def main():
    with brimp.Session(engine="webkit", timeout=90) as session:
        page = session.get(URL)
        box = widget_box(page)
        print("widget box:", [round(box[key]) for key in ("x", "y", "width", "height")])

        dwell = random.uniform(*DWELL)
        print(f"waiting {dwell:.1f}s before clicking")
        time.sleep(dwell)

        target = (
            box["x"] + CHECKBOX_INSET,
            box["y"] + box["height"] / 2,
        )
        page.mouse.move(target[0] - 80, target[1] - 40, steps=10)
        page.mouse.move(*target, steps=10)
        time.sleep(0.25)
        page.mouse.click(*target, delay=0.1)

        deadline = time.monotonic() + 25
        while time.monotonic() < deadline:
            if any(cookie["name"] == "cf_clearance" for cookie in session.cookies):
                print("cf_clearance set")
                break
            time.sleep(0.25)
        else:
            print("cf_clearance was not set")
            return

        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if page.evaluate("document.title") != "Just a moment...":
                break
            time.sleep(0.25)
        print("title:", page.evaluate("document.title"))


if __name__ == "__main__":
    main()
