# "Open in Axentra Terminal" in Files (Nautilus), for a folder or the folder's background.
import subprocess

from gi.repository import GObject, Nautilus

EXE = "/opt/axentra/terminal/AxentraTerminal"


class AxentraTerminalMenu(GObject.GObject, Nautilus.MenuProvider):
    def _open(self, _item, path):
        subprocess.Popen([EXE, "--working-directory", path], start_new_session=True,
                         stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def _items(self, location):
        path = location.get_path() if location else None
        if not path:
            return []
        item = Nautilus.MenuItem(name="AxentraTerminal::Open", label="Open in Axentra Terminal", icon="axentra-terminal")
        item.connect("activate", self._open, path)
        return [item]

    def get_file_items(self, files):
        if len(files) != 1 or not files[0].is_directory():
            return []
        return self._items(files[0].get_location())

    def get_background_items(self, folder):
        return self._items(folder.get_location())
