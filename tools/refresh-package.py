#!/usr/bin/env python3
"""Put a freshly built program into an app's existing package layout, as the next revision.

  refresh-package.py OLD.deb BINARY PATH_IN_PACKAGE --output DIR

Menu entries, icons, licences and dependencies stay as they are in OLD.deb."""
import argparse, os, pathlib, re, shutil, subprocess, tempfile
p = argparse.ArgumentParser()
p.add_argument('old', type=pathlib.Path); p.add_argument('binary', type=pathlib.Path); p.add_argument('target')
p.add_argument('--output', type=pathlib.Path, required=True)
a = p.parse_args()
with tempfile.TemporaryDirectory() as td:
    root = pathlib.Path(td) / 'pkg'
    subprocess.run(['dpkg-deb', '--raw-extract', str(a.old), str(root)], check=True)
    dst = root / a.target
    if not dst.is_file(): raise SystemExit(f'{a.target} is not in {a.old.name}')
    shutil.copyfile(a.binary, dst); dst.chmod(0o755)
    control = root / 'DEBIAN/control'; text = control.read_text()
    name = re.search(r'^Package: (.+)$', text, re.M)[1]
    upstream, rev = re.search(r'^Version: (.+)-(\d+)$', text, re.M).groups()
    version = f'{upstream}-{int(rev) + 1}'
    text = re.sub(r'^Version: .+$', f'Version: {version}', text, flags=re.M)
    size = sum(-(-os.lstat(f).st_size // 1024) for f in root.rglob('*') if 'DEBIAN' not in f.parts and not f.is_dir())
    text = re.sub(r'^Installed-Size: .+$', f'Installed-Size: {size}', text, flags=re.M)
    control.write_text(text)
    v = dst.parent / 'VERSION'
    if v.is_file(): v.write_text(version + '\n')  # Axentra Command compares this with the release
    (root / 'DEBIAN/md5sums').unlink(missing_ok=True)
    a.output.mkdir(parents=True, exist_ok=True)
    subprocess.run(['dpkg-deb', '--root-owner-group', '--build', str(root), str(a.output / f'{name}_{version}_amd64.deb')], check=True)
