#!/usr/bin/env python3
"""Checks the pages of the documentation site, as `mdbook build docs` succeeds without
these: every included file and section exists, every relative link leads to a page of
the site and a heading in it, and every page is in SUMMARY.md.

    python3 scripts/check_docs.py
"""

import re
import sys
from pathlib import Path

DOCS = Path(__file__).resolve().parents[1] / "docs"
INCLUDE = re.compile(r"\{\{#\w+ ([^}:\s]+)(?::([^}\s]+))?\s*\}\}")
LINK = re.compile(r"\]\(([^)\s]+)\)")


def headings(text):
    """The ids mdBook gives the headings."""
    text = re.sub(r"^```.*?^```", "", text, flags=re.M | re.S)
    found = set()
    for title in re.findall(r"^#+ (.+)$", text, flags=re.M):
        title = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", title).strip().lower()
        found.add("".join(c for c in title.replace(" ", "-") if c.isalnum() or c in "-_"))
    return found


def problems(page):
    text = page.read_text(encoding="utf-8")
    for file, section in INCLUDE.findall(text):
        target = page.parent / file
        if not target.is_file():
            yield f"no file {file}"
        elif section:
            source = target.read_text(encoding="utf-8")
            for mark in ("ANCHOR", "ANCHOR_END"):
                if not re.search(rf"\b{mark}: {re.escape(section)}\s*$", source, flags=re.M):
                    yield f"no {mark}: {section} in {file}"
    prose = re.sub(r"^```.*?^```", "", text, flags=re.M | re.S)
    for link in LINK.findall(prose):
        if re.match(r"[a-z]+:", link):
            continue
        file, _, heading = link.partition("#")
        target = (page.parent / file).resolve() if file else page
        if target.suffix != ".md" or not target.is_file() or DOCS not in target.parents:
            yield f"{link} is no page of the site"
        elif heading and heading not in headings(target.read_text(encoding="utf-8")):
            yield f"no heading for {link}"


def main():
    pages = sorted(DOCS.rglob("*.md"))
    summary = DOCS / "SUMMARY.md"
    listed = {(DOCS / link).resolve() for link in LINK.findall(summary.read_text(encoding="utf-8"))}
    found = [f"{p.relative_to(DOCS)}: {what}" for p in pages for what in problems(p)]
    found += [f"{p.relative_to(DOCS)}: not in SUMMARY.md" for p in pages if p != summary and p not in listed]
    print("\n".join(found) or f"{len(pages)} pages, no problems")
    return bool(found)


if __name__ == "__main__":
    sys.exit(main())
