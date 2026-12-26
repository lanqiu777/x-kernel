"""Validate the in-tree manual and export pages to an initialized GitHub Wiki."""
import argparse
import hashlib
from pathlib import Path
import re
from urllib.parse import quote

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "docs/wiki"
REPO = "https://github.com/lanqiu777/x-kernel"
LINK = re.compile(r"\]\(([^)\s]+)\)")


def marker(body):
    digest = hashlib.sha256(body.encode()).hexdigest()
    return f"<!-- generated from docs/wiki by scripts/wiki.py {digest} -->\n"


def render(page, chapters):
    body = page.read_text(encoding="utf-8")
    links = set(LINK.findall(body))
    if page.name in {"Home.md", "_Sidebar.md"}:
        missing = chapters - links
        if missing:
            raise SystemExit(f"{page.name} missing chapters {sorted(missing)}")
    elif "Home.md" not in links:
        raise SystemExit(f"Missing Home link in {page.name}")

    def replace(match):
        target = match[1]
        if target.startswith(("https://", "http://", "#")):
            return match[0]
        name, sep, anchor = target.partition("#")
        path = (SOURCE / name).resolve()
        if not path.is_relative_to(ROOT) or not path.is_file():
            raise SystemExit(f"{page.name} has invalid link {target}")
        if path.parent == SOURCE and path.suffix == ".md":
            url = f"{REPO}/wiki/{quote(path.stem)}"
        else:
            url = f"{REPO}/blob/main/{quote(path.relative_to(ROOT).as_posix())}"
        return f"]({url}{sep}{anchor})"

    content = LINK.sub(replace, body)
    return marker(content) + content


def verify_target(path):
    if path.is_symlink():
        raise SystemExit(f"Refusing symlink {path}")
    if not path.exists():
        return
    old = path.read_text(encoding="utf-8")
    # GitHub pre-fills the first page. Never match the welcome line alone
    # as a prefix, since real text below it must survive publication.
    if path.name == "Home.md" and old.strip() in {
        "# x-kernel", "x-kernel", "Welcome to the x-kernel wiki!\n# x-kernel",
    }:
        return
    header, _, body = old.partition("\n")
    if header + "\n" != marker(body):
        raise SystemExit(f"Refusing to overwrite manual changes in {path}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--export", type=Path, metavar="DIRECTORY")
    args = parser.parse_args()
    pages = sorted(SOURCE.glob("*.md"))
    index = {"Home.md", "_Sidebar.md"}
    names = {p.name for p in pages}
    if not index <= names:
        raise SystemExit("Missing wiki home or sidebar")
    output = {p.name: render(p, names - index) for p in pages}
    if args.export:
        dest = args.export.resolve()
        if dest.is_relative_to(SOURCE):
            raise SystemExit("Export outside docs/wiki")
        dest.mkdir(parents=True, exist_ok=True)
        for name in output:
            verify_target(dest / name)
        for name, content in output.items():
            (dest / name).write_text(content, encoding="utf-8")
    print(f"Wiki OK: {len(output) - len(index)} chapters, Home and sidebar")


if __name__ == "__main__":
    main()
