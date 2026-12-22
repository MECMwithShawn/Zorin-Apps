#!/usr/bin/env bash
set -euo pipefail

source_dir=$(cd -- "$(dirname -- "$0")" && pwd)
data_dir=${XDG_DATA_HOME:-$HOME/.local/share}
command_dir=${AXENTRA_COMMAND_HOME:-$data_dir/axentra/command}
pack_dir=$command_dir/icon-packs
applications_dir=$data_dir/applications

if [[ $data_dir != /* || $command_dir != /* ]]; then
    printf '%s\n' 'XDG_DATA_HOME and AXENTRA_COMMAND_HOME must be absolute paths.' >&2
    exit 1
fi
if [[ $data_dir =~ [[:cntrl:]] || $command_dir =~ [[:cntrl:]] ]]; then
    printf '%s\n' 'Installation paths must not contain control characters.' >&2
    exit 1
fi

if ! /usr/bin/python3 -c 'from gi.repository import Gio'; then
    printf '%s\n' 'Install the system python3 and python3-gi packages, then run this installer again.' >&2
    exit 1
fi

mkdir -p -- "$pack_dir" "$applications_dir"
install -m 755 -- "$source_dir/switch-pack.py" "$pack_dir/switch-pack.py"
install -m 644 -- "$source_dir/routes.json" "$pack_dir/routes.json"
cp -R -- "$source_dir/original" "$source_dir/neon-etching" "$pack_dir/"

/usr/bin/python3 - "$pack_dir/switch-pack.py" "$applications_dir/axentra-icon-packs.desktop" <<'PY'
import sys
from pathlib import Path

script, destination = sys.argv[1:]
# The desktop-file loader unescapes backslashes before parsing the Exec arguments.
quoted = ''.join('\\' + char if char in '\\"$`' else char for char in script)
exec_argument = '"' + quoted.replace('\\', '\\\\').replace('%', '%%') + '"'
Path(destination).write_text(f'''[Desktop Entry]
Type=Application
Name=Axentra Icon Packs
Comment=Switch between the Original and Neon Etching app icons
Exec=/usr/bin/python3 {exec_argument}
Icon=preferences-desktop-theme
Terminal=false
Categories=Settings;DesktopSettings;
Keywords=Axentra;Icons;Theme;Original;Neon;
''', encoding='utf-8')
PY

printf 'Installed Axentra Icon Packs in %s\n' "$pack_dir"
printf '%s\n' 'Open Axentra Icon Packs from the applications menu to choose a pack.'
