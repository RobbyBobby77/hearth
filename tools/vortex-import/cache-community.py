"""Cache public catalogs and the GitHub source revisions cited in the report."""

import argparse
import json
import os
import re
import subprocess
import time
from pathlib import Path


REPO = Path(__file__).resolve().parents[2]
CATALOGS = {
    "v3.json": "https://api.nexusmods.com/v3/vortex/extensions",
    "manifest.json": (
        "https://raw.githubusercontent.com/Nexus-Mods/Vortex-Backend/main/"
        "out/extensions-manifest.json"
    ),
}
SPECIAL_CHECKOUTS = {
    "chemguy1611/chemboy1-vortex-games": "chemboy",
    "nexus-mods/gdl-games": "gdl",
}
SOURCE_LINK = re.compile(r"https://github\.com/([\w.-]+/[\w.-]+)/tree/([a-f0-9]{40})")
SPARSE = (
    "*.js\n*.jsx\n*.ts\n*.tsx\ninfo.json\npackage.json\ngame.yaml\n"
    "game.yml\nREADME*\nLICENSE*\nCOPYING*\n!.github/\n!dist/\n!node_modules/\n"
)


def network(command, **kwargs):
    time.sleep(0.5)
    return subprocess.run(command, text=True, encoding="utf-8", check=True, **kwargs)


def git_checkout(cache, repo, revision):
    key = repo.lower()
    target = cache / SPECIAL_CHECKOUTS.get(key, "repos/" + key.replace("/", "--"))
    if (target / ".source-ready").exists():
        return
    meta = json.loads(
        network(["gh", "api", f"repos/{repo}", "--cache", "24h"], capture_output=True).stdout
    )
    if meta["private"]:
        raise ValueError(f"{repo} is private")
    target.parent.mkdir(parents=True, exist_ok=True)
    if not (target / ".git").exists():
        target.mkdir(exist_ok=True)
        subprocess.run(["git", "-C", str(target), "init", "--quiet"], check=True)
        subprocess.run(
            ["git", "-C", str(target), "remote", "add", "origin", f"https://github.com/{repo}.git"],
            check=True,
        )
    head = subprocess.run(
        ["git", "-C", str(target), "rev-parse", "HEAD"], text=True, capture_output=True
    )
    if head.returncode or head.stdout.strip() != revision:
        network(["git", "-C", str(target), "fetch", "--depth", "1", "--filter=blob:none", "origin", revision])
        subprocess.run(
            ["git", "-C", str(target), "sparse-checkout", "set", "--no-cone", "--stdin"],
            input=SPARSE, text=True, check=True,
        )
        network(["git", "-C", str(target), "checkout", "--detach", "FETCH_HEAD"])
    (target / ".source-ready").touch()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cache", type=Path)
    parser.add_argument("--refresh-catalog", action="store_true", help="download fresh public catalog metadata")
    args = parser.parse_args()
    cache = args.cache.resolve()
    if cache == REPO or REPO in cache.parents:
        parser.error("the source cache must be outside the Hearth repository")
    cache.mkdir(parents=True, exist_ok=True)
    os.environ["GIT_TERMINAL_PROMPT"] = "0"
    for filename, url in CATALOGS.items():
        target = cache / filename
        if args.refresh_catalog or not target.exists():
            pending = target.with_suffix(".tmp")
            network(["curl", "--fail", "--silent", "--show-error", "--location", "-o", str(pending), url])
            pending.replace(target)
    report = (REPO / "docs/vortex-import-report.md").read_text(encoding="utf-8")
    community = report.partition("\n## Community extensions\n")[2]
    sources = sorted(set(SOURCE_LINK.findall(community)), key=lambda pair: pair[0].lower())
    for repo, revision in sources:
        git_checkout(cache, repo, revision)


if __name__ == "__main__":
    main()
