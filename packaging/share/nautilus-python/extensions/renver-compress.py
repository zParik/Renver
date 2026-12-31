"""Adds Renver to the menu of videos in Nautilus."""

import subprocess

from gi.repository import GObject, Nautilus

SIZES = (10, 50, 500)


class RenverCompress(GObject.GObject, Nautilus.MenuProvider):
    def get_file_items(self, *args):
        # Nautilus before 43 passes its window first.
        files = args[-1]
        paths = [file.get_location().get_path() for file in files]
        if not files or None in paths or not all(file.get_mime_type().startswith("video/") for file in files):
            return []
        top = Nautilus.MenuItem(name="Renver::compress", label="Compress with Renver")
        menu = Nautilus.Menu()
        top.set_submenu(menu)
        for size in SIZES:
            item = Nautilus.MenuItem(name=f"Renver::compress{size}", label=f"Fit into {size} MB")
            item.connect("activate", self.compress, size, paths)
            menu.append_item(item)
        if len(paths) > 1:
            return [top]
        copy = Nautilus.MenuItem(name="Renver::copy", label="Save a copy with Renver...")
        copy.connect("activate", self.copy, paths[0])
        return [top, copy]

    def copy(self, _item, path):
        subprocess.Popen(["nvr", "copy", path], start_new_session=True)

    def compress(self, _item, size, paths):
        subprocess.Popen(["nvr", "compress", "--size", str(size), *paths], start_new_session=True)
