"""Text search and selection helpers built on MuPDF word extraction.

All rectangles are in *unrotated* page coordinates (PDF user space as MuPDF reports it);
the view maps them to the screen.
"""

from __future__ import annotations

import re
from dataclasses import dataclass

import pymupdf


@dataclass(frozen=True)
class SearchHit:
    page: int
    rects: tuple[pymupdf.Rect, ...]


Word = tuple  # (x0, y0, x1, y1, text, block, line, word_no)

# MuPDF keeps typographic ligatures (U+FB00-FB06: ﬀ ﬁ ﬂ ﬃ ﬄ ﬅ ﬆ) as single characters by default, so
# "field" set with an fi ligature reads as "ﬁeld": Find misses it, search-redaction misses it and copied
# text carries the odd character. Every text read in Axentra uses these flags, which expand them.
_EXPAND = ~pymupdf.TEXT_PRESERVE_LIGATURES
TEXT_FLAGS = pymupdf.TEXTFLAGS_TEXT & _EXPAND
WORDS_FLAGS = pymupdf.TEXTFLAGS_WORDS & _EXPAND
DICT_FLAGS = pymupdf.TEXTFLAGS_DICT & _EXPAND
RAWDICT_FLAGS = pymupdf.TEXTFLAGS_RAWDICT & _EXPAND
HTML_FLAGS = pymupdf.TEXTFLAGS_HTML & _EXPAND


LIGATURES = {"ﬀ": "ff", "ﬁ": "fi", "ﬂ": "fl", "ﬃ": "ffi", "ﬄ": "ffl",
             "ﬅ": "st", "ﬆ": "st"}
_EXPAND_TABLE = str.maketrans(LIGATURES)


def expand_ligatures(s: str) -> str:
    """Expand ligature characters, e.g. in a search term pasted from a viewer that keeps them ("conﬁdential"),
    so it matches the expanded page text."""
    return s.translate(_EXPAND_TABLE)


def page_words(page: pymupdf.Page) -> list[Word]:
    return page.get_text("words", sort=True, flags=WORDS_FLAGS)


def _normalize(s: str, case_sensitive: bool) -> str:
    return s if case_sensitive else s.casefold()


def _glyph_search(page: pymupdf.Page, query: str) -> list[tuple[pymupdf.Rect, ...]]:
    """Case-insensitive substring search that reports whole glyphs.

    With ligatures expanded, MuPDF gives a ligature's first letter the glyph's whole box and its other
    letters zero-width boxes at the glyph's right edge, so a hit starting or ending inside a ligature
    ("fice" in "oﬃce") would miss part of the glyph, and redacting it would leave letters behind. Here
    each ligature is expanded into its letters, every letter keeps its glyph's full box, and a hit is
    the union of the glyphs it touches (covering a whole ligature is the safe direction)."""
    text: list[str] = []  # normalized characters
    owner: list[tuple[tuple, tuple[int, int]] | None] = []  # glyph box and line of each character
    for bno, block in enumerate(page.get_text("rawdict", flags=pymupdf.TEXTFLAGS_RAWDICT)["blocks"]):
        for lno, line in enumerate(block.get("lines", [])):
            if text and text[-1] != " ":
                text.append(" ")  # line break reads as a space, as in search_for
                owner.append(None)
            for span in line["spans"]:
                for ch in span["chars"]:
                    c = ch["c"]
                    if c.isspace():
                        if text and text[-1] != " ":
                            text.append(" ")
                            owner.append(None)
                        continue
                    for letter in LIGATURES.get(c, c):
                        for folded in letter.casefold():
                            text.append(folded)
                            owner.append((ch["bbox"], (bno, lno)))
    haystack = "".join(text)
    needle = " ".join(expand_ligatures(query).casefold().split())
    hits = []
    start = haystack.find(needle)
    while needle and start >= 0:
        lines: dict[tuple[int, int], pymupdf.Rect] = {}
        for item in owner[start:start + len(needle)]:
            if item is not None:
                bbox, key = item
                lines[key] = lines[key] | bbox if key in lines else pymupdf.Rect(bbox)
        if lines:
            hits.append(tuple(lines.values()))
        start = haystack.find(needle, start + len(needle))
    return hits


def search_page(page: pymupdf.Page, query: str, *, case_sensitive: bool = False,
                whole_words: bool = False) -> list[tuple[pymupdf.Rect, ...]]:
    """Return hits on one page; each hit is a tuple of rects (one per line it spans)."""
    query = expand_ligatures(query.strip())
    if not query:
        return []
    if not case_sensitive and not whole_words:
        # MuPDF's own search is exact on pages without ligatures, and much faster
        if not any(c in LIGATURES for c in page.get_text("text", flags=pymupdf.TEXTFLAGS_TEXT)):
            return [(r,) for r in page.search_for(query, flags=pymupdf.TEXTFLAGS_SEARCH & _EXPAND)]
        return _glyph_search(page, query)

    # Word-sequence matching gives exact control over case and word boundaries.
    tokens = [_normalize(t, case_sensitive) for t in query.split()]
    words = page_words(page)
    strip = re.compile(r"^\W+|\W+$")
    norm = [_normalize(w[4], case_sensitive) for w in words]
    hits = []
    n = len(tokens)
    for i in range(len(words) - n + 1):
        ok = True
        for k, tok in enumerate(tokens):
            w = norm[i + k]
            if whole_words:
                if strip.sub("", w) != strip.sub("", tok):
                    ok = False
                    break
            elif tok not in w:
                ok = False
                break
        if ok:
            hits.append(_line_rects(words[i:i + n]))
    return hits


def _line_rects(words: list[Word]) -> tuple[pymupdf.Rect, ...]:
    """Merge word boxes into one rect per (block, line)."""
    lines: dict[tuple[int, int], pymupdf.Rect] = {}
    for w in words:
        key = (w[5], w[6])
        r = pymupdf.Rect(w[:4])
        lines[key] = lines[key] | r if key in lines else r
    return tuple(lines.values())


def nearest_word(words: list[Word], point: pymupdf.Point) -> int | None:
    """Index of the word containing or closest to ``point``."""
    if not words:
        return None
    best, best_d = None, float("inf")
    for i, w in enumerate(words):
        r = pymupdf.Rect(w[:4])
        if r.contains(point):
            return i
        dx = max(r.x0 - point.x, 0, point.x - r.x1)
        dy = max(r.y0 - point.y, 0, point.y - r.y1)
        d = dx * dx + dy * dy * 4  # prefer same line
        if d < best_d:
            best, best_d = i, d
    return best


@dataclass
class TextSelection:
    page: int
    words: list[Word]
    start: int
    end: int

    @property
    def selected(self) -> list[Word]:
        a, b = sorted((self.start, self.end))
        return self.words[a:b + 1]

    @property
    def rects(self) -> tuple[pymupdf.Rect, ...]:
        return _line_rects(self.selected)

    @property
    def text(self) -> str:
        out: list[str] = []
        prev = None
        for w in self.selected:
            key = (w[5], w[6])
            if prev is not None:
                out.append(" " if key == prev else ("\n" if key[0] == prev[0] else "\n\n"))
            out.append(w[4])
            prev = key
        return "".join(out)
