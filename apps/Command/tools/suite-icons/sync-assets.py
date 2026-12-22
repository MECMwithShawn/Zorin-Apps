"""Copy generated suite art into sibling app projects. Run after cargo run --release.

Requires Pillow for the PDF installer's bitmap preview. Does not modify PDF file icons,
app settings, installed binaries, file associations, or running applications.
"""
from pathlib import Path
import shutil
from PIL import Image

HERE = Path(__file__).resolve().parent
CODE = HERE.parents[2]
OUT = HERE / 'out'
SIZES = (16,24,32,48,64,128,256,512)

def put(src, rel):
    dst = CODE / rel
    dst.parent.mkdir(parents=True,exist_ok=True)
    shutil.copyfile(src,dst)

def main():
    for app in ('command','ghost','vault','crystalwire','horizon','pdf','spaces'):
        for suffix in ('.ico', *(f'-{n}.png' for n in SIZES)):
            if not (OUT/(app+suffix)).is_file(): raise SystemExit(f'Missing {app+suffix}; run the exporter first.')
    put(OUT/'command.ico','axentra-command/assets/command.ico')
    put(OUT/'ghost.ico','axentra-ghost/assets/ghost.ico')
    put(HERE/'src/suite.rs','axentra-ghost/src/suite_icon.rs')
    for size in SIZES:
        put(OUT/f'vault-{size}.png',f'axentra-vault/app/assets/app/vault-{size}.png')
        if not (CODE/'axentra-crystalwire/assets/crystalwire.svg').is_file():
            put(OUT/f'crystalwire-{size}.png',f'axentra-crystalwire/assets/crystalwire-{size}.png')
        put(OUT/f'pdf-{size}.png',f'REA/axentra-pdf/packaging/icons/axentra-{size}.png')
        if size<=256: put(OUT/f'pdf-{size}.png',f'REA/axentra-pdf/axentra/ui/brand/axentra-{size}.png')
    put(OUT/'vault.ico','axentra-vault/app/assets/app/vault.ico')
    if not (CODE/'axentra-crystalwire/assets/crystalwire.svg').is_file():
        put(OUT/'crystalwire.ico','axentra-crystalwire/assets/crystalwire.ico')
    put(OUT/'pdf.ico','REA/axentra-pdf/packaging/icons/axentra.ico')
    put(OUT/'spaces.ico','axentra-spaces/src/AxentraSpaces/Assets/spaces.ico')
    put(OUT/'spaces-512.png','axentra-spaces/spaces-512.png')
    if not (CODE/'stillpoint/tools/make-icon.cjs').is_file():
        for size in (16,32,48,128,512): put(OUT/f'horizon-{size}.png',f'stillpoint/icons/{size}.png')
    with Image.open(OUT/'pdf-256.png') as im:
        tile=Image.alpha_composite(Image.new('RGBA',im.size,'white'),im.convert('RGBA')).convert('RGB')
        tile.resize((96,96),Image.Resampling.LANCZOS).save(CODE/'REA/axentra-pdf/packaging/windows/preview-app.bmp')
    print('Updated seven app icon sets. PDF document icons left unchanged.')

if __name__=='__main__': main()
