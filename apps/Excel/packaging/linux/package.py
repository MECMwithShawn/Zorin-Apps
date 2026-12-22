#!/usr/bin/env python3
"""Package the native Rust binary for Zorin 18 / Ubuntu 24.04 x86_64."""
import argparse, hashlib, os, pathlib, re, shutil, stat, subprocess, sys, tempfile, tomllib
p=argparse.ArgumentParser()
p.add_argument('--output',type=pathlib.Path,required=True)
p.add_argument('--revision',type=int,default=1)
a=p.parse_args(); root=pathlib.Path(__file__).resolve().parents[2]
if a.revision < 1: p.error('--revision must be positive')
version=tomllib.loads((root/'Cargo.toml').read_text())['package']['version']
a.output.mkdir(parents=True,exist_ok=True); a.output=a.output.resolve()
binary=root/'target/release/AxentraExcel'

def installed_size(stage):
    """Installed-Size in KiB: dpkg-gencontrol's per-entry rules, minus the root and DEBIAN/.

    Each regular file counts its size rounded up to whole KiB (hard links once), and every other
    entry (directories, symlinks) counts 1 KiB. dpkg-gencontrol rounds a symlink's target length
    up to whole KiB instead, which is the same 1 KiB for any target up to 1024 bytes long.
    Everything is lstat'ed and os.walk doesn't follow links: /usr/bin/axentra-excel is an absolute
    symlink, and following it would count the build host's installed /opt binary instead of this
    package's.

    Unlike dpkg-gencontrol, which counts every entry it finds under the build directory, this
    leaves out the staging root itself (it becomes the existing '/') and DEBIAN/ with everything
    in it (it isn't unpacked onto the system). DEBIAN/ is still empty when this runs, so the
    result is 2 KiB below what dpkg-gencontrol would report for the same tree.
    """
    total=0; seen=set()
    for top,dirs,files in os.walk(stage,followlinks=False):
        if pathlib.Path(top)==stage: dirs[:]=[d for d in dirs if d!='DEBIAN']
        for name in dirs+files:
            st=os.lstat(os.path.join(top,name))
            if stat.S_ISREG(st.st_mode):
                if st.st_nlink>1:
                    if (st.st_dev,st.st_ino) in seen: continue
                    seen.add((st.st_dev,st.st_ino))
                total+=-(-st.st_size//1024)
            else:
                total+=1
    return total

def write_sums(folder, built):
    # One line per .deb in the folder, oldest version first; lines for unchanged debs stay byte-identical.
    sums=folder/'SHA256SUMS.txt'; old={}
    if sums.is_file():
        for line in sums.read_text().splitlines():
            digest,sep,name=line.partition('  ')
            if sep: old[name]=digest
    natural=lambda path:[int(t) if t.isdigit() else t for t in re.split(r'(\d+)',path.name)]
    lines=[]
    for deb in sorted(folder.glob('*.deb'),key=natural):
        with deb.open('rb') as f: digest=hashlib.file_digest(f,'sha256').hexdigest()
        if deb.name!=built and deb.name in old and old[deb.name]!=digest:
            print(f'warning: {deb.name} no longer matches its SHA256SUMS.txt entry',file=sys.stderr)
        lines.append(f'{digest}  {deb.name}\n')
    tmp=sums.with_name('.SHA256SUMS.txt.tmp');tmp.write_text(''.join(lines));tmp.replace(sums)
if not binary.is_file(): raise SystemExit('Build with cargo build --release --locked first')
with tempfile.TemporaryDirectory(prefix='excel-package-') as td:
    stage=pathlib.Path(td); app=stage/'opt/axentra/excel'; app.mkdir(parents=True)
    shutil.copy2(binary,app/binary.name);(app/'VERSION').write_text(version+'\n')
    bin_dir=stage/'usr/bin';bin_dir.mkdir(parents=True);(bin_dir/'axentra-excel').symlink_to('/opt/axentra/excel/AxentraExcel')
    desktop=stage/'usr/share/applications';desktop.mkdir(parents=True);shutil.copy2(root/'packaging/linux/axentra-excel.desktop',desktop)
    subprocess.run(['desktop-file-validate',str(desktop/'axentra-excel.desktop')],check=True)
    # Icons come from the suite renderer (assets/excel-<size>.png).
    for size in (16,24,32,48,64,128,256,512):
        icon=stage/f'usr/share/icons/hicolor/{size}x{size}/apps/axentra-excel.png';icon.parent.mkdir(parents=True)
        shutil.copy2(root/f'assets/excel-{size}.png',icon)
    # Axentra Command reads packaged manifests from here.
    manifest=stage/'usr/share/axentra/command/apps';manifest.mkdir(parents=True);shutil.copy2(root/'packaging/linux/excel.json',manifest)
    doc=stage/'usr/share/doc/axentra-excel';doc.mkdir(parents=True)
    (doc/'copyright').write_text('Axentra Excel\nCopyright Axentra contributors\nLicense: MIT (as declared by the source project)\n')
    control=stage/'DEBIAN';control.mkdir()
    # TemporaryDirectory is 0700, and the root's mode becomes the data tarball's './' entry.
    stage.chmod(0o755)
    (control/'control').write_text(f'''Package: axentra-excel
Version: {version}-{a.revision}
Section: editors
Priority: optional
Architecture: amd64
Maintainer: Axentra
Installed-Size: {installed_size(stage)}
Depends: libc6 (>= 2.39), libgcc-s1, libglib2.0-0t64, libgtk-3-0t64, libgdk-pixbuf-2.0-0, libcairo2, libwebkit2gtk-4.1-0, libjavascriptcoregtk-4.1-0, libsoup-3.0-0, xdg-utils
Description: Spreadsheets with formulas, formatting and .xlsx files
 Axentra Excel edits spreadsheets with an Excel-style ribbon, formula bar and
 grid. It opens .xlsx, .xlsm, .csv and tab-delimited .tsv/.txt files, and it
 saves .xlsx, .csv and tab-delimited .tsv/.txt files. Macros in .xlsm
 workbooks aren't kept. Native Rust application; built for Zorin OS 18 and
 Ubuntu 24.04 on x86_64.
''')
    for path in stage.rglob('*'):
        if path.is_symlink(): continue
        path.chmod(0o755 if path.is_dir() or path==app/binary.name else 0o644)
    output=a.output/f'axentra-excel_{version}-{a.revision}_amd64.deb'
    subprocess.run(['dpkg-deb','--root-owner-group','--build',str(stage),str(output)],check=True)
    write_sums(a.output,output.name)
    print(output)
