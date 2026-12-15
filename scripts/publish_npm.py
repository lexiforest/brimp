"""Publish the validated release tarballs, waiting for native packages before the wrapper."""

import base64
import hashlib
import json
import subprocess
import sys
import tarfile
import time
import urllib.error
import urllib.request
from pathlib import Path


def published(name, version, integrity):
    url = "https://registry.npmjs.org/" + name.replace("/", "%2f")
    try:
        with urllib.request.urlopen(url, timeout=30) as response:
            metadata = json.load(response)
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return False
        raise
    existing = metadata["versions"].get(version)
    if existing is None:
        return False
    if existing["dist"]["integrity"] != integrity:
        raise RuntimeError(f"{name}@{version} already exists with different contents")
    return True


def publish_batch(packages, version):
    pending = {}
    for name, path in packages.items():
        with path.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha512").digest()
        integrity = "sha512-" + base64.b64encode(digest).decode()
        if published(name, version, integrity):
            print(f"Already published {name}@{version}", flush=True)
            continue
        subprocess.run(
            ["npm", "publish", path, "--access", "public", "--ignore-scripts"], check=True
        )
        pending[name] = integrity

    # npm can accept an upload minutes before it becomes installable.
    deadline = time.monotonic() + 15 * 60
    while pending:
        for name, integrity in list(pending.items()):
            if published(name, version, integrity):
                del pending[name]
        if pending:
            if time.monotonic() >= deadline:
                raise RuntimeError(f"Timed out waiting for npm to serve {', '.join(pending)}")
            time.sleep(20)


def publish(directory, tag):
    if tag.startswith("webkit-v"):
        wrapper, version = "@brimp/webkit", tag.removeprefix("webkit-v")
    elif tag.startswith("v"):
        wrapper, version = "@brimp/brimp", tag.removeprefix("v")
    else:
        raise ValueError(f"Unexpected release tag: {tag}")

    packages = {}
    platforms = {}
    for path in sorted(directory.glob("*.tgz")):
        with tarfile.open(path) as archive:
            manifest = json.load(archive.extractfile("package/package.json"))
        name = manifest["name"]
        if name in packages or manifest["version"] != version:
            raise ValueError(f"Duplicate package or wrong version in {path}")
        if manifest["repository"]["url"] != "git+https://github.com/lexiforest/brimp.git":
            raise ValueError(f"Wrong repository in {path}")
        if name == wrapper:
            platforms = manifest["optionalDependencies"]
        elif not name.startswith(wrapper + "-"):
            raise ValueError(f"Unexpected package: {name}")
        packages[name] = path

    main = packages.pop(wrapper, None)
    if not main or not platforms or platforms != dict.fromkeys(packages, version):
        raise ValueError(f"Expected {wrapper} and its exact platform dependencies")
    publish_batch(packages, version)
    publish_batch({wrapper: main}, version)


if __name__ == "__main__":
    publish(Path("dist/npm"), sys.argv[1])
