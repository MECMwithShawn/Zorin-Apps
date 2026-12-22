"""Exercise the installed picker against disposable XDG app registrations."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
DESKTOP = b'[Desktop Entry]\nType=Application\nName=Vault\nExec=/bin/true --flag\nIcon=previous-vault\n\n[Desktop Action Test]\nIcon=leave-me\n'
MESSAGES = DESKTOP.replace(b'Name=Vault', b'Name=iMessage').replace(b'previous-vault', b'previous-messages')


class SwitchPackTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix='axentra-packs-')
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.data = self.root / 'user files'
        self.system = self.root / 'system files'
        self.command = self.root / 'Command with spaces and \\slashes'
        self.env = dict(os.environ, XDG_DATA_HOME=str(self.data), XDG_DATA_DIRS=str(self.system),
                        AXENTRA_COMMAND_HOME=str(self.command))
        self.system_desktop = self.system / 'applications/axentra-vault.desktop'
        self.system_desktop.parent.mkdir(parents=True)
        self.system_desktop.write_bytes(DESKTOP)
        self.vault = self.data / 'applications/axentra-vault.desktop'
        self.messages = self.data / 'applications/custom-messages.desktop'
        self.messages.parent.mkdir(parents=True)
        self.messages.write_bytes(MESSAGES)
        manifests = self.command / 'apps'
        manifests.mkdir(parents=True)
        (manifests / 'imessage.json').write_text(json.dumps({
            'id': 'imessage', 'launch': {'exe': '/usr/bin/gtk-launch', 'args': ['custom-messages']},
            'icon': 'unused-fallback',
        }))
        self.pdf = manifests / 'pdf.json'
        self.pdf_original = {'id': 'pdf', 'name': 'PDF', 'icon': 'previous-pdf', 'launch': {'exe': '/bin/true'}}
        self.pdf.write_text(json.dumps(self.pdf_original))
        self.install()

    def install(self):
        subprocess.run(['bash', str(HERE / 'install.sh')], env=self.env, check=True, capture_output=True)

    def switch(self, name, *, check=True):
        script = self.command / 'icon-packs/switch-pack.py'
        result = subprocess.run(['/usr/bin/python3', str(script), name], env=self.env,
                                capture_output=True, text=True)
        if check:
            self.assertEqual(result.returncode, 0, result.stderr)
        return result

    def desktop_icon(self, filename):
        command = 'from gi.repository import Gio; import sys; print(Gio.DesktopAppInfo.new(sys.argv[1]).get_icon().get_file().get_path())'
        return subprocess.check_output(['/usr/bin/python3', '-c', command, filename], env=self.env, text=True).strip()

    def test_switch_both_packs_and_restore_overrides(self):
        self.assertEqual(self.switch('status').stdout.strip(), 'Installed icons')
        self.assertIn('3 apps', self.switch('neon-etching').stdout)
        pack_root = self.command / 'icon-packs'
        self.assertEqual(self.desktop_icon(self.vault.name), str(pack_root / 'neon-etching/icons/vault.svg'))
        self.assertEqual(self.desktop_icon(self.messages.name), str(pack_root / 'neon-etching/icons/imessage.svg'))
        self.assertEqual(json.loads(self.pdf.read_text())['icon'], str(pack_root / 'neon-etching/icons/pdf.svg'))
        self.assertIn(b'Exec=/bin/true --flag', self.vault.read_bytes())
        self.assertIn(b'Icon=leave-me', self.vault.read_bytes())
        state = pack_root / 'selection.json'
        saved_state = state.read_bytes()
        self.install()
        self.assertEqual(state.read_bytes(), saved_state)
        self.switch('original')
        self.assertEqual(self.desktop_icon(self.vault.name), str(pack_root / 'original/icons/vault.png'))
        self.assertEqual(json.loads(self.pdf.read_text())['icon'], str(pack_root / 'original/icons/pdf.png'))
        self.switch('restore')
        self.assertFalse(self.vault.exists())
        self.assertEqual(self.system_desktop.read_bytes(), DESKTOP)
        self.assertEqual(self.messages.read_bytes(), MESSAGES)
        self.assertEqual(json.loads(self.pdf.read_text()), self.pdf_original)
        self.assertFalse(state.exists())

    def test_restore_keeps_other_edits_made_while_pack_is_selected(self):
        self.switch('neon-etching')
        self.vault.write_bytes(self.vault.read_bytes().replace(b'--flag', b'--updated'))
        self.messages.write_bytes(MESSAGES.replace(b'previous-messages', b'user-changed-icon'))
        self.switch('original')
        self.switch('restore')
        self.assertEqual(self.vault.read_bytes(), DESKTOP.replace(b'--flag', b'--updated'))
        self.assertEqual(self.messages.read_bytes(), MESSAGES.replace(b'previous-messages', b'user-changed-icon'))

    def test_restore_first_version_selection(self):
        self.switch('neon-etching')
        state_path = self.command / 'icon-packs/selection.json'
        state = json.loads(state_path.read_text())
        legacy = {}
        for app, entry in state['entries'].items():
            record = {'original_icon': entry['original_icon'], 'created': bool(entry['created_hash'])}
            if record['created']:
                record['created_contents'] = self.vault.read_text()
            legacy[app] = record
        state_path.write_text(json.dumps(legacy))
        self.switch('restore')
        self.assertFalse(self.vault.exists())
        self.assertEqual(self.messages.read_bytes(), MESSAGES)

    def test_failed_plan_does_not_write_other_overrides(self):
        (self.command / 'icon-packs/neon-etching/icons/pdf.svg').unlink()
        result = self.switch('neon-etching', check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(self.vault.exists())
        self.assertEqual(self.messages.read_bytes(), MESSAGES)


class PackFilesTest(unittest.TestCase):
    def test_both_packs_cover_the_launcher_and_have_valid_original_checksums(self):
        ids = [row['id'] for row in json.loads((HERE / 'routes.json').read_text())]
        self.assertEqual(len(ids), 18)
        for pack in ('original', 'neon-etching'):
            pack_dir = HERE / pack
            assets = json.loads((pack_dir / 'manifest.json').read_text())['assets']
            self.assertEqual([entry['id'] for entry in assets], ids)
            for entry in assets:
                if pack == 'original':
                    for key in ('primary', 'hidpi'):
                        if key in entry:
                            asset = entry[key]
                            self.assertEqual(hashlib.sha256((pack_dir / asset['file']).read_bytes()).hexdigest(), asset['sha256'])
                else:
                    self.assertTrue((pack_dir / entry['file']).is_file())


if __name__ == '__main__':
    unittest.main()
