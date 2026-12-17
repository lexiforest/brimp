"""Run a Google search with Brimp's WebKit engine and read the results.

Google answers the first request with a small enablejs stub and builds the
results page in JavaScript, so poll for the result links instead of reading the
initial HTML. There is no CAPTCHA when the environment is consistent; in a
container make sure the timezone matches the exit IP's region (for example
TZ=America/Los_Angeles on a US address), otherwise Google may redirect to
/sorry/index.
"""

import json
import time

import brimp

URL = "https://www.google.com/search?q=brimp&oq=brimp"


def main():
    with brimp.Session(engine="webkit", timeout=60) as session:
        page = session.get(URL)
        deadline = time.monotonic() + 20
        results = []
        while time.monotonic() < deadline:
            results = json.loads(
                page.evaluate(
                    "JSON.stringify([...document.querySelectorAll('a h3')].map(h => h.innerText))"
                )
            )
            if results or "/sorry" in page.evaluate("location.href"):
                break
            time.sleep(0.5)

        print("url:", page.evaluate("location.href"))
        print("title:", page.evaluate("document.title"))
        for title in results[:5]:
            print("-", title)


if __name__ == "__main__":
    main()
