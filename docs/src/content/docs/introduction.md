---
title: Introduction
description: Use browser JavaScript from a request-and-response workflow.
---

Brimp fetches web pages, runs their JavaScript, and gives you the updated HTML.
Use it from Python, Node.js, or the command line to extract content or automate
small DOM workflows.

## When an HTTP response is not enough

A site may return an HTML shell and use JavaScript to add its useful content.
An HTTP client retrieves the shell. Brimp also executes the page's scripts, so
you can query the document they create, follow links, fill forms, and extract text.

You keep a familiar request-and-response workflow: open a session, request a
page, inspect the result, then close the session. The [quick start](/quick-start/)
shows a heading changing from `Waiting for JavaScript` to `Hello from JavaScript`.

## The objects you work with

- A **session** owns pages and shares cookies, connections, and request defaults.
- A **page** holds the HTTP response and the current document. Its JavaScript can
  change that document after the response arrives.
- The **DOM** is the document tree you query and edit. `page.text` reads the
  original response; `page.html()` serializes the current DOM.

Python offers synchronous `brimp.Session` and asyncio `brimp.AsyncSession`.
Node.js operations return Promises. The CLI supports shell workflows.

## Choose how to run the page

Start with the default Rust engine for fetching, DOM interaction, and article
extraction. It runs JavaScriptCore, Lexbor, and curl-impersonate in your process.
It measures basic element boxes and text without painting the page. Some browser
APIs are placeholders so scripts can continue running. Check the
[browser support reference](/web-platform/) before relying on their results.

If a click depends on browser layout or you want to watch the page in a window,
[choose a WebKit engine](/guides/automation/#choose-an-engine) in Python or
Node.js. WebKit runs in a separate process and handles layout and input.
For screenshots or CDP access, use a tool such as Playwright.

## Start with one workflow

1. [Install the Python package, Node.js package, or CLI](/install/).
2. [Read your first live page](/quick-start/).
3. Continue with the [Python](/examples/python/), [Node.js](/examples/node/), or
   [CLI](/examples/cli/) tutorial.

For how the engine, DOM, networking, and plugins fit together, see
[Architecture](/architecture/javascript-runtime/).
