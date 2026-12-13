#!/usr/bin/env python3
"""Writes a release's latest.json — the Tauri updater manifest — in one pass.

    GITHUB_TOKEN=... tool/release/manifest.py <release-id> <tag> <semver>
    QN_ASSETS_JSON=assets.json tool/release/manifest.py <release-id> <tag> <semver> --dry-run

Ported from TREM-Lite (tool/release/manifest.py). When no `.sig` updater
artifacts exist on the release (before updater signing is enabled), this exits
cleanly without uploading an empty manifest.
"""

import datetime
import json
import os
import pathlib
import re
import sys
import urllib.request

REPO = os.environ.get("GITHUB_REPOSITORY", "ExpTechTW/QuakeNeko")

# The friendly names scripts/rename-release-assets.mjs gives the assets:
# QuakeNeko-<label>-<os>-<arch>.<ext>
NAME = re.compile(
    r"^QuakeNeko-.+-(?P<os>mac|linux|win)-(?P<arch>x64|arm64|ia32)"
    r"\.(?P<ext>app\.tar\.gz|deb|exe)$"
)
OS = {"mac": "darwin", "linux": "linux", "win": "windows"}
ARCH = {"x64": "x86_64", "arm64": "aarch64", "ia32": "i686"}
INSTALLER = {
    "app.tar.gz": "app",
    "deb": "deb",
    "exe": "nsis",
}
PREFERRED = {"darwin": "app", "windows": "nsis"}


def api(method: str, path: str, **kwargs) -> urllib.request.Request:
    url = path if path.startswith("https://") else f"https://api.github.com/repos/{REPO}/{path}"
    request = urllib.request.Request(url, method=method, **kwargs)
    request.add_header("Authorization", f"Bearer {os.environ['GITHUB_TOKEN']}")
    request.add_header("X-GitHub-Api-Version", "2022-11-28")
    return request


def assets(release_id: str) -> list[dict]:
    fixture = os.environ.get("QN_ASSETS_JSON")
    if fixture:
        return json.loads(pathlib.Path(fixture).read_text())
    out, page = [], 1
    while True:
        request = api("GET", f"releases/{release_id}/assets?per_page=100&page={page}")
        with urllib.request.urlopen(request, timeout=30) as response:
            batch = json.load(response)
        out += batch
        if len(batch) < 100:
            return out
        page += 1


def signature(asset: dict) -> str:
    """A `.sig` asset's contents: the signature, exactly as tauri-action copies it."""
    if "signature" in asset:  # fixture
        return asset["signature"]
    request = api("GET", f"releases/assets/{asset['id']}")
    request.add_header("Accept", "application/octet-stream")
    with urllib.request.urlopen(request, timeout=30) as response:
        return response.read().decode()


def build(tag: str, version: str, listed: list[dict]) -> dict:
    by_name = {a["name"]: a for a in listed}
    platforms: dict[str, dict] = {}
    for name in sorted(by_name):
        match = NAME.match(name)
        sig = by_name.get(f"{name}.sig")
        if not match or not sig:
            continue
        os_ = OS[match["os"]]
        arch = ARCH[match["arch"]]
        installer = INSTALLER[match["ext"]]
        entry = {
            "signature": signature(sig),
            "url": f"https://github.com/{REPO}/releases/download/{tag}/{name}",
        }
        platforms[f"{os_}-{arch}-{installer}"] = entry
        if installer == PREFERRED.get(os_):
            platforms[f"{os_}-{arch}"] = entry
    return {
        "version": version,
        "notes": "",
        "pub_date": datetime.datetime.now(datetime.UTC)
        .isoformat(timespec="milliseconds")
        .replace("+00:00", "Z"),
        "platforms": dict(sorted(platforms.items())),
    }


def main() -> int:
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    if len(args) != 3:
        print(__doc__.split("\n\n")[1], file=sys.stderr)
        return 2
    release_id, tag, version = args
    listed = assets(release_id)
    manifest = build(tag, version, listed)

    if not manifest["platforms"]:
        print("latest.json: no signed updater artifacts on this release — skipped")
        return 0

    body = json.dumps(manifest, indent=2).encode()

    if "--dry-run" in sys.argv:
        sys.stdout.write(body.decode() + "\n")
        return 0

    for asset in listed:
        if asset["name"] == "latest.json":
            urllib.request.urlopen(api("DELETE", f"releases/assets/{asset['id']}"), timeout=30)
    upload = api(
        "POST",
        f"https://uploads.github.com/repos/{REPO}/releases/{release_id}/assets?name=latest.json",
        data=body,
    )
    upload.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(upload, timeout=30) as response:
        print(f"latest.json: {len(manifest['platforms'])} entries, HTTP {response.status}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
