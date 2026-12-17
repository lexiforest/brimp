# Examples

The [script harness examples](harness/) run the same browser function repeatedly
from Node, Python or the CLI, using controlled network responses and logical time.
They inspect grouped API dependencies through the existing Session/Page API; see
the [debugging tutorial](../docs/src/content/docs/examples/debugging.md).

The [graphics/audio example](plugins/graphics-audio.js) demonstrates JavaScript
state and explicit asynchronous host extensions. The [worker host example](plugins/node-host-worker.mjs)
shows how to provide execution through the plugin bridge. The [SQLite storage
backend](plugins/sqlite_storage.py) demonstrates durable, origin-partitioned
transactions through the hostStorage plugin.

Native Python and Node usage is documented in [bindings](../bindings/README.md).

The [WAF examples](waf/) are two small Python recipes for pages that challenge
non-browser clients: the Cloudflare managed challenge on
`fp-cf.impersonate.pro` (dwell, then click the Turnstile widget) and a Google
search whose results are rendered by JavaScript. Both use the WebKit engine's
native pointer input.

Larger standalone challenge reproductions live in the sibling
[brimp-examples](https://github.com/lexiforest/brimp-examples) repository.
