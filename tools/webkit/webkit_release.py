"""Download private WebKit release assets using only the Python standard library."""

import json
import os
import urllib.request
from functools import cache
from pathlib import Path
from urllib.parse import quote

CONFIG = Path(__file__).with_name("release.json")


def _request(path, accept):
    token = os.environ.get("WEBKIT_TOKEN")
    if not token:
        raise RuntimeError("Set WEBKIT_TOKEN with Contents read access to lexiforest/brimp-webkit")
    repository = json.loads(CONFIG.read_text())["repository"]
    url = f"https://api.github.com/repos/{repository}/releases/{path}"
    request = urllib.request.Request(url, headers={"Accept": accept})
    # GitHub can redirect an asset request to a signed storage URL.
    request.add_unredirected_header("Authorization", f"Bearer {token}")
    return urllib.request.urlopen(request, timeout=120)


@cache
def _asset_ids(tag):
    with _request(f"tags/{quote(tag, safe='')}", "application/vnd.github+json") as response:
        return {asset["name"]: asset["id"] for asset in json.load(response)["assets"]}


def open_asset(tag, filename):
    asset_id = _asset_ids(tag).get(filename)
    if asset_id is None:
        raise RuntimeError(f"Missing WebKit release asset {filename} in {tag}")
    return _request(f"assets/{asset_id}", "application/octet-stream")
