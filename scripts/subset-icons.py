#!/usr/bin/env python
"""Rebuild ui/fonts/material-symbols-subset.woff2 with only the icons the UI uses.

Run from the repo root:  python scripts/subset-icons.py   (needs fonttools + brotli)
Icon names are scanned from ui/**/*.svelte|ts: every quoted snake_case string inside the
`name=` attribute of an <Icon ... /> tag, plus text of <span class="ms">name</span>.
Exits non-zero if a used name is not a ligature of the source font.
"""
import re, sys
from pathlib import Path
from fontTools.ttLib import TTFont
from fontTools import subset

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "node_modules/@fontsource-variable/material-symbols-outlined/files/material-symbols-outlined-latin-fill-normal.woff2"
OUT = ROOT / "ui/fonts/material-symbols-subset.woff2"

TAG = re.compile(r"<Icon\b.*?/>", re.S)
NAME = re.compile(r"\bname=(.*?)(?=\s(?:size|fill|weight)=|/>)", re.S)
STR = re.compile(r"""(?<![=!]=\s)(?<![=!]=)["']([a-z][a-z0-9_]*)["']""")
SPAN = re.compile(r"""<span[^>]*class="[^"]*\bms\b[^"]*"[^>]*>\s*([a-z][a-z0-9_]*)\s*</span>""")


def used_names() -> set[str]:
    names: set[str] = set()
    for p in (ROOT / "ui").rglob("*"):
        if p.suffix not in (".svelte", ".ts") or "fonts" in p.parts:
            continue
        text = p.read_text(encoding="utf-8")
        for tag in TAG.findall(text):
            for m in NAME.finditer(tag):
                names.update(STR.findall(m.group(1)))
        names.update(SPAN.findall(text))
    return names


def ligatures(font: TTFont) -> dict[str, str]:
    """ligature text -> glyph name"""
    rev = {g: chr(c) for c, g in font.getBestCmap().items()}
    out: dict[str, str] = {}
    for lookup in font["GSUB"].table.LookupList.Lookup:
        for st in lookup.SubTable:
            st = getattr(st, "ExtSubTable", st)
            for first, ligs in getattr(st, "ligatures", {}).items():
                for lig in ligs:
                    out["".join(rev.get(g, "?") for g in [first, *lig.Component])] = lig.LigGlyph
    return out


def main() -> int:
    names = sorted(used_names())
    font = TTFont(SRC)
    table = ligatures(font)
    missing = [n for n in names if n not in table]
    if missing:
        print("not ligatures in the source font:", ", ".join(missing), file=sys.stderr)
        return 1
    keep = {table[n] for n in names}
    for lookup in font["GSUB"].table.LookupList.Lookup:
        for st in lookup.SubTable:
            st = getattr(st, "ExtSubTable", st)
            if hasattr(st, "ligatures"):
                for first in list(st.ligatures):
                    st.ligatures[first] = [l for l in st.ligatures[first] if l.LigGlyph in keep]
                    if not st.ligatures[first]:
                        del st.ligatures[first]
    opts = subset.Options()
    opts.layout_features = ["liga", "rlig", "calt"]
    opts.flavor = "woff2"
    opts.notdef_outline = True
    opts.hinting = False
    opts.name_IDs = [1, 2]
    s = subset.Subsetter(opts)
    s.populate(unicodes=[*range(0x61, 0x7B), *range(0x30, 0x3A), 0x5F])
    s.subset(font)
    OUT.parent.mkdir(parents=True, exist_ok=True)
    font.flavor = "woff2"
    font.save(OUT)
    print(f"{len(names)} icons -> {OUT.relative_to(ROOT)} ({OUT.stat().st_size} bytes)")
    print(" ".join(names))
    return 0


if __name__ == "__main__":
    sys.exit(main())
