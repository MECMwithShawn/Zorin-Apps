#!/usr/bin/env python3
"""Build the axentra-pdf .deb from the Rust app (run `cargo build --release --locked` first).

Usage: python3 packaging/linux/package-rust.py [--source DIR] [--out DIR] [--revision N] [--binary PATH]
Replaces the earlier axentra-pdf-preview package on upgrade.
"""
from pathlib import Path
import argparse, hashlib, os, shutil, subprocess, tempfile

os.umask(0o022)  # packaged files must not be group-writable

args = argparse.ArgumentParser()
args.add_argument('--source', type=Path, default=Path(__file__).resolve().parents[2])
args.add_argument('--out', type=Path, default=Path('dist/linux'))
args.add_argument('--revision', default='1')
args.add_argument('--binary', type=Path, help='built AxentraPDF (default: SOURCE/target/release/AxentraPDF)')
args = args.parse_args()
source = args.source.resolve()
out = args.out.resolve()
out.mkdir(parents=True, exist_ok=True)
binary = (args.binary or source/'target/release/AxentraPDF').resolve()
assert binary.read_bytes()[:6] == b'\x7fELF\x02\x01'
package = 'axentra-pdf'
version = f"{__import__('tomllib').loads((source/'Cargo.toml').read_text())['package']['version']}-{args.revision}"
with tempfile.TemporaryDirectory(prefix='axentra-pdf-package-') as directory:
    stage = Path(directory)
    app = stage/'opt/axentra/pdf'
    app.mkdir(parents=True)
    shutil.copy2(binary, app/'AxentraPDF')
    subprocess.run(['strip', '--strip-unneeded', str(app/'AxentraPDF')], check=True)
    (app/'VERSION').write_text(version+'\n')
    launcher = stage/f'usr/bin/{package}'
    launcher.parent.mkdir(parents=True)
    launcher.symlink_to('/opt/axentra/pdf/AxentraPDF')
    desktop = stage/f'usr/share/applications/{package}.desktop'
    desktop.parent.mkdir(parents=True)
    desktop.write_text(f'''[Desktop Entry]
Type=Application
Name=Axentra PDF
GenericName=PDF Editor
Comment=View, edit and organize PDF files
MimeType=application/pdf;
Exec=/usr/bin/{package} %f
Icon={package}
StartupWMClass=Axentra PDF
Terminal=false
Categories=Office;Viewer;
''')
    subprocess.run(['desktop-file-validate', str(desktop)], check=True)
    # AppStream data so GNOME Software shows the app's name and icon
    subprocess.run(['python3', str(Path(__file__).resolve().parents[3]/'tools/appstream_metainfo.py'), str(stage), f'usr/share/applications/{package}.desktop'], check=True)
    icon = stage/f'usr/share/icons/hicolor/256x256/apps/{package}.png'
    icon.parent.mkdir(parents=True)
    shutil.copy2(source/'axentra/ui/brand/axentra-256.png', icon)
    doc = stage/f'usr/share/doc/{package}'
    doc.mkdir(parents=True)
    shutil.copy2(source/'RUST-MIGRATION.md', doc/'RUST-MIGRATION.md')
    shutil.copy2(source/'vendor/AXENTRA-PATCHES.md', doc/'AXENTRA-PATCHES.md')
    licenses = doc/'third-party-licenses'
    shutil.copytree(source/'vendor/font-licenses', licenses/'bundled-fonts')
    office_licenses=licenses/'office-templates'
    office_licenses.mkdir()
    for path in (source/'rust/assets/office').glob('*LICENSE*'):
        shutil.copy2(path,office_licenses/path.name)
    for base in [source/'vendor/mupdf', source/'vendor/mupdf-sys']:
        for path in base.rglob('*'):
            if path.is_file() and path.name.upper().startswith(('LICENSE', 'COPYING', 'NOTICE')):
                dest = licenses/base.name/path.relative_to(base)
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(path, dest)
    stage.chmod(0o755)  # TemporaryDirectory is 0700; the package root must be 0755
    for path in stage.rglob('*'):
        if not path.is_symlink():
            path.chmod(0o755 if path.is_dir() or os.access(path, os.X_OK) else 0o644)
    control = stage/'DEBIAN/control'
    control.parent.mkdir()
    control.write_text(f'''Package: {package}
Version: {version}
Architecture: amd64
Maintainer: Axentra Software
Section: editors
Priority: optional
Depends: libc6 (>= 2.39), libstdc++6, libgcc-s1, libqt5core5t64, libqt5gui5t64, libqt5widgets5t64, libqt5printsupport5t64, libqt5svg5, libgl1, qpdf (>= 11.9), tesseract-ocr, tesseract-ocr-eng, ghostscript (>= 10.02)
Recommends: qtwayland5, libreoffice-writer, libreoffice-calc, libreoffice-impress
Provides: axentra-pdf-preview
Replaces: axentra-pdf-preview
Conflicts: axentra-pdf-preview
Description: Axentra PDF editor
 Native Rust PDF viewer and editor using Qt, MuPDF and QPDF: form filling,
 page organization, page marks, cropping, OCR and Office conversion.
''')
    dest = out/f'{package}_{version}_amd64.deb'
    subprocess.run(['dpkg-deb', '--root-owner-group', '--build', str(stage), str(dest)], check=True)
    (out/'SHA256SUMS.txt').write_text(hashlib.sha256(dest.read_bytes()).hexdigest()+'  '+dest.name+'\n')
    print(dest)
