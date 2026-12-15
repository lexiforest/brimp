# Python

See the [Python tutorial](https://docs.brimp.ai/examples/python/)
and [development setup](https://docs.brimp.ai/development/).

The default `brimp.Session(engine="rust")` runs in process. For browser layout
and native input, [select an engine](https://docs.brimp.ai/guides/automation/#choose-an-engine)
with `engine="webkit"` or, on headless Linux, `engine="webkit-wpe"`.
`brimp.AsyncSession` accepts the same options.

The Rust engine enables browser plugins by default. An explicit `plugins` list
replaces them; `brimp.Session(plugins=[])` selects core only. Use `brimp.plugins.browser()`
to extend or customize the default set.

```python
import brimp

with brimp.Session(headers={"X-Client": "native-example"}) as session:
    page = session.get("https://example.com")
    page.raise_for_status()
    print(page.status_code, page.url)
    with page.query_selector("h1") as heading:
        heading.set_text_content("Edited in the DOM")
        print(heading.text_content())
    print(page.evaluate("Promise.resolve(document.title)"))
```
