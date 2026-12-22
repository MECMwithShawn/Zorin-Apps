#!/usr/bin/env python3
"""Sign Horizon and build its Debian package.

  python3 packaging/package.py --key KEY.pem --output DIR [--revision N]

KEY.pem is an RSA private key with mode 0600. It decides the extension's id, so your own key makes
your own copy. Keep it out of the repo. Signing uses Brave.
"""
import argparse, base64, hashlib, json, pathlib, re, shutil, subprocess, tempfile

parser = argparse.ArgumentParser()
parser.add_argument('--key', type=pathlib.Path, required=True)
parser.add_argument('--output', type=pathlib.Path, required=True)
parser.add_argument('--revision', type=int, default=1)
args = parser.parse_args()
source = pathlib.Path(__file__).resolve().parents[1]
key = args.key.resolve()
output = args.output.resolve()
output.mkdir(parents=True, exist_ok=True)
if key.stat().st_mode & 0o077:
    raise SystemExit('The signing key must have mode 0600')
public = subprocess.check_output(['openssl', 'rsa', '-in', str(key), '-pubout', '-outform', 'DER'], stderr=subprocess.DEVNULL)
extension_id = ''.join(chr(ord('a') + int(c, 16)) for c in hashlib.sha256(public).hexdigest()[:32])

LAUNCHER = f'''#!/bin/sh
# Open Horizon in Brave, or in Chrome when Brave isn't installed.
page=${{1:-chrome-extension://{extension_id}/newtab.html}}
for browser in brave-browser google-chrome-stable; do
  command -v "$browser" >/dev/null && exec "$browser" "$page"
done
exec notify-send -i axentra-horizon "Axentra Horizon" "Horizon needs the Brave browser."
'''
DESKTOP = '''[Desktop Entry]
Type=Application
Name=Axentra Horizon
Comment=New tab page for Brave
Exec=/opt/axentra/horizon/open-horizon
Icon=axentra-horizon
Terminal=false
Categories=Network;
'''

with tempfile.TemporaryDirectory(prefix='horizon-') as temp:
    root = pathlib.Path(temp)
    extension = root / 'extension'
    extension.mkdir()
    for path in source.iterdir():
        if path.is_file() and path.suffix in ('.html', '.css', '.js', '.json'):
            shutil.copy2(path, extension)
    for name in ('icons', 'js'):
        shutil.copytree(source / name, extension / name)
    manifest = json.loads((extension / 'manifest.json').read_text())
    manifest['key'] = base64.b64encode(public).decode()
    version = manifest['version']
    if re.search(r"VERSION = '([^']+)'", (extension / 'js/version.js').read_text())[1] != version:
        raise SystemExit('manifest.json and js/version.js name different versions')
    (extension / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    subprocess.run(['/opt/brave.com/brave/brave', '--headless=new', f'--user-data-dir={root}/packer',
                    f'--pack-extension={extension}', f'--pack-extension-key={key}'], check=True, timeout=60)
    stage = root / 'deb'
    app = stage / 'opt/axentra/horizon'
    app.mkdir(parents=True)
    shutil.copy2(root / 'extension.crx', app / 'horizon.crx')
    shutil.copytree(extension, app / 'extension')

    def write(name, text, mode=0o644):
        path = stage / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        path.chmod(mode)

    write('opt/axentra/horizon/open-horizon', LAUNCHER, 0o755)
    write('usr/share/applications/axentra-horizon.desktop', DESKTOP)
    registration = json.dumps({'external_crx': '/opt/axentra/horizon/horizon.crx', 'external_version': version}, indent=2) + '\n'
    for folder in ('opt/brave.com/brave/extensions', 'usr/share/google-chrome/extensions'):
        write(f'{folder}/{extension_id}.json', registration)
    for size in (16, 32, 48, 64, 128, 256, 512):
        icon = stage / f'usr/share/icons/hicolor/{size}x{size}/apps/axentra-horizon.png'
        icon.parent.mkdir(parents=True)
        shutil.copy2(source / f'icons/{size}.png', icon)
    doc = stage / 'usr/share/doc/axentra-horizon'
    doc.mkdir(parents=True)
    shutil.copy2(source / 'README.md', doc)
    shutil.copy2(source / 'js/vendor/ical.LICENSE', doc / 'ical.js-LICENSE')
    size = sum(f.stat().st_size for f in stage.rglob('*') if f.is_file()) // 1024
    write('DEBIAN/control', f'''Package: axentra-horizon
Version: {version}-{args.revision}
Section: web
Priority: optional
Architecture: amd64
Maintainer: Axentra
Installed-Size: {size}
Depends: libnotify-bin
Recommends: brave-browser
Description: Axentra Horizon new tab page
 A new tab page for the Brave browser with photos, weather, to-dos, notes and reminders.
''')
    write('DEBIAN/postinst', '#!/bin/sh\nset -e\n[ "$1" = configure ] && echo "Restart Brave to load Horizon."\nexit 0\n', 0o755)
    for path in [stage, *stage.rglob('*')]:
        if path.is_dir():
            path.chmod(0o755)
        elif path.name not in ('open-horizon', 'postinst'):
            path.chmod(0o644)
    deb = output / f'axentra-horizon_{version}-{args.revision}_amd64.deb'
    subprocess.run(['dpkg-deb', '--root-owner-group', '--build', str(stage), str(deb)], check=True, stdout=subprocess.DEVNULL)
    print(deb, extension_id)
