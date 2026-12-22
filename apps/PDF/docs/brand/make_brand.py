"""Axentra PDF brand assets: the faceted "A" mark, app-icon tiles, and a brand sheet.

    python docs/brand/make_brand.py

Writes SVG sources to docs/brand/svg/, then lays out brand-sheet.html and renders it to brand-sheet.png with
headless Microsoft Edge (full SVG support: gradients, clip paths, the glow filter).
"""

from __future__ import annotations

import shutil
import subprocess
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
SVG_DIR = HERE / "svg"

PRIMARY, ACCENT, DARK, LIGHT = "#00D1C6", "#009E8E", "#1F2A37", "#E6EEF2"

# --- geometry (256 x 256). Two thick legs meet at a rounded apex; the right leg sits in front.
APEX, LEFT_FOOT, RIGHT_FOOT, HALF = (128, 58), (72, 204), (184, 204), 29


def _leg_outline(a: tuple[float, float], b: tuple[float, float]) -> str:
    """Outline of a thick line a->b with round ends, as a path (usable as a clip path)."""
    (ax, ay), (bx, by) = a, b
    dx, dy = bx - ax, by - ay
    length = (dx * dx + dy * dy) ** 0.5
    nx, ny = -dy / length * HALF, dx / length * HALF
    p = lambda x, y: f"{x:.1f} {y:.1f}"  # noqa: E731
    return (f"M{p(ax + nx, ay + ny)} L{p(bx + nx, by + ny)} A{HALF} {HALF} 0 0 0 {p(bx - nx, by - ny)} "
            f"L{p(ax - nx, ay - ny)} A{HALF} {HALF} 0 0 0 {p(ax + nx, ay + ny)} Z")


LEFT_LEG = _leg_outline(LEFT_FOOT, APEX)
RIGHT_LEG = _leg_outline(APEX, RIGHT_FOOT)

PALETTES = {
    # left leg gradient, right leg gradient, facet highlight, facet shade
    "two-tone": (("#3A4757", "#1A2330"), ("#2CE6DB", "#00A396"), "#FFFFFF", "#006F66"),
    "cyan": (("#00B8AD", "#007F75"), ("#3BF0E6", "#00B5A9"), "#FFFFFF", "#007A70"),
    "mono": (("#8B939E", "#4B5361"), ("#E5E7EB", "#9CA3AF"), "#FFFFFF", "#6B7280"),
}


def mark(palette: str, uid: str) -> str:
    """The A mark as SVG elements (no <svg> wrapper), ids prefixed with ``uid``."""
    (l0, l1), (r0, r1), hi, lo = PALETTES[palette]
    return f'''
<defs>
  <linearGradient id="{uid}l" x1="0" y1="1" x2="0.4" y2="0"><stop offset="0" stop-color="{l1}"/><stop offset="1" stop-color="{l0}"/></linearGradient>
  <linearGradient id="{uid}r" x1="0.2" y1="0" x2="0.8" y2="1"><stop offset="0" stop-color="{r0}"/><stop offset="1" stop-color="{r1}"/></linearGradient>
  <clipPath id="{uid}lc"><path d="{LEFT_LEG}"/></clipPath>
  <clipPath id="{uid}rc"><path d="{RIGHT_LEG}"/></clipPath>
</defs>
<path d="{LEFT_LEG}" fill="url(#{uid}l)"/>
<g clip-path="url(#{uid}lc)"><path d="M40 120 L150 40 L150 0 L40 0 Z" fill="{hi}" opacity=".08"/></g>
<path d="{RIGHT_LEG}" fill="url(#{uid}r)"/>
<g clip-path="url(#{uid}rc)">
  <path d="M90 20 L175 20 L150 128 Z" fill="{hi}" opacity=".22"/>
  <path d="M150 128 L240 104 L240 240 L170 240 Z" fill="{lo}" opacity=".28"/>
  <path d="M150 128 L240 104 L240 120 Z" fill="{hi}" opacity=".10"/>
</g>'''


def tile(palette: str, uid: str, style: str) -> str:
    """App icon: the mark on a rounded tile. style: dark | light | mono."""
    bg = {"dark": ("#243241", "#121A23"), "light": ("#FFFFFF", "#EEF3F6"), "mono": ("#2A2F36", "#15181C")}[style]
    edge = {"dark": "#2E3D4D", "light": "#D9E2E8", "mono": "#353B43"}[style]
    glow = (f'<filter id="{uid}g" x="-30%" y="-30%" width="160%" height="160%">'
            f'<feGaussianBlur stdDeviation="10"/></filter>') if style == "dark" else ""
    glow_use = (f'<g filter="url(#{uid}g)" opacity=".55" transform="translate(128 134) scale(.74) translate(-128 -128)">'
                f'<path d="{RIGHT_LEG}" fill="{PRIMARY}"/></g>') if style == "dark" else ""
    return f'''
<defs>
  <linearGradient id="{uid}t" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{bg[0]}"/><stop offset="1" stop-color="{bg[1]}"/></linearGradient>
  {glow}
</defs>
<rect x="8" y="8" width="240" height="240" rx="54" fill="url(#{uid}t)" stroke="{edge}" stroke-width="2"/>
{glow_use}
<g transform="translate(128 134) scale(.78) translate(-128 -128)">{mark(palette, uid)}</g>'''


def svg(body: str, size: int = 256) -> str:
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="{size}" height="{size}">{body}</svg>'


ASSETS = {
    "axentra-mark.svg": lambda: svg(mark("two-tone", "m")),
    "axentra-mark-cyan.svg": lambda: svg(mark("cyan", "c")),
    "axentra-mark-mono.svg": lambda: svg(mark("mono", "o")),
    "axentra-icon-dark.svg": lambda: svg(tile("cyan", "d", "dark")),
    "axentra-icon-light.svg": lambda: svg(tile("two-tone", "l", "light")),
    "axentra-icon-mono.svg": lambda: svg(tile("mono", "n", "mono")),
}


def inline(name: str, size: int, uid: str) -> str:
    """An asset inlined into HTML with unique ids (one page holds many copies)."""
    text = ASSETS[name]()
    for old in ("m", "c", "o", "d", "l", "n"):
        text = text.replace(f'id="{old}', f'id="{uid}{old}').replace(f'url(#{old}', f'url(#{uid}{old}')
    return text.replace('width="256" height="256"', f'width="{size}" height="{size}"', 1)


def sheet_html() -> str:
    n = iter(range(10_000))
    u = lambda: f"u{next(n)}_"  # noqa: E731
    sizes = "".join(f'<div class="sz"><div class="szbox">{inline("axentra-icon-dark.svg", s, u())}</div>'
                    f'<span>{s}×{s}</span></div>' for s in (96, 64, 48, 32, 24, 16))
    variants = "".join(f'<div class="var">{inline(f, 84, u())}<span>{t}</span></div>' for f, t in
                       (("axentra-icon-dark.svg", "DARK"), ("axentra-icon-light.svg", "LIGHT"),
                        ("axentra-icon-mono.svg", "MONOCHROME")))
    swatches = "".join(f'<div class="sw"><i style="background:{c}"></i><b>{c}</b><span>{t}</span></div>' for c, t in
                       ((PRIMARY, "Primary"), (ACCENT, "Accent"), (DARK, "Dark"), (LIGHT, "Light")))
    return f'''<!doctype html><html><head><meta charset="utf-8"><style>
*{{box-sizing:border-box;margin:0}}
body{{width:1536px;height:1024px;font-family:"Segoe UI Variable Display","Segoe UI",sans-serif;background:#0F161E;color:#E6EEF2;overflow:hidden}}
.cap{{font-size:12px;letter-spacing:.22em;color:#8FA3B4;text-transform:uppercase}}
.wm{{font-weight:700;letter-spacing:-.02em}} .wm em{{font-style:normal;color:{PRIMARY}}}
.row{{display:flex}}
.hero{{height:430px}}
.primary{{width:992px;background:linear-gradient(160deg,#FFFFFF,#EEF3F6);color:#141B24;padding:32px 36px;position:relative}}
.primary .cap{{color:#5B6B7A}}
.lockup{{display:flex;align-items:center;gap:30px;margin:26px 0 0 30px}}
.lockup .wm{{font-size:92px;line-height:1}} .lockup .wm em{{color:#00B5A9}}
.tag{{font-size:19px;letter-spacing:.32em;color:#4B5B6A;margin-top:18px;padding-left:6px}}
.values{{position:absolute;bottom:30px;left:0;right:0;text-align:center;font-size:17px;letter-spacing:.3em;color:#4B5B6A}}
.appicon{{flex:1;background:radial-gradient(circle at 50% 38%,#16303A 0,#0F161E 62%);padding:32px 36px;text-align:center}}
.appicon .cap{{text-align:left}}
.appicon .wm{{font-size:48px;margin-top:6px}}
.appicon .tag{{color:#8FA3B4;font-size:14px;margin-top:10px;letter-spacing:.34em}}
.band{{height:210px;border-top:1px solid #1E2A36;border-bottom:1px solid #1E2A36;padding:24px 36px;gap:34px}}
.band>div+div{{border-left:1px solid #22303D;padding-left:34px}}
.szrow,.varrow,.swrow{{display:flex;align-items:flex-end;gap:22px;margin-top:22px}}
.sz,.var,.sw{{display:flex;flex-direction:column;align-items:center;gap:12px;font-size:13px;color:#B8C6D1}}
.szbox{{height:96px;display:flex;align-items:flex-end}}
.sw i{{width:54px;height:54px;border-radius:50%;display:block;border:1px solid #2C3A47}} .sw b{{font-weight:600;font-size:13px}} .sw span{{color:#8FA3B4;font-size:12px;margin-top:-8px}}
.bottom{{height:320px}}
.panel{{padding:22px 24px;border-right:1px solid #1E2A36}}
.splash{{width:500px}}
.splashbox{{margin-top:16px;height:250px;border-radius:12px;border:1px solid #22303D;background:radial-gradient(ellipse at 30% 0%,#123A40 0,#0B1218 60%);display:flex;flex-direction:column;align-items:center;justify-content:center;gap:8px;position:relative;overflow:hidden}}
.splashbox:after{{content:"";position:absolute;left:-10%;right:-10%;bottom:-96px;height:120px;border-top:2px solid rgba(0,209,198,.35);border-radius:50%}}
.splashbox .wm{{font-size:34px}} .splashbox .tag{{font-size:11px;letter-spacing:.3em;color:#9FB0BE;margin:0}}
.bar{{width:220px;height:6px;border-radius:3px;background:#22303D;margin-top:18px;overflow:hidden}} .bar i{{display:block;width:45%;height:100%;background:linear-gradient(90deg,{ACCENT},{PRIMARY})}}
.splashbox small{{color:#B8C6D1;font-size:12px;margin-top:6px}}
.taskbar{{width:340px;padding:0;display:flex;flex-direction:column}}
.taskbar .top{{padding:22px 24px;background:#141D27;height:162px}}
.tb{{display:flex;align-items:flex-end;gap:30px;margin-top:18px;font-size:12px;color:#B8C6D1}} .tb div{{display:flex;flex-direction:column;align-items:center;gap:10px}}
.tbsel{{padding:6px;border-radius:8px;background:#22303D;box-shadow:inset 0 -2px 0 {PRIMARY}}}
.taskbar .msg{{flex:1;background:#F4F7F9;color:#141B24;padding:30px 30px;border-left:4px solid {ACCENT};margin:0}}
.msg h3{{font-size:28px;font-weight:700;line-height:1.15}} .msg p{{color:#5B6B7A;margin-top:10px;font-size:15px}}
.inapp{{flex:1;border-right:none}}
.win{{margin-top:16px;height:250px;border-radius:10px;border:1px solid #2A3846;background:#1B232C;overflow:hidden}}
.title{{height:38px;display:flex;align-items:center;gap:10px;padding:0 14px;font-size:13px;border-bottom:1px solid #2A3846}} .title .ctl{{margin-left:auto;color:#8FA3B4;letter-spacing:12px}}
.body{{display:flex;height:212px}} .rail{{width:130px;border-right:1px solid #2A3846;padding:8px}} .rail div{{padding:8px 10px;border-radius:6px;font-size:13px;color:#B8C6D1}} .rail .on{{background:#22303D;color:#E6EEF2;box-shadow:inset 3px 0 0 {PRIMARY}}}
.rib{{flex:1}} .tabs{{display:flex;gap:18px;padding:10px 16px;font-size:13px;color:#B8C6D1;border-bottom:1px solid #2A3846}} .tabs .on{{color:{PRIMARY};box-shadow:0 6px 0 -4px {PRIMARY}}}
.cmds{{display:flex;gap:26px;padding:18px 16px;font-size:12px;color:#B8C6D1}} .cmds div{{display:flex;flex-direction:column;align-items:center;gap:8px}} .cmds svg{{stroke:#C8D3DC}}
footer{{height:64px;background:#F4F7F9;color:#141B24;display:flex;align-items:center;padding:0 36px;gap:30px}} footer .wm{{font-size:22px}} footer .wm em{{color:#141B24}} footer .cap{{color:#5B6B7A}} footer .r{{margin-left:auto}}
</style></head><body>
<div class="row hero">
  <div class="primary"><div class="cap">Primary logo<br>(horizontal)</div>
    <div class="lockup">{inline("axentra-mark.svg", 290, u())}
      <div><div class="wm">Axentra <em>PDF</em></div><div class="tag">OPEN · EDIT · CONVERT · DO MORE</div></div></div>
    <div class="values">CLEAN · MODERN · CONFIDENT · SCALABLE</div></div>
  <div class="appicon"><div class="cap">App icon<br>(256×256)</div>{inline("axentra-icon-dark.svg", 256, u())}
    <div class="wm">Axentra <em>PDF</em></div><div class="tag">WORK SMARTER WITH PDF</div></div>
</div>
<div class="row band">
  <div><div class="cap">Icon sizes (ICO)</div><div class="szrow">{sizes}</div></div>
  <div><div class="cap">Variations</div><div class="varrow">{variants}</div></div>
  <div><div class="cap">Colour palette</div><div class="swrow">{swatches}</div></div>
</div>
<div class="row bottom">
  <div class="panel splash"><div class="cap">Splash screen</div><div class="splashbox">{inline("axentra-icon-dark.svg", 0, u()).replace('<rect x="8"', '<rect opacity="0" x="8"').replace('width="0" height="0"', 'width="120" height="120"')}
    <div class="wm">Axentra <em>PDF</em></div><div class="tag">OPEN · EDIT · CONVERT · DO MORE</div><div class="bar"><i></i></div><small>Loading your workspace…</small></div></div>
  <div class="panel taskbar"><div class="top"><div class="cap">Taskbar / dock</div><div class="tb">
    <div><span class="tbsel">{inline("axentra-icon-dark.svg", 56, u())}</span>Windows taskbar</div>
    <div>{inline("axentra-icon-dark.svg", 40, u())}Pinned</div><div>{inline("axentra-icon-dark.svg", 24, u())}Small</div></div></div>
    <div class="msg"><h3>A better way<br>to work with PDF</h3><p>Simple tools. Powerful results.</p></div></div>
  <div class="panel inapp"><div class="cap">In-app</div><div class="win">
    <div class="title">{inline("axentra-mark-cyan.svg", 20, u())} Axentra PDF <span class="ctl">—☐✕</span></div>
    <div class="body"><div class="rail"><div class="on">Pages</div><div>Bookmarks</div><div>Search</div><div>Security</div></div>
      <div class="rib"><div class="tabs"><span>File</span><span class="on">Home</span><span>Convert</span><span>Edit</span><span>Organize</span><span>View</span></div>
      <div class="cmds">{"".join(f'<div><svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="{d}"/></svg>{t}</div>' for t, d in (("Open", "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"), ("New", "M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z M14 3v6h6"), ("To Word", "M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z M8 12l1.5 5 2.5-4 2.5 4 1.5-5"), ("To Excel", "M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z M9 12l6 6 M15 12l-6 6")))}</div></div></div></div></div>
</div>
<footer><div class="wm">Axentra <em>PDF</em></div><div class="cap">Work smarter with PDF</div><div class="cap r">Built for what you do next</div></footer>
</body></html>'''


EDGE = Path(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe")


def render(html: Path, png: Path, width: int, height: int, scale: int = 1) -> None:
    profile = tempfile.mkdtemp(prefix="axentra-edge-")  # never touch the user's Edge profile
    png.unlink(missing_ok=True)
    try:
        subprocess.run([str(EDGE), "--headless=new", "--disable-gpu", "--hide-scrollbars", f"--user-data-dir={profile}",
                        f"--window-size={width},{height}", f"--force-device-scale-factor={scale}",
                        f"--screenshot={png}", html.as_uri()], capture_output=True, timeout=120)
        deadline = time.monotonic() + 60  # the launcher can exit before the headless child writes the file
        while not png.exists() and time.monotonic() < deadline:
            time.sleep(0.25)
        if not png.exists():
            raise RuntimeError(f"Edge did not write {png}")
    finally:
        time.sleep(1)
        shutil.rmtree(profile, ignore_errors=True)


def main() -> None:
    SVG_DIR.mkdir(parents=True, exist_ok=True)
    for name, make in ASSETS.items():
        (SVG_DIR / name).write_text(make(), encoding="utf-8")
    html = HERE / "brand-sheet.html"
    html.write_text(sheet_html(), encoding="utf-8")
    render(html, HERE / "brand-sheet.png", 1536, 1024)
    print("wrote", SVG_DIR, "and", HERE / "brand-sheet.png")


if __name__ == "__main__":
    main()
