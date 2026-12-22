"""Reduce file size (Compress PDF): downsample and recompress images, subset fonts, drop unused data."""

from __future__ import annotations

import threading
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

import pymupdf


@dataclass(frozen=True)
class Level:
    name: str
    description: str
    image_dpi: int
    jpeg_quality: int


# Like online compressors' three choices; the dpi suits on-screen reading (Extreme), reading and office
# printing (Recommended) and good-quality printing (Less).
LEVELS = (
    Level("Extreme", "Smallest file, lower image quality", 72, 45),
    Level("Recommended", "Good quality, good compression", 144, 70),
    Level("Less", "High image quality, less compression", 220, 85),
)
PRESETS = {lv.name: (lv.image_dpi, lv.jpeg_quality) for lv in LEVELS}


@dataclass
class OptimizeOptions:
    image_dpi: int = 144
    jpeg_quality: int = 70
    downsample_images: bool = True
    grayscale: bool = False
    subset_fonts: bool = True
    remove_metadata: bool = False
    remove_thumbnails: bool = True
    remove_javascript: bool = False

    @classmethod
    def for_level(cls, level: Level) -> "OptimizeOptions":
        return cls(image_dpi=level.image_dpi, jpeg_quality=level.jpeg_quality)


def optimize(data: bytes, opts: OptimizeOptions) -> bytes:
    """The PDF made smaller with ``opts``; ``data`` itself when that saves nothing."""
    with pymupdf.open(stream=data, filetype="pdf") as doc:
        if opts.downsample_images or opts.grayscale:
            doc.rewrite_images(
                dpi_threshold=int(opts.image_dpi * 1.3) if opts.downsample_images else None,
                dpi_target=opts.image_dpi if opts.downsample_images else 0,
                quality=opts.jpeg_quality, lossy=True, lossless=True, bitonal=False,
                set_to_gray=opts.grayscale)
        if opts.subset_fonts:
            try:
                doc.subset_fonts()
            except Exception:  # noqa: BLE001 — fontTools edge cases; keep the original fonts
                pass
        if opts.remove_metadata or opts.remove_thumbnails or opts.remove_javascript:
            doc.scrub(attached_files=False, clean_pages=False, embedded_files=False, hidden_text=False,
                      javascript=opts.remove_javascript, metadata=opts.remove_metadata, redactions=False,
                      remove_links=False, reset_fields=False, reset_responses=False,
                      thumbnails=opts.remove_thumbnails, xml_metadata=opts.remove_metadata)
        out = doc.tobytes(garbage=4, deflate=True, deflate_images=True, deflate_fonts=True, clean=True,
                          use_objstms=1)
    return out if len(out) < len(data) else data


def compress_levels(data: bytes, progress: Callable[[int, int], None] | None = None,
                    cancel: threading.Event | None = None) -> dict[str, bytes]:
    """The result of every level, so the choice can show real sizes."""
    out: dict[str, bytes] = {}
    for i, level in enumerate(LEVELS):
        if cancel is not None and cancel.is_set():
            break
        if progress:
            progress(i, len(LEVELS))
        out[level.name] = optimize(data, OptimizeOptions.for_level(level))
    if progress:
        progress(len(LEVELS), len(LEVELS))
    return out


@dataclass
class FileResult:
    source: Path
    target: Path | None    # None: skipped (see ``note``)
    before: int
    after: int
    note: str = ""


def _free_name(path: Path) -> Path:
    if not path.exists():
        return path
    n = 2
    while (candidate := path.with_name(f"{path.stem} ({n}){path.suffix}")).exists():
        n += 1
    return candidate


def compress_files(paths: list[Path], opts: OptimizeOptions, suffix: str = "_compressed",
                   progress: Callable[[int, int], None] | None = None,
                   cancel: threading.Event | None = None) -> list[FileResult]:
    """Compress each PDF into ``<name><suffix>.pdf`` beside it; the originals are never changed. Protected
    PDFs are skipped: compressing them here would drop their security."""
    results = []
    for i, path in enumerate(paths):
        if cancel is not None and cancel.is_set():
            break
        if progress:
            progress(i, len(paths))
        path = Path(path)
        try:
            data = path.read_bytes()
            with pymupdf.open(stream=data, filetype="pdf") as probe:
                if probe.is_encrypted or probe.needs_pass:
                    results.append(FileResult(path, None, len(data), len(data),
                                              "password-protected: open it and use Compress PDF"))
                    continue
            out = optimize(data, opts)
        except Exception as e:  # noqa: BLE001 — report per file and carry on
            results.append(FileResult(path, None, 0, 0, f"could not be read ({e})"))
            continue
        if len(out) >= len(data):
            results.append(FileResult(path, None, len(data), len(data), "already compact"))
            continue
        target = _free_name(path.with_name(f"{path.stem}{suffix}.pdf"))
        target.write_bytes(out)
        results.append(FileResult(path, target, len(data), len(out)))
    if progress:
        progress(len(paths), len(paths))
    return results
