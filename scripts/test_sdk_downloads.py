"""Authentication and integrity checks that run without access to the private SDKs."""

import hashlib
import io
import json
import urllib.request

import prepare_native
import pytest
import webkit_release


@pytest.fixture(autouse=True)
def clean_release_cache():
    webkit_release._asset_ids.cache_clear()


def test_private_asset_requires_token(monkeypatch):
    monkeypatch.delenv("WEBKIT_TOKEN", raising=False)
    with pytest.raises(RuntimeError, match="WEBKIT_TOKEN"):
        webkit_release.open_asset("test-tag", "SHA256SUMS")


def test_private_asset_uses_pinned_tag_and_drops_token_on_redirect(monkeypatch):
    monkeypatch.setenv("WEBKIT_TOKEN", "test-only")
    tag = prepare_native.JSC_VERSION
    asset = prepare_native.TARGETS["aarch64-apple-darwin"].jsc
    base = "https://api.github.com/repos/lexiforest/brimp-webkit/releases/"
    requests = []

    def urlopen(request, **kwargs):
        requests.append(request.full_url)
        assert request.get_header("Authorization") == "Bearer test-only"
        if request.full_url == base + "tags/" + tag:
            payload = {"assets": [{"name": asset.filename, "id": 23}]}
            return io.BytesIO(json.dumps(payload).encode())
        assert request.get_header("Accept") == "application/octet-stream"
        redirected = urllib.request.HTTPRedirectHandler().redirect_request(
            request, None, 302, "Found", {}, "https://storage.example/sdk"
        )
        assert not redirected.has_header("Authorization")
        return io.BytesIO(b"archive")

    monkeypatch.setattr(urllib.request, "urlopen", urlopen)
    with asset.open() as response:
        assert response.read() == b"archive"
    with pytest.raises(RuntimeError, match="Missing WebKit release asset"):
        webkit_release.open_asset(tag, "missing")
    assert requests == [base + "tags/" + tag, base + "assets/23"]


def test_public_curl_download_never_uses_webkit_token(monkeypatch):
    monkeypatch.setenv("WEBKIT_TOKEN", "test-only")
    asset = prepare_native.TARGETS["x86_64-unknown-linux-gnu"].curl

    def urlopen(url, **kwargs):
        assert url == f"{prepare_native.CURL_BASE_URL}/{asset.filename}"
        return io.BytesIO(b"curl")

    monkeypatch.setattr(urllib.request, "urlopen", urlopen)
    with asset.open() as response:
        assert response.read() == b"curl"


def test_cached_sdk_requires_matching_checksum(tmp_path, monkeypatch):
    asset = prepare_native.Asset("jsc.tar.gz", hashlib.sha256(b"verified").hexdigest())
    path = tmp_path / asset.filename
    path.write_bytes(b"verified")
    monkeypatch.delenv("WEBKIT_TOKEN", raising=False)
    assert prepare_native.download(asset, tmp_path) == path
    path.write_bytes(b"corrupt")
    monkeypatch.setattr(prepare_native, "open_asset", lambda *_: io.BytesIO(b"wrong"))
    with pytest.raises(RuntimeError, match="SHA-256 mismatch"):
        prepare_native.download(asset, tmp_path)
    assert not path.exists()
