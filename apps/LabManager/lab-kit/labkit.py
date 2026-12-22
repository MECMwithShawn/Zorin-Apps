#!/usr/bin/env python3
"""Move Microsoft's Windows 11 and Office 365 Deployment Lab Kit from Hyper-V to this computer.

  axentra-lab-kit check                 what this computer has and still needs
  axentra-lab-kit plan FOLDER           show what would be set up, change nothing
  axentra-lab-kit setup FOLDER          convert the disks, then create the networks and VMs
  axentra-lab-kit finish                after the first boot: shutdown, display and guest tools policy

FOLDER holds the lab after the kit's own setup has run on Windows with Hyper-V: a mounted Windows
drive, an external drive or a copy. It is only read. A VM or network that already exists here is
never changed.
"""
import argparse
import base64
import hashlib
import json
import os
import pathlib
import pwd
import re
import shutil
import subprocess
import sys
import time
import urllib.request

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from vhdx import Vhdx, VhdxError, flatten, used_bytes  # noqa: E402

KIT_URL = 'https://info.microsoft.com/ww-landing-windows-11-office-365-lab-kit.html'
HERE = pathlib.Path(__file__).resolve().parent
URI = os.environ.get('LAB_MANAGER_URI', 'qemu:///system')
SETTINGS = pathlib.Path(os.environ.get('XDG_CONFIG_HOME') or pathlib.Path.home() / '.config') / 'lab-manager/settings.json'
GB = 1 << 30
TOOLS_URL = ('https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/archive-virtio/'
             'virtio-win-0.1.302-1/virtio-win-guest-tools.exe')
TOOLS_SHA256 = 'd8ae9ea1e943384ac195e012cd36f82c3161620e5fc9529be4e42e6f420e222d'

CORP, NET = 'HYD-CorpNet', 'HYD-InterNet'
# name: (memory GiB, vCPUs, networks, boot order, kind, role, addresses). The order sets the MAC addresses.
KIT = {
    'HYD-DC1': (4, 2, [CORP], ['hd'], 'server', 'Domain controller · DNS · DHCP', '10.0.0.6'),
    'HYD-GW1': (2, 2, [CORP, NET], ['hd'], 'server', 'Internet gateway (RRAS NAT)', '10.0.0.254 · 192.168.16.254'),
    'HYD-CM1': (12, 4, [CORP, NET], ['hd'], 'server', 'Configuration Manager · WSUS · WDS', '10.0.0.7 · 192.168.16.7'),
    'HYD-CLIENT1': (4, 2, [CORP], ['hd'], 'client', 'Windows 11 · domain joined', 'DHCP'),
    'HYD-CLIENT2': (4, 2, [CORP], ['hd'], 'client', 'Windows 11 · domain joined', 'DHCP'),
    'HYD-CLIENT3': (4, 2, [CORP], ['hd'], 'client', 'Windows 11', 'DHCP'),
    'HYD-CLIENT4': (4, 2, [CORP], ['hd'], 'client', 'Windows 11', 'DHCP'),
    'HYD-Client5': (4, 2, [CORP], ['hd', 'network'], 'client', 'Bare metal · PXE / OSD', 'DHCP'),
    'HYD-Client6': (4, 2, [CORP], ['hd', 'network'], 'client', 'Bare metal · PXE / OSD', 'DHCP'),
}
BLANK = ('HYD-Client5', 'HYD-Client6')  # empty machines for the kit's network-install labs
SERVERS = ('HYD-DC1', 'HYD-GW1', 'HYD-CM1')
KIT_NAMES = {n.lower(): n for n in KIT}
# Fixed MACs, so fix-network.ps1 can tell the two adapters apart: <prefix>:<vm index>
MAC = {CORP: '52:54:00:10:00', NET: '52:54:00:16:00'}

NETWORKS = {
    # No host address: the lab's own DHCP server can't reach your real network.
    CORP: '<network>\n  <name>HYD-CorpNet</name>\n  <bridge name="virbr-hydcorp" stp="on" delay="0"/>\n</network>\n',
    # NAT: your real network only ever sees this computer. The kit's servers have fixed addresses here.
    NET: '''<network>
  <name>HYD-InterNet</name>
  <forward mode="nat"/>
  <bridge name="virbr-hydinet" stp="on" delay="0"/>
  <ip address="192.168.16.1" netmask="255.255.255.0">
    <dhcp><range start="192.168.16.100" end="192.168.16.200"/></dhcp>
  </ip>
</network>
''',
}

DOMAIN = """<domain type='kvm'>
  <name>{name}</name>
  <metadata>
    <libosinfo:libosinfo xmlns:libosinfo="http://libosinfo.org/xmlns/libvirt/domain/1.0">
      <libosinfo:os id="http://microsoft.com/win/{osid}"/>
    </libosinfo:libosinfo>
  </metadata>
  <memory unit='GiB'>{mem}</memory>
  <vcpu>{cpus}</vcpu>
  <os firmware='efi'>
    <type arch='x86_64' machine='q35'>hvm</type>
    <firmware>
      <feature enabled='yes' name='secure-boot'/>
      <feature enabled='yes' name='enrolled-keys'/>
    </firmware>
{boot}  </os>
  <features>
    <acpi/><apic/>
    <hyperv mode='custom'>
      <relaxed state='on'/><vapic state='on'/><spinlocks state='on' retries='8191'/>
      <vpindex state='on'/><runtime state='on'/><synic state='on'/><stimer state='on'/>
      <frequencies state='on'/><tlbflush state='on'/><ipi state='on'/>
    </hyperv>
    <smm state='on'/>
  </features>
  <cpu mode='host-passthrough' check='none' migratable='on'>
    <topology sockets='1' dies='1' cores='{cpus}' threads='1'/>
    <!-- Hidden: when Windows sees VMX/SVM it starts its own hypervisor, which crashed under KVM
         (GW1 looped into Windows recovery). -->
    <feature policy='disable' name='{virt}'/>
  </cpu>
  <clock offset='localtime'>
    <timer name='rtc' tickpolicy='catchup'/><timer name='pit' tickpolicy='delay'/>
    <timer name='hpet' present='no'/><timer name='hypervclock' present='yes'/>
  </clock>
  <on_poweroff>destroy</on_poweroff>
  <on_reboot>restart</on_reboot>
  <on_crash>destroy</on_crash>
  <pm><suspend-to-mem enabled='no'/><suspend-to-disk enabled='no'/></pm>
  <devices>
    <emulator>/usr/bin/qemu-system-x86_64</emulator>
    <disk type='file' device='disk'>
      <driver name='qemu' type='qcow2' cache='none' io='native' discard='unmap'/>
      <source file='{disk}'/>
      <target dev='sda' bus='sata'/>
    </disk>
    <disk type='file' device='cdrom'>
      <driver name='qemu' type='raw'/>
      <source file='{iso}'/>
      <target dev='sdb' bus='sata'/>
      <readonly/>
    </disk>
{nics}    <input type='tablet' bus='usb'/>
    <tpm model='tpm-crb'><backend type='emulator' version='2.0'/></tpm>
    <graphics type='spice' autoport='yes'><listen type='address'/><image compression='off'/></graphics>
    <video><model type='qxl' ram='131072' vram='131072' vgamem='32768' heads='1' primary='yes'/></video>
    <channel type='spicevmc'><target type='virtio' name='com.redhat.spice.0'/></channel>
    <channel type='unix'><target type='virtio' name='org.qemu.guest_agent.0'/></channel>
    <memballoon model='none'/>
  </devices>
</domain>
"""


class Stop(Exception):
    """A problem to explain in plain words, without a traceback."""


def say(text=''):
    print(text, flush=True)


def run(*cmd, **kw):
    return subprocess.run(cmd, check=True, text=True, **kw)


def virsh(*args, check=True):
    p = subprocess.run(['virsh', '-c', URI, *args], text=True, capture_output=True)
    if check and p.returncode:
        raise Stop(f'virsh {args[0]}: {(p.stderr or p.stdout).strip()}')
    return p


# ---------------------------------------------------------------- finding the lab's disks

def scan(folder):
    """Every readable Hyper-V disk under folder, and notes about the ones that aren't."""
    disks, notes = [], []
    for root, _, files in os.walk(folder):
        for f in sorted(files):
            if f.lower().endswith(('.vhdx', '.avhdx')):
                try:
                    disks.append(Vhdx(os.path.join(root, f)))
                except (OSError, VhdxError) as e:
                    notes.append(str(e))
    return disks, notes


def parent_of(disk, disks):
    """The parent file, found by name and confirmed by the id the child recorded for it."""
    others = [d for d in disks if d is not disk]
    by_id = [d for d in others if d.data_id in disk.parent_ids]
    named = [d for d in others if d.name.lower() == disk.parent_name.lower()]
    exact = [d for d in by_id if d in named] or by_id
    if exact:
        return exact[0]
    if named:
        raise Stop(f'{disk.name}: its parent {disk.parent_name} was changed after the checkpoint was made, so '
                   'merging them could give a damaged disk. Copy the lab folder again with every VM shut down.')
    raise Stop(f'{disk.name}: its parent disk {disk.parent_name} isn\'t in this folder. '
               'Point me at the folder that has all of the lab\'s disks.')


def chain_of(disk, disks):
    chain = [disk]
    while chain[0].has_parent:
        parent = parent_of(chain[0], disks)
        if parent in chain:
            raise Stop(f'{disk.name}: its parents form a loop')
        chain.insert(0, parent)
    return chain


def kit_vm(disk):
    """'HYD-CM1_<checkpoint id>.avhdx' and 'HYD-CM1.VHDX' both belong to HYD-CM1."""
    stem = re.sub(r'_[0-9A-Fa-f]{8}(-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}$', '', os.path.splitext(disk.name)[0])
    return KIT_NAMES.get(stem.lower())


def configured_disks(folder):
    """Text of the current Hyper-V settings files. Checkpoints keep theirs in 'Snapshots' instead."""
    text = ''
    for root, _, files in os.walk(folder):
        if os.path.basename(root).lower() == 'virtual machines':
            for f in files:
                if f.lower().endswith('.vmcx'):
                    try:
                        raw = pathlib.Path(root, f).read_bytes()
                    except OSError:
                        continue
                    text += raw.decode('utf-16-le', 'ignore') + raw[1:].decode('utf-16-le', 'ignore')
    return text.lower()


def find_chains(folder, chosen=None):
    """{vm: disks, base first} for every kit VM found, plus notes to show."""
    chosen = dict(chosen or {})
    disks, notes = scan(folder)
    if not disks:
        raise Stop(f'No Hyper-V disks (.vhdx) found in {folder}.' + ''.join(f'\n  {n}' for n in notes))
    mine = {}
    for d in disks:
        if kit_vm(d):
            mine.setdefault(kit_vm(d), []).append(d)
    if not mine:
        raise Stop(f'{folder} has Hyper-V disks, but none from the lab kit (they are named HYD-DC1, HYD-CM1 and so on).')
    current, chains = None, {}
    for vm in KIT:
        own = mine.get(vm)
        if not own:
            continue
        if vm in chosen:
            want = os.path.basename(chosen.pop(vm)).lower()
            tips = [d for d in own if d.name.lower() == want]
            if not tips:
                raise Stop(f'{want} isn\'t one of the disks of {vm}: {", ".join(d.name for d in own)}')
        else:
            parents = {id(parent_of(d, disks)) for d in own if d.has_parent}
            tips = [d for d in own if id(d) not in parents]
            if len(tips) > 1:  # an unused checkpoint branch: ask Hyper-V's settings which one is in use
                current = configured_disks(folder) if current is None else current
                named = [d for d in tips if d.name.lower() in current]
                if len(named) != 1:
                    raise Stop(f'{vm} has more than one disk that could be the current one:\n' +
                               ''.join(f'  {d.name}\n' for d in tips) + f'Pick one with  --disk {vm}=FILENAME')
                notes.append(f'{vm}: using {named[0].name}, the one Hyper-V had in use')
                tips = named
        chains[vm] = chain_of(tips[0], disks)
    if chosen:
        raise Stop(f'No disks found for {", ".join(chosen)}')
    return chains, notes


# ---------------------------------------------------------------- checks

def existing_vms():
    return set(virsh('list', '--all', '--name').stdout.split())


def space_needed(chains, lab):
    """(bytes for the finished disks, extra bytes while converting) for what isn't converted yet."""
    sizes = [used_bytes(c) for vm, c in chains.items() if not (lab / 'disks' / f'{vm}.qcow2').exists()]
    return sum(sizes), max(sizes, default=0)


def free_space(path):
    while not path.exists():
        path = path.parent
    return shutil.disk_usage(path).free


def problems():
    out = []
    if not os.path.exists('/dev/kvm'):
        out.append('Hardware virtualization is off. Turn on Intel VT-x or AMD-V in your computer\'s BIOS/UEFI.')
    missing = [c for c in ('virsh', 'qemu-img', 'genisoimage', 'setfacl', 'swtpm') if not shutil.which(c)]
    if missing:
        out.append(f'Missing programs: {", ".join(missing)}. Reinstall Lab Manager from Axentra Command.')
    elif virsh('uri', check=False).returncode:
        out.append('Your account can\'t manage VMs yet. Sign out and back in. If that doesn\'t help, run '
                   '"sudo usermod -aG libvirt $USER", then sign out and back in.')
    return out


def ram_gib():
    return os.sysconf('SC_PAGE_SIZE') * os.sysconf('SC_PHYS_PAGES') / GB


def show_ram():
    ram, servers = ram_gib(), sum(KIT[n][0] for n in SERVERS)
    say(f'Memory: {ram:.0f} GB. The three servers use {servers} GB together, and each client 4 GB more.')
    if ram < servers + 4:
        say('  That\'s tight: not all three servers fit at once here. HYD-CM1 (12 GB) is the big one.')


# ---------------------------------------------------------------- setting up

def convert(vm, chain, disks):
    out, raw, part = (disks / f'{vm}{ext}' for ext in ('.qcow2', '.raw', '.qcow2.part'))
    if out.exists():
        say(f'  {vm}: already converted')
        return
    say(f'  {vm}: merging {len(chain)} disk{"s" * (len(chain) > 1)}…')
    try:
        flatten(raw, chain)
        run('qemu-img', 'convert', '-f', 'raw', '-O', 'qcow2', str(raw), str(part))
        os.replace(part, out)
    finally:
        raw.unlink(missing_ok=True)
        part.unlink(missing_ok=True)
    say(f'  {vm}: done, {out.stat().st_blocks * 512 / GB:.1f} GB')


def fetch_tools(lab):
    exe = lab / 'downloads/virtio-win-guest-tools.exe'
    exe.parent.mkdir(parents=True, exist_ok=True)
    if not exe.exists() or hashlib.sha256(exe.read_bytes()).hexdigest() != TOOLS_SHA256:
        say('  Downloading the Windows guest tools (32 MB)…')
        try:
            with urllib.request.urlopen(TOOLS_URL, timeout=60) as r:
                data = r.read()
        except OSError as e:
            raise Stop(f'Couldn\'t download the guest tools: {e}. Check your connection and run this again.') from e
        if hashlib.sha256(data).hexdigest() != TOOLS_SHA256:
            raise Stop('The guest tools download didn\'t match its checksum, so it wasn\'t used. Try again later.')
        exe.write_bytes(data)
    return exe


def build_cd(lab):
    """The CD every lab VM gets, labelled LABFIX: the scripts in guest/ plus the guest tools."""
    iso = lab / 'lab-fixup.iso'
    if iso.exists():
        return iso
    exe, stage = fetch_tools(lab), lab / 'iso'
    stage.mkdir(exist_ok=True)
    for f in [exe, *sorted((HERE / 'guest').glob('*.ps1'))]:
        shutil.copyfile(f, stage / f.name)
    new = lab / 'lab-fixup.iso.new'
    run('genisoimage', '-quiet', '-J', '-r', '-V', 'LABFIX', '-o', str(new), str(stage))
    os.replace(new, iso)
    return iso


def let_qemu_in(lab):
    """QEMU runs as its own account, which needs to pass through (not list) the folders above the disks."""
    for d in [lab / 'disks', lab, *lab.parents]:
        st = d.stat()
        if st.st_mode & 0o001:
            continue
        acl = subprocess.run(['getfacl', '-pcn', str(d)], text=True, capture_output=True).stdout
        if re.search(rf'^user:{pwd.getpwnam("libvirt-qemu").pw_uid}:..x', acl, re.M):
            continue
        if st.st_uid != os.getuid():
            raise Stop(f'The VMs can\'t reach {d}. Run this, then try again:\n  sudo setfacl -m u:libvirt-qemu:x {d}')
        run('setfacl', '-m', 'u:libvirt-qemu:x', str(d))


def domain_xml(name, lab, virt):
    from xml.sax.saxutils import escape
    mem, cpus, nets, boot = KIT[name][:4]
    index = list(KIT).index(name) + 1
    quote = {"'": '&apos;'}
    return DOMAIN.format(
        name=name, mem=mem, cpus=cpus, virt=virt, osid='2k22' if name in SERVERS else '11',
        boot=''.join(f"    <boot dev='{b}'/>\n" for b in boot),
        nics=''.join(f"    <interface type='network'><mac address='{MAC[n]}:{index:02x}'/>"
                     f"<source network='{n}'/><model type='e1000e'/></interface>\n" for n in nets),
        disk=escape(str(lab / 'disks' / f'{name}.qcow2'), quote), iso=escape(str(lab / 'lab-fixup.iso'), quote))


def cpu_virt_flag():
    flags = pathlib.Path('/proc/cpuinfo').read_text()
    return 'svm' if re.search(r'^flags.*\bsvm\b', flags, re.M) else 'vmx'


def define(names, lab):
    xml = lab / 'xml'
    xml.mkdir(exist_ok=True)
    for net, text in NETWORKS.items():
        if virsh('net-info', net, check=False).returncode == 0:
            say(f'  Network {net}: already here, left alone')
            continue
        (xml / f'{net}.xml').write_text(text)
        virsh('net-define', str(xml / f'{net}.xml'))
        virsh('net-autostart', net)
        virsh('net-start', net)
        say(f'  Network {net}: created')
    have, virt = existing_vms(), cpu_virt_flag()
    for n in names:
        if n in have:
            say(f'  {n}: already here, left alone')
            continue
        (xml / f'{n}.xml').write_text(domain_xml(n, lab, virt))
        virsh('define', str(xml / f'{n}.xml'))
        say(f'  {n}: created')


def save_plan(names):
    """Tell Lab Manager each VM's role and the start order, keeping anything already set."""
    try:
        data = json.loads(SETTINGS.read_text())
    except FileNotFoundError:
        data = {}
    except (OSError, ValueError):
        say(f'  Couldn\'t read {SETTINGS}, so Lab Manager won\'t show the VMs\' roles.')
        return
    plan = data.get('plan') if isinstance(data.get('plan'), dict) else {}
    data['plan'] = {**{n: list(KIT[n][4:7]) for n in names}, **plan}
    data.setdefault('start_order', [n for n in names if n not in BLANK])
    data.setdefault('wait_for', [n for n in ('HYD-DC1', 'HYD-GW1') if n in names])
    SETTINGS.parent.mkdir(parents=True, exist_ok=True)
    tmp = SETTINGS.with_suffix('.tmp')
    tmp.write_text(json.dumps(data, indent=1))
    os.replace(tmp, SETTINGS)


NEXT = '''
Done. The first start needs a few minutes inside Windows, once:

  1. In Lab Manager, start HYD-DC1, HYD-GW1 and HYD-CM1 and wait for their sign-in screens.
  2. Open HYD-DC1 and sign in as CORP\\LabAdmin. The password is in the kit's Setup Guide.
  3. Open PowerShell as administrator there and run:

       powershell -ExecutionPolicy Bypass -File D:\\lab-setup.ps1

     It fixes networking on all three servers, installs the guest tools, and restarts them.
  4. About ten minutes later, back on this computer:

       axentra-lab-kit finish

  5. Start the clients whenever you need them.
'''


def setup(args, dry):
    folder = pathlib.Path(args.folder).expanduser().resolve()
    lab = pathlib.Path(args.lab).expanduser().resolve()
    if not folder.is_dir():
        raise Stop(f'{folder} isn\'t a folder')
    chosen = {}
    for item in args.disk:
        vm, _, name = item.partition('=')
        if vm.lower() not in KIT_NAMES or not name:
            raise Stop(f'--disk {item}: write it as --disk HYD-CM1=FILENAME')
        chosen[KIT_NAMES[vm.lower()]] = name
    say(f'Looking for the lab in {folder}…')
    chains, notes = find_chains(folder, chosen)
    names = [n for n in KIT if n in chains or n in BLANK]
    found = problems()
    have = set() if found else existing_vms()
    say()
    for n in names:
        what = ' → '.join(d.name for d in chains[n]) if n in chains else 'new empty 120 GB disk'
        say(f'  {n:<12} {"already on this computer, will be left alone" if n in have else what}')
    todo = [n for n in names if n not in have]
    for n in KIT:
        if n not in names:
            notes.append(f'{n}: not found, so it will be skipped')
    for note in notes:
        say(f'  Note: {note}')
    final, extra = space_needed({n: c for n, c in chains.items() if n in todo}, lab)
    free = free_space(lab)
    say(f'\nDisk space in {lab}: up to {final / GB:.0f} GB, plus {extra / GB:.0f} GB while converting. Free: {free / GB:.0f} GB.')
    show_ram()
    if final + extra > free:
        found.append('Not enough free disk space. Choose another drive with  --lab FOLDER')
    if found:
        raise Stop('\n'.join(found))
    if not todo:
        say('\nEvery VM is already on this computer. Nothing to do.')
        return
    if dry:
        say('\nThis was only a look. Nothing was changed.')
        return
    if not args.yes and input('\nSet this up now? The lab folder is only read. [y/N] ').strip().lower() not in ('y', 'yes'):
        say('Nothing was changed.')
        return
    (lab / 'disks').mkdir(parents=True, exist_ok=True)
    say('\nConverting disks. This can take a while; if it stops, run it again and it continues.')
    for n in todo:
        if n in chains:
            convert(n, chains[n], lab / 'disks')
        elif not (lab / 'disks' / f'{n}.qcow2').exists():
            run('qemu-img', 'create', '-q', '-f', 'qcow2', str(lab / 'disks' / f'{n}.qcow2'), '120G')
    say('\nBuilding the setup CD…')
    build_cd(lab)
    let_qemu_in(lab)
    say('\nCreating the networks and VMs…')
    define(todo, lab)
    save_plan(names)
    say(NEXT)


def agent(vm, cmd, args=None):
    msg = {'execute': cmd, **({'arguments': args} if args else {})}
    return json.loads(virsh('qemu-agent-command', vm, '--timeout', '30', json.dumps(msg)).stdout)['return']


def powershell(vm, script):
    """Run PowerShell in the VM as SYSTEM through the guest agent. Returns (exit code, output)."""
    code = base64.b64encode(("$ProgressPreference='SilentlyContinue'\n" + script).encode('utf-16-le')).decode()
    pid = agent(vm, 'guest-exec', {'path': 'powershell.exe', 'capture-output': True, 'arg': [
        '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', code]})['pid']
    deadline = time.time() + 300
    while time.time() < deadline:
        st = agent(vm, 'guest-exec-status', {'pid': pid})
        if st['exited']:
            text = ''.join(base64.b64decode(st[k]).decode('utf-8', 'replace') for k in ('out-data', 'err-data') if k in st)
            return st.get('exitcode', 0), text.strip()
        time.sleep(1)
    raise Stop(f'{vm} didn\'t finish within 5 minutes')


def finish(args):
    found = problems()
    if found:
        raise Stop('\n'.join(found))
    try:
        agent('HYD-DC1', 'guest-ping')
    except Stop as e:
        raise Stop('HYD-DC1 isn\'t answering yet. Start it, run D:\\lab-setup.ps1 in it (see the guide), and give it '
                   f'a few minutes to restart.\n  ({e})') from e
    jobs = [('new-guest-integration-gpo.ps1', 'Shutdown, display and guest tools policy')]
    if args.pause_updates:
        jobs.append(('new-update-gpo.ps1', 'Pause Windows Update policy'))
    for f, label in jobs:
        code, text = powershell('HYD-DC1', (HERE / 'guest' / f).read_text())
        if code:
            raise Stop(f'{label}: failed\n{text}')
        say(f'{label}: done')
    say('Each VM picks this up the next time or two it starts.')


def check(_args):
    show_ram()
    say(f'Free disk space in your home folder: {free_space(pathlib.Path.home()) / GB:.0f} GB. The converted lab needs about 280 GB.')
    found = problems()
    if found:
        raise Stop('\n'.join(found))
    have = [n for n in KIT if n in existing_vms()]
    say(f'Lab VMs already here: {", ".join(have)}' if have else
        f'This computer is ready. Get the lab kit from {KIT_URL}')


def main():
    p = argparse.ArgumentParser(prog='axentra-lab-kit', description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('--pause', action='store_true', help=argparse.SUPPRESS)  # keeps Lab Manager's terminal window open
    sub = p.add_subparsers(dest='cmd', required=True)
    sub.add_parser('check').set_defaults(go=check)
    for cmd in ('plan', 'setup'):
        s = sub.add_parser(cmd)
        s.add_argument('folder')
        s.add_argument('--lab', default='~/vms/lab-kit', help='where to keep the converted lab (default: %(default)s)')
        s.add_argument('--disk', action='append', default=[], metavar='VM=FILE', help='choose the current disk of a VM yourself')
        s.add_argument('--yes', action='store_true', help='don\'t ask before starting')
        s.set_defaults(go=lambda a, dry=cmd == 'plan': setup(a, dry))
    f = sub.add_parser('finish')
    f.add_argument('--pause-updates', action='store_true', help='also stop automatic Windows updates in the lab')
    f.set_defaults(go=finish)
    args = p.parse_args()
    code = 0
    try:
        args.go(args)
    except (Stop, VhdxError) as e:
        say(f'\n{e}')
        code = 1
    except subprocess.CalledProcessError as e:
        say(f'\n{e.cmd[0]} failed (exit code {e.returncode}).')
        code = 1
    except OSError as e:
        say(f'\n{e}')
        code = 1
    except (KeyboardInterrupt, EOFError):
        say('\nStopped. Run it again to continue.')
        code = 130
    if args.pause:
        try:
            input('\nPress Enter to close this window. ')
        except (KeyboardInterrupt, EOFError):
            pass
    return code


if __name__ == '__main__':
    sys.exit(main())
