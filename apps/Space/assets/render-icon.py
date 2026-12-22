#!/usr/bin/python3
"""Render the launcher PNG from the scalable Axentra Space artwork."""

import argparse
from pathlib import Path

import cairo
import gi

gi.require_version("Rsvg", "2.0")
from gi.repository import Rsvg


def main():
    assets = Path(__file__).resolve().parent
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", nargs="?", type=Path, default=assets / "axentra-space-256.png")
    args = parser.parse_args()

    icon = Rsvg.Handle.new_from_file(str(assets / "axentra-space.svg"))
    surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, 256, 256)
    viewport = Rsvg.Rectangle()
    viewport.width = viewport.height = 256
    icon.render_document(cairo.Context(surface), viewport)
    surface.write_to_png(str(args.output))


if __name__ == "__main__":
    main()
