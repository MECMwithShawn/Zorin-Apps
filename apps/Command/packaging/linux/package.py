#!/usr/bin/env python3
"""Package the native Rust binary for Zorin 18 / Ubuntu 24.04 x86_64."""
import argparse, hashlib, os, pathlib, shutil, stat, subprocess, tempfile, tomllib
p=argparse.ArgumentParser()
p.add_argument('--output',type=pathlib.Path,required=True)
p.add_argument('--catalog-root',type=pathlib.Path,
               help='Verified local suite catalog from register-local-packages.py')
p.add_argument('--revision',type=int,default=1)
p.add_argument('--packaged-catalog-icons',action='store_true',
               help="Ship the catalog folder's icons (copied from each app's own package) instead of the suite renderer's")
a=p.parse_args(); root=pathlib.Path(__file__).resolve().parents[2]
# Catalog icons the suite renderer doesn't draw as PNG: the master art Command itself embeds.
SVG_MASTERS={'usb':'assets/usb-outline.svg'}
RECOMPRESS=r'''
import gi,os,sys;gi.require_version('GdkPixbuf','2.0');from gi.repository import GdkPixbuf
a=sys.argv[1:]
for dst,src in zip(a[::2],a[1::2]):
    n=GdkPixbuf.Pixbuf.new_from_file(dst).get_width();src=src.format(n);name=os.path.basename(dst)
    if not os.path.isfile(src): print(f'catalog icon {name}: no {n}px render, kept as copied');continue
    art=GdkPixbuf.Pixbuf.new_from_file(src);art.savev(dst,'png',['compression'],['9'])
    back=GdkPixbuf.Pixbuf.new_from_file(dst)
    assert (back.get_width(),back.get_has_alpha(),back.get_pixels())==(art.get_width(),art.get_has_alpha(),art.get_pixels()),dst
    print(f'catalog icon {name}: suite renderer, {n}px')
'''

def suite_catalog_icons(folder):
    """Replace each staged catalog icon with the suite renderer's art (tools/suite-icons/src/suite.rs).

    register-local-packages.py copies each icon out of that app's own package, which can predate
    the suite artwork. PNGs keep their pixel size and are only recompressed, checked pixel for
    pixel; an icon with no render or master stays as copied."""
    with tempfile.TemporaryDirectory(prefix='command-suite-icons-') as renders:
        subprocess.run(['cargo','run','--release','--locked','-q','--manifest-path',str(root/'tools/suite-icons/Cargo.toml'),
                        '--',renders],check=True,stdout=subprocess.DEVNULL)
        pairs=[]
        for icon in sorted(folder.iterdir()):
            if icon.suffix=='.svg' and icon.stem in SVG_MASTERS:
                shutil.copyfile(root/SVG_MASTERS[icon.stem],icon);print(f'catalog icon {icon.name}: {SVG_MASTERS[icon.stem]}')
            elif icon.suffix=='.png': pairs+=[str(icon),f'{renders}/{icon.stem}-{{}}.png']
            else: print(f'catalog icon {icon.name}: kept as copied')
        subprocess.run(['/usr/bin/python3','-I','-c',RECOMPRESS,*pairs],check=True)

def installed_size(tree):
    """Installed-Size in KiB of the payload under tree, counted like dpkg-gencontrol (Debian
    policy 5.6.20 asks for the size rounded up): each regular file or symlink adds its own size
    rounded up to whole KiB (hard links once), anything else, directories and the root included,
    adds 1. Entries are lstat'ed and never followed, so usr/bin/axentra-command counts as a link,
    not as the /opt binary it points to on the build host."""
    total,seen=1,set()
    for top,dirs,files in os.walk(tree):
        for name in dirs+files:
            st=os.lstat(os.path.join(top,name))
            if not (stat.S_ISREG(st.st_mode) or stat.S_ISLNK(st.st_mode)): total+=1
            elif (st.st_dev,st.st_ino) not in seen:
                total+=-(-st.st_size//1024)
                if st.st_nlink>1: seen.add((st.st_dev,st.st_ino))
    return total
if a.revision < 1: p.error('--revision must be positive')
version=tomllib.loads((root/'Cargo.toml').read_text())['package']['version']
a.output.mkdir(parents=True,exist_ok=True); a.output=a.output.resolve()
binary=pathlib.Path(os.environ.get('CARGO_TARGET_DIR',root/'target'))/'release/AxentraCommand'
if not binary.is_file(): raise SystemExit('Build with cargo build --release --locked first')
with tempfile.TemporaryDirectory(prefix='command-package-') as td:
    stage=pathlib.Path(td); app=stage/'opt/axentra/command'; app.mkdir(parents=True)
    shutil.copy2(binary,app/binary.name);shutil.copy2(root/'packaging/linux/install-apps',app)
    policy=stage/'usr/share/polkit-1/actions';policy.mkdir(parents=True);shutil.copy2(root/'packaging/linux/io.github.mecmwithshawn.axentra-command.policy',policy)
    (app/'VERSION').write_text(f'{version}-{a.revision}\n')
    bin_dir=stage/'usr/bin';bin_dir.mkdir(parents=True);(bin_dir/'axentra-command').symlink_to('/opt/axentra/command/AxentraCommand')
    desktop=stage/'usr/share/applications';desktop.mkdir(parents=True);shutil.copy2(root/'packaging/linux/axentra-command.desktop',desktop)
    subprocess.run(['desktop-file-validate',str(desktop/'axentra-command.desktop')],check=True)
    icon=stage/'usr/share/icons/hicolor/256x256/apps/axentra-command.png';icon.parent.mkdir(parents=True)
    # Decode the existing icon without altering its design.
    subprocess.run(['/usr/bin/python3','-c',"import gi,sys;gi.require_version('GdkPixbuf','2.0');from gi.repository import GdkPixbuf;p=GdkPixbuf.Pixbuf.new_from_file_at_scale(sys.argv[1],256,256,True);p.savev(sys.argv[2],'png',[],[])",str(root/'assets/command.ico'),str(icon)],check=True)
    if a.catalog_root:
        metadata=pathlib.Path('usr/share/swcatalog/xml/axentra-local.xml')
        catalog_icons=pathlib.Path('usr/share/axentra/command/catalog-icons')
        # Match the existing launcher IDs for Software's loose-package lookup.
        subprocess.run(['appstreamcli','validate','--no-net','--override=cid-desktopapp-is-not-rdns=info',str(a.catalog_root/metadata)],check=True)
        (stage/metadata).parent.mkdir(parents=True,exist_ok=True)
        shutil.copy2(a.catalog_root/metadata,stage/metadata)
        shutil.copytree(a.catalog_root/catalog_icons,stage/catalog_icons)
        if not a.packaged_catalog_icons: suite_catalog_icons(stage/catalog_icons)
    doc=stage/'usr/share/doc/axentra-command';doc.mkdir(parents=True)
    (doc/'copyright').write_text('Axentra Command\nCopyright Axentra contributors\nLicense: MIT (as declared by the source project)\n')
    size=installed_size(stage)  # before DEBIAN/, which dpkg doesn't unpack
    control=stage/'DEBIAN';control.mkdir()
    (control/'control').write_text(f'''Package: axentra-command
Version: {version}-{a.revision}
Section: utils
Priority: optional
Architecture: amd64
Maintainer: Axentra
Installed-Size: {size}
Depends: libc6 (>= 2.39), libgtk-3-0t64, libwebkit2gtk-4.1-0, libayatana-appindicator3-1, libxdo3, curl, xdg-utils, pkexec
Description: Axentra application launcher and management dashboard
 Native Rust application with the existing Axentra interface.
 Built for Zorin OS 18 and Ubuntu 24.04 on x86_64.
''')
    # The root is the data tarball's './' entry; TemporaryDirectory creates it 0700.
    stage.chmod(0o755)
    for path in stage.rglob('*'):
        if path.is_symlink(): continue
        path.chmod(0o755 if path.is_dir() or path in (app/binary.name,app/'install-apps') else 0o644)
    output=a.output/f'axentra-command_{version}-{a.revision}_amd64.deb'
    subprocess.run(['dpkg-deb','--root-owner-group','--build',str(stage),str(output)],check=True)
    digest=hashlib.sha256(output.read_bytes()).hexdigest();(a.output/'SHA256SUMS.txt').write_text(f'{digest}  {output.name}\n')
    print(output)
