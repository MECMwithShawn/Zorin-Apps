#!/usr/bin/env python3
"""Render the Axentra Word hicolor PNGs with the suite's icon renderer.

Development tooling only; the rendered PNGs are committed so packaging never needs a
renderer. The artwork is the "word" entry of the Axentra Glass + Precision renderer,
`tools/suite-icons/src/suite.rs` in Axentra Command's source (the same std-only Rust code
that draws Excel's and Notepad's icons). This script builds a tiny private program that
includes that file and writes every size Axentra Word installs, each rendered at its own
size (sizes under 32 px use the renderer's simplified micro glyph), never downscaled.

Usage: python3 packaging/linux/render_icons.py [--check] [--suite-rs PATH]
  --check     render to a temporary folder and fail if any committed PNG differs
  --suite-rs  suite.rs to use (default: Axentra Command's source checkout)
"""
import argparse
import pathlib
import struct
import subprocess
import sys
import tempfile
import zlib

ROOT = pathlib.Path(__file__).resolve().parents[2]
ICONS = ROOT / "assets" / "icons"
SIZES = [16, 22, 24, 32, 48, 64, 96, 128, 192, 256, 512]
APP = "word"
DEFAULT_SUITE_RS = pathlib.Path.home() / (
    "Documents/Codex/2026-10-19/we-x20/work/sources/axentra-command/tools/suite-icons/src/suite.rs"
)

# A PNG writer (stored deflate blocks), as in the suite renderer's own exporter.
PROGRAM = r"""
include!(SUITE_RS);

fn crc(data: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

fn png(n: usize, rgba: &[u8]) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend_from_slice(data);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc(&c).to_be_bytes());
    }
    let mut raw = Vec::with_capacity(n * (n * 4 + 1));
    for y in 0..n {
        raw.push(0);
        raw.extend_from_slice(&rgba[y * n * 4..(y + 1) * n * 4]);
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, block) in blocks.iter().enumerate() {
        z.push((i + 1 == blocks.len()) as u8);
        z.extend_from_slice(&(block.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        z.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(n as u32).to_be_bytes());
    ihdr.extend_from_slice(&(n as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn main() {
    let mut args = std::env::args().skip(1);
    let app = args.next().expect("app");
    let out = std::path::PathBuf::from(args.next().expect("out dir"));
    for n in args.map(|s| s.parse::<usize>().expect("size")) {
        std::fs::write(out.join(format!("{n}.png")), png(n, &rgba(&app, n))).expect("write");
    }
}
"""


def recompress(png: bytes) -> bytes:
    """Re-encode the renderer's stored (uncompressed) PNG with zlib level 9: same pixels,
    a fraction of the size, deterministic output."""
    sig, pos, chunks = png[:8], 8, []
    while pos < len(png):
        (length,) = struct.unpack(">I", png[pos : pos + 4])
        kind = png[pos + 4 : pos + 8]
        chunks.append((kind, png[pos + 8 : pos + 8 + length]))
        pos += 12 + length
    raw = zlib.decompress(b"".join(data for kind, data in chunks if kind == b"IDAT"))
    out = bytearray(sig)

    def chunk(kind: bytes, data: bytes) -> None:
        out.extend(struct.pack(">I", len(data)) + kind + data)
        out.extend(struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF))

    for kind, data in chunks:
        if kind == b"IDAT":
            continue
        if kind == b"IEND":
            chunk(b"IDAT", zlib.compress(raw, 9))
        chunk(kind, data)
    return bytes(out)


def output_path(size: int) -> pathlib.Path:
    return ICONS / "hicolor" / f"{size}x{size}" / "apps" / "axentra-word.png"


def render_all(suite_rs: pathlib.Path, out: pathlib.Path) -> None:
    """Build the private renderer against `suite_rs` and write `<size>.png` into `out`."""
    with tempfile.TemporaryDirectory(prefix="aw-icons-") as td:
        crate = pathlib.Path(td)
        (crate / "src").mkdir()
        (crate / "Cargo.toml").write_text(
            '[package]\nname = "aw-render-icons"\nversion = "0.0.0"\nedition = "2021"\n'
            "[workspace]\n[profile.release]\nopt-level = 3\n"
        )
        main_rs = PROGRAM.replace("SUITE_RS", f'"{suite_rs}"')
        (crate / "src" / "main.rs").write_text(main_rs)
        subprocess.run(
            ["cargo", "run", "--quiet", "--release", "--offline", "--", APP, str(out)]
            + [str(n) for n in SIZES],
            cwd=crate,
            check=True,
        )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="compare instead of writing")
    parser.add_argument("--suite-rs", type=pathlib.Path, default=DEFAULT_SUITE_RS)
    args = parser.parse_args()
    suite_rs = args.suite_rs.resolve()
    if not suite_rs.is_file():
        print(f"missing renderer: {suite_rs}", file=sys.stderr)
        return 1
    if f'"{APP}"' not in suite_rs.read_text():
        print(f"{suite_rs} has no \"{APP}\" icon", file=sys.stderr)
        return 1
    with tempfile.TemporaryDirectory(prefix="aw-icons-out-") as td:
        rendered = pathlib.Path(td)
        render_all(suite_rs, rendered)
        stale = []
        for size in SIZES:
            png = recompress((rendered / f"{size}.png").read_bytes())
            out = output_path(size)
            if args.check:
                if not out.is_file() or out.read_bytes() != png:
                    stale.append(out)
                continue
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_bytes(png)
            print(f"{out.relative_to(ROOT)}  {len(png)} bytes")
    if stale:
        for path in stale:
            print(f"out of date: {path.relative_to(ROOT)}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
