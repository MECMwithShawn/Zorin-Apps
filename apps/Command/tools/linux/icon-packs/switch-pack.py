#!/usr/bin/python3
"""Switch the user's Axentra launch icons on Linux."""
import argparse
import fcntl
import hashlib
import json
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile

import gi

gi.require_version('Gio', '2.0')
gi.require_version('GLib', '2.0')
from gi.repository import Gio, GLib

ROOT = Path(__file__).resolve().parent
COMMAND = ROOT.parent
DATA = Path(GLib.get_user_data_dir())
STATE = ROOT / 'selection.json'
PACKS = {'original': 'Original', 'neon-etching': 'Neon Etching', 'restore': 'Restore previous icons'}
DESKTOP_ID = re.compile(r'[A-Za-z0-9_.-]+\.desktop\Z')
MANIFEST_ID = re.compile(r'[a-z0-9_-]+\.json\Z')


def atomic_write(path, contents, mode):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=f'.{path.name}.', delete=False) as tmp:
        staged = Path(tmp.name)
        try:
            tmp.write(contents)
            tmp.close()
            staged.chmod(mode)
            staged.replace(path)
        finally:
            staged.unlink(missing_ok=True)


def read_json(path):
    return json.loads(path.read_text())


def snapshot(path):
    if path.is_symlink():
        raise ValueError(f'Cannot edit a symbolic link: {path.name}')
    try:
        return path.read_bytes(), stat.S_IMODE(path.stat().st_mode)
    except FileNotFoundError:
        return None, 0o644


def target_path(kind, name):
    if kind == 'desktop' and DESKTOP_ID.fullmatch(name):
        return DATA / 'applications' / name
    if kind == 'manifest' and MANIFEST_ID.fullmatch(name):
        return COMMAND / 'apps' / name
    raise ValueError(f'Unsupported launcher entry: {name}')


def desktop_field(contents):
    header = re.search(r'^\[Desktop Entry\][ \t]*\r?\n', contents, re.MULTILINE)
    if not header:
        raise ValueError('Missing Desktop Entry section')
    end = re.search(r'^\[', contents[header.end():], re.MULTILINE)
    stop = header.end() + end.start() if end else len(contents)
    field = re.compile(r'^Icon=([^\r\n]*)', re.MULTILINE).search(contents, header.end(), stop)
    if not field:
        raise ValueError('Missing Icon field in Desktop Entry')
    return field


def icon_value(raw, kind):
    contents = raw.decode('utf-8')
    return desktop_field(contents)[1] if kind == 'desktop' else json.loads(contents).get('icon')


def with_icon(raw, kind, icon):
    contents = raw.decode('utf-8')
    if kind == 'desktop':
        field = desktop_field(contents)
        return (contents[:field.start(1)] + icon + contents[field.end(1):]).encode('utf-8')
    data = json.loads(contents)
    if icon is None:
        data.pop('icon', None)
    else:
        data['icon'] = icon
    return (json.dumps(data, ensure_ascii=False, indent=2) + '\n').encode('utf-8')


def pack_value(icons, app, kind):
    path = icons.get(app)
    if path is None or kind == 'manifest':
        return path
    key_file = GLib.KeyFile()
    key_file.set_string('Desktop Entry', 'Icon', path)
    return key_file.get_value('Desktop Entry', 'Icon')


def resolve_entry(route):
    app = route['id']
    manifest_name = f'{app}.json'
    manifest = target_path('manifest', manifest_name)
    # The taskbar launcher reads either the user's full registration or a packaged one.
    # Leave packaged manifests alone: only point an existing per-user registration at the art.
    manifest_exists = manifest.is_file()
    registered = read_json(manifest) if manifest_exists else {}
    launch = registered.get('launch', {})
    candidates = []
    args = launch.get('args', [])
    if launch.get('exe') == '/usr/bin/gtk-launch' and len(args) == 1 and isinstance(args[0], str):
        candidates.append(args[0] if args[0].endswith('.desktop') else f'{args[0]}.desktop')
    if route['desktop']:
        candidates.append(route['desktop'])
    for name in candidates:
        if not DESKTOP_ID.fullmatch(name):
            continue
        try:
            entry = Gio.DesktopAppInfo.new(name)
        except TypeError:
            # PyGObject raises when the C constructor returns NULL for an unknown ID.
            continue
        if entry and entry.get_filename() and entry.get_string('Icon'):
            return 'desktop', name, Path(entry.get_filename())
    if manifest_exists:
        return 'manifest', manifest_name, manifest
    return None


def load_state(routes):
    if not STATE.exists():
        return {'pack': 'restore', 'entries': {}}
    saved = read_json(STATE)
    if 'entries' in saved:
        return saved
    # Migrate the first version, which only offered Neon Etching and used app IDs.
    entries = {}
    for route in routes:
        app = route['id']
        if app not in saved:
            continue
        resolved = resolve_entry(route)
        if resolved is None:
            continue
        kind, name, _ = resolved
        legacy = saved[app]
        entries[app] = {
            'kind': kind, 'name': name, 'original_icon': legacy['original_icon'],
            'created_hash': digest(legacy['created_contents'].encode('utf-8')) if legacy['created'] else None,
        }
    return {'pack': 'neon-etching', 'entries': entries}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def pack_icons(pack):
    directory = ROOT / pack
    icons = {}
    for entry in read_json(directory / 'manifest.json')['assets']:
        if pack == 'original':
            relative = entry.get('hidpi', entry['primary'])['file']
        else:
            relative = entry['file']
        file = (directory / relative).resolve()
        if not file.is_relative_to(directory) or not file.is_file():
            raise ValueError(f'Missing icon in {PACKS[pack]}: {entry["id"]}')
        icons[entry['id']] = str(file)
    return icons


def plan_switch(pack, routes, selection):
    prior = selection['entries']
    previous_icons = pack_icons(selection['pack']) if prior else {}
    chosen_icons = pack_icons(pack) if pack != 'restore' else {}
    plan, entries = [], {}
    for route in routes:
        app = route['id']
        record = prior.get(app)
        if record:
            kind, name = record['kind'], record['name']
            target = target_path(kind, name)
            before, mode = snapshot(target)
            if before is not None and icon_value(before, kind) == pack_value(previous_icons, app, kind):
                created = record['created_hash'] == digest(before)
                if pack == 'restore':
                    after = None if created else with_icon(before, kind, record['original_icon'])
                else:
                    after = with_icon(before, kind, pack_value(chosen_icons, app, kind))
                    entries[app] = {**record, 'created_hash': digest(after) if created else None}
                if before != after:
                    plan.append((target, before, after, mode))
                continue
        if pack == 'restore':
            continue  # A removed entry or an independently changed icon belongs to the user.
        resolved = resolve_entry(route)
        if not resolved:
            continue
        kind, name, source = resolved
        target = target_path(kind, name)
        before, mode = snapshot(target)
        baseline = before if before is not None else source.read_bytes()
        after = with_icon(baseline, kind, pack_value(chosen_icons, app, kind))
        entries[app] = {
            'kind': kind, 'name': name, 'original_icon': icon_value(baseline, kind),
            'created_hash': digest(after) if before is None else None,
        }
        if before != after:
            plan.append((target, before, after, mode))
    if pack != 'restore' and not entries:
        raise ValueError('No installed Axentra app entries were found.')
    destinations = {(entry['kind'], entry['name']) for entry in entries.values()}
    if len(destinations) != len(entries):
        raise ValueError('Multiple Axentra apps use the same launcher entry.')
    return plan, entries


def apply(pack):
    with (ROOT / '.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        routes = read_json(ROOT / 'routes.json')
        plan, entries = plan_switch(pack, routes, load_state(routes))
        completed = []
        try:
            for target, before, after, mode in plan:
                if after is None:
                    target.unlink()
                else:
                    atomic_write(target, after, mode)
                completed.append((target, before, mode))
            if entries:
                data = {'pack': pack, 'entries': entries}
                atomic_write(STATE, (json.dumps(data, indent=2) + '\n').encode(), 0o600)
            else:
                STATE.unlink(missing_ok=True)
        except OSError:
            for target, before, mode in reversed(completed):
                if before is None:
                    target.unlink(missing_ok=True)
                else:
                    atomic_write(target, before, mode)
            raise
        return len(entries)


def current_pack():
    if not STATE.exists():
        return 'restore'
    return read_json(STATE).get('pack', 'neon-etching')


def choose():
    active = current_pack()
    rows = [value for key, label in PACKS.items() for value in ('TRUE' if active == key else 'FALSE', label)]
    result = subprocess.run([
        'zenity', '--list', '--radiolist', '--title=Axentra Icon Packs',
        '--text=Choose the icons shown for your Axentra apps.', '--width=420', '--height=365',
        '--column=Selected', '--column=Icon pack', '--print-column=2', *rows,
    ], capture_output=True, text=True)
    if result.returncode == 1:
        return None
    result.check_returncode()
    return next((key for key, label in PACKS.items() if label == result.stdout.strip()), None)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('pack', choices=(*PACKS, 'status'), nargs='?')
    args = parser.parse_args()
    try:
        if args.pack == 'status':
            pack = current_pack()
            print('Installed icons' if pack == 'restore' else PACKS[pack])
            return
        pack = args.pack or choose()
        if pack is None:
            return
        count = apply(pack)
        message = f'{PACKS[pack]} selected for {count} apps.' if count else 'Restored installed icons.'
        print(message)
        if args.pack is None and shutil.which('notify-send'):
            subprocess.run(['notify-send', 'Axentra Icon Packs', f'{message} Reopen the launcher to see it.'], check=False)
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as error:
        if args.pack is None and shutil.which('zenity'):
            subprocess.run(['zenity', '--error', '--title=Axentra Icon Packs', '--text', str(error)], check=False)
        print(f'Axentra Icon Packs: {error}', file=sys.stderr)
        raise SystemExit(1)


if __name__ == '__main__':
    main()
