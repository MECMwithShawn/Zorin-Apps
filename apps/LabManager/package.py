#!/usr/bin/env python3
"""Build axentra-lab-manager_<version>-<revision>_amd64.deb. Nothing to compile."""
import argparse, pathlib, shutil, subprocess, tempfile
p = argparse.ArgumentParser()
p.add_argument('--output', type=pathlib.Path, required=True)
p.add_argument('--revision', type=int, default=1)
a = p.parse_args()
here = pathlib.Path(__file__).resolve().parent
version = (here / 'VERSION').read_text().strip()
a.output.mkdir(parents=True, exist_ok=True)
with tempfile.TemporaryDirectory() as td:
    root = pathlib.Path(td)
    def put(src, dst, mode=0o644):
        out = root / dst
        out.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(here / src, out)
        out.chmod(mode)
    app = 'opt/axentra/lab-manager'
    for f in ('labmanager.py', 'labshare.py', 'lab-manager.svg', 'VERSION'):
        put(f, f'{app}/{f}')
    (root / app / 'VERSION').write_text(f'{version}-{a.revision}\n')
    for f in sorted((here / 'lab-kit').rglob('*')):
        if f.suffix in ('.py', '.ps1'):
            put(f.relative_to(here), f'{app}/{f.relative_to(here)}')
    for f in ('axentra-lab-manager', 'axentra-lab-kit'):
        put(f, f'{app}/{f}', 0o755)
    (root / 'usr/bin').mkdir(parents=True)
    for f in ('axentra-lab-manager', 'axentra-lab-kit'):
        (root / 'usr/bin' / f).symlink_to(f'/opt/axentra/lab-manager/{f}')
    put('axentra-lab-manager.desktop', 'usr/share/applications/axentra-lab-manager.desktop')
    put('lab-manager.svg', 'usr/share/icons/hicolor/scalable/apps/axentra-lab-manager.svg')
    for f in ('README.md', 'LAB-KIT.md'):
        put(f, f'usr/share/doc/axentra-lab-manager/{f}')
    size = sum(f.stat().st_size for f in root.rglob('*') if f.is_file() and not f.is_symlink()) // 1024 + 1
    (root / 'DEBIAN').mkdir()
    (root / 'DEBIAN/control').write_text(f'''Package: axentra-lab-manager
Version: {version}-{a.revision}
Section: admin
Priority: optional
Architecture: amd64
Maintainer: Axentra
Installed-Size: {size}
Depends: python3 (>= 3.12), python3-gi, python3-gi-cairo, python3-libvirt, gir1.2-gtk-3.0, gir1.2-spiceclientgtk-3.0, libvirt-daemon-system, libvirt-clients, qemu-system-x86, qemu-utils, virt-manager, ovmf, swtpm, swtpm-tools, genisoimage, acl
Recommends: virtiofsd
Description: Start, watch and connect to virtual machines
 Lists this computer's libvirt virtual machines with live previews, resource
 charts, power options and consoles. Create machines in Virtual Machine Manager,
 or bring over Microsoft's Windows 11 and Office 365 Deployment Lab Kit.
''')
    for d in [root, *(x for x in root.rglob('*') if x.is_dir())]:
        d.chmod(0o755)
    out = a.output / f'axentra-lab-manager_{version}-{a.revision}_amd64.deb'
    subprocess.run(['dpkg-deb', '--root-owner-group', '--build', str(root), str(out)], check=True)
