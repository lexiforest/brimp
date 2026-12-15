"""Release ordering and retries without writing to the npm registry."""

import base64
import hashlib
import io
import json
import subprocess
import tarfile
import urllib.error

import pytest

import publish_npm


def archive(directory, name, **extra):
    path = directory / (name.split("/")[1] + ".tgz")
    manifest = {
        "name": name,
        "version": "1.2.3",
        "repository": {"url": "git+https://github.com/lexiforest/brimp.git"},
        **extra,
    }
    data = json.dumps(manifest).encode()
    with tarfile.open(path, "w:gz") as tar:
        member = tarfile.TarInfo("package/package.json")
        member.size = len(data)
        tar.addfile(member, io.BytesIO(data))
    return path


@pytest.mark.parametrize("tag,root", [("v1.2.3", "brimp"), ("webkit-v1.2.3", "webkit")])
def test_native_packages_visible_before_wrapper_and_safe_retry(tmp_path, monkeypatch, tag, root):
    name = f"@brimp/{root}"
    platforms = {f"{name}-darwin-arm64": "1.2.3", f"{name}-linux-x64": "1.2.3"}
    wrapper = archive(tmp_path, name, optionalDependencies=platforms)
    natives = [archive(tmp_path, key) for key in platforms]
    uploads = []
    visible = {}

    def lookup(url, timeout):
        package = url.split("%2f")[1]
        if package not in visible:
            raise urllib.error.HTTPError(url, 404, "missing", {}, None)
        return io.BytesIO(json.dumps({"versions": {"1.2.3": visible[package]}}).encode())

    def upload(command, check):
        path = command[2]
        assert check and command == [
            "npm",
            "publish",
            path,
            "--access",
            "public",
            "--ignore-scripts",
        ]
        if path == wrapper:
            assert set(visible) == {path.stem for path in natives}
        uploads.append(path)

    def propagate(seconds):
        for path in uploads:
            digest = base64.b64encode(hashlib.sha512(path.read_bytes()).digest()).decode()
            visible[path.stem] = {"dist": {"integrity": "sha512-" + digest}}

    monkeypatch.setattr(publish_npm.urllib.request, "urlopen", lookup)
    monkeypatch.setattr(subprocess, "run", upload)
    monkeypatch.setattr(publish_npm.time, "sleep", propagate)
    publish_npm.publish(tmp_path, tag)
    publish_npm.publish(tmp_path, tag)
    assert uploads == [*natives, wrapper]

    visible[natives[0].stem]["dist"]["integrity"] = "sha512-other"
    with pytest.raises(RuntimeError, match="different contents"):
        publish_npm.publish(tmp_path, tag)
    assert uploads == [*natives, wrapper]


def test_incomplete_or_wrong_release_never_publishes(tmp_path, monkeypatch):
    monkeypatch.setattr(subprocess, "run", lambda *a, **kw: pytest.fail("unexpected publish"))
    archive(tmp_path, "@brimp/webkit", optionalDependencies={"@brimp/webkit-linux-x64": "1.2.3"})
    with pytest.raises(ValueError, match="exact platform"):
        publish_npm.publish(tmp_path, "webkit-v1.2.3")
    with pytest.raises(ValueError, match="Unexpected package"):
        publish_npm.publish(tmp_path, "v1.2.3")
    with pytest.raises(ValueError, match="wrong version"):
        publish_npm.publish(tmp_path, "webkit-v2.0.0")
