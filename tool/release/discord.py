#!/usr/bin/env python3
"""Posts a release's changelog to Discord.

Ported from TREM-Lite (tool/release/discord.py).

    DISCORD_WEBHOOK=... tool/release/discord.py 26w50a
    DISCORD_WEBHOOK=... tool/release/discord.py 26w50a --dry-run
"""

import json
import os
import pathlib
import re
import sys
import time
import urllib.error
import urllib.request

REPO = os.environ.get("GITHUB_REPOSITORY", "ExpTechTW/QuakeNeko")
DESCRIPTION_LIMIT = int(os.environ.get("QN_DISCORD_LIMIT", 4096))

PRERELEASE_COLOUR = 0xE8A33D
RELEASE_COLOUR = 0x3BA55D

PLATFORM_EMOJI = {
    "Windows": os.environ.get("QN_EMOJI_WINDOWS") or "🪟",
    "macOS": os.environ.get("QN_EMOJI_MACOS") or "🍎",
    "Linux": os.environ.get("QN_EMOJI_LINUX") or "🐧",
}

BADGE = re.compile(r"!\[(Windows|macOS|Linux)\]\([^)]*\)")
BADGE_RUN = re.compile(r"(?:!\[(?:Windows|macOS|Linux)\]\([^)]*\) *)+")


def api(path: str) -> dict:
    fixture = os.environ.get("QN_RELEASE_JSON")
    if fixture:
        return json.loads(pathlib.Path(fixture).read_text())

    for attempt in range(3):
        try:
            return _get(path)
        except urllib.error.HTTPError as error:
            if error.code != 404 or attempt == 2:
                raise
            time.sleep(2 * (attempt + 1))
    raise AssertionError("unreachable")


def _get(path: str) -> dict:
    request = urllib.request.Request(
        f"https://api.github.com/repos/{REPO}/{path}",
        headers={"Accept": "application/vnd.github+json"},
    )
    token = os.environ.get("GITHUB_TOKEN")
    if token:
        request.add_header("Authorization", f"Bearer {token}")
    with urllib.request.urlopen(request, timeout=20) as response:
        return json.load(response)


def to_discord(body: str) -> str:
    body = re.split(r"^<details>|^---$", body, maxsplit=1, flags=re.M)[0]
    body = re.sub(r"\(\[`([0-9a-f]{7,8})`\]\([^)]*\)\)", r"`\1`", body)
    body = re.sub(r"<!--.*?-->", "", body, flags=re.S)
    body = BADGE_RUN.sub(
        lambda m: "".join(PLATFORM_EMOJI[name] for name in BADGE.findall(m.group(0))) + " ",
        body,
    )
    return re.sub(r"\n{3,}", "\n\n", body).strip()


def sections(body: str) -> list[tuple[str, list[str]]]:
    out: list[tuple[str, list[str]]] = []
    for block in re.split(r"(?=^### )", body, flags=re.M):
        block = block.strip()
        if not block:
            continue
        title, _, rest = (
            block.partition("\n") if block.startswith("### ") else ("", "", block)
        )
        items = [ln for ln in rest.strip().splitlines() if ln.strip()]
        out.append((title[4:].strip(), items))
    return out


def share(parts: list[tuple[str, list[str]]], room: int) -> list[list[str]]:
    keep: list[list[str]] = [[] for _ in parts]
    left = room

    while left > 0:
        hungry = [i for i in range(len(parts)) if len(keep[i]) < len(parts[i][1])]
        if not hungry:
            break
        quota = max(left // len(hungry), 1)
        spent = 0
        for i in hungry:
            used = 0
            for item in parts[i][1][len(keep[i]) :]:
                if used + len(item) + 1 > quota:
                    break
                used += len(item) + 1
                keep[i].append(item)
            spent += used
        if spent == 0:
            break
        left -= spent
    return keep


def fit(text: str, room: int) -> str:
    if len(text) <= room:
        return text
    cut = text.rfind("\n", 0, room - 20)
    return text[: cut if cut > 0 else room - 20].rstrip() + "\n…"


def main() -> int:
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    dry_run = "--dry-run" in sys.argv
    if not args:
        print("usage: tool/release/discord.py <tag> [--dry-run]", file=sys.stderr)
        return 2
    tag = args[0]

    release = api(f"releases/tags/{tag}")
    url = release["html_url"]
    link = f"\n\n[在 GitHub 上檢視完整更新日誌 →]({url})"

    colour = PRERELEASE_COLOUR if release["prerelease"] else RELEASE_COLOUR
    body = to_discord(release.get("body") or "")

    if release["prerelease"] and not any(name for name, _ in sections(body)):
        print(f"discord: {tag} has nothing user-visible — not announced")
        return 0

    title_text = release["name"] or tag
    footer = "測試版" if release["prerelease"] else "正式版"
    heading = f"# {title_text}"

    parts = sections(body)
    lines = []
    if parts and not parts[0][0]:
        lines = [ln.strip().strip("_").strip() for ln in parts[0][1]]
        parts = parts[1:]
    header = heading
    if lines:
        header += f"\n-# {lines[0]}"
    if len(lines) > 1:
        header += "\n\n" + "\n".join(lines[1:])

    overhead = (
        len(header)
        + len(link)
        + sum(len(f"\n\n### {name}\n") for name, _ in parts)
    )
    kept = share(parts, DESCRIPTION_LIMIT - overhead)

    blocks = [header]
    for (name, items), shown in zip(parts, kept):
        block = f"### {name}\n" + "\n".join(shown)
        if len(shown) < len(items):
            block += f"\n… ({len(shown)}/{len(items)})"
        blocks.append(block)

    embed = {
        "description": fit("\n\n".join(blocks), DESCRIPTION_LIMIT - len(link)) + link,
        "color": colour,
        "footer": {"text": footer},
    }
    if release.get("published_at"):
        embed["timestamp"] = release["published_at"]

    payload = {"username": "QuakeNeko", "embeds": [embed]}

    if dry_run:
        print(json.dumps(payload, ensure_ascii=False, indent=2))
        shown = sum(len(k) for k in kept)
        total = sum(len(items) for _, items in parts)
        print(
            f"\n描述 {len(embed['description'])} / {DESCRIPTION_LIMIT}"
            f"，條目 {shown}/{total}",
            file=sys.stderr,
        )
        return 0

    webhook = os.environ.get("DISCORD_WEBHOOK")
    if not webhook:
        print("DISCORD_WEBHOOK is not set", file=sys.stderr)
        return 1

    request = urllib.request.Request(
        webhook,
        data=json.dumps(payload).encode(),
        headers={
            "Content-Type": "application/json",
            "User-Agent": f"QuakeNeko-release-notifier (+https://github.com/{REPO})",
        },
    )
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            print(f"discord: HTTP {response.status}")
        return 0
    except urllib.error.HTTPError as error:
        print(f"discord: HTTP {error.code}", file=sys.stderr)
        print(error.read().decode(errors="replace")[:800], file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
