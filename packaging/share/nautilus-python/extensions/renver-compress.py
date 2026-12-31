"""Adds "Edit with Renver" to the menu of videos in Nautilus."""

import subprocess

from gi.repository import GObject, Nautilus

SIZES = (10, 50, 500)
TRACKS = (("game", "Game"), ("background", "Background"), ("mic", "Microphone"), ("discord", "Discord"))


class RenverCompress(GObject.GObject, Nautilus.MenuProvider):
    def get_file_items(self, *args):
        # Nautilus before 43 passes its window first.
        files = args[-1]
        paths = [file.get_location().get_path() for file in files]
        if not files or None in paths or not all(file.get_mime_type().startswith("video/") for file in files):
            return []
        top, menu = self.submenu("edit", "Edit with Renver")
        # The window takes one video.
        if len(paths) == 1:
            menu.append_item(self.item("copy", "Choose tracks and size...", ["copy"], paths))
        compress, sizes = self.submenu("compress", "Compress")
        for size in SIZES:
            sizes.append_item(self.item(f"compress{size}", f"Fit into {size} MB", ["compress", "--size", str(size)], paths))
        menu.append_item(compress)
        split, tracks = self.submenu("split", "Split track")
        for key, name in TRACKS:
            tracks.append_item(self.item(f"split{key}", f"Only {name}", ["copy", "--track", key], paths))
        menu.append_item(split)
        return [top]

    def submenu(self, name, label):
        item, menu = Nautilus.MenuItem(name=f"Renver::{name}", label=label), Nautilus.Menu()
        item.set_submenu(menu)
        return item, menu

    def item(self, name, label, args, paths):
        item = Nautilus.MenuItem(name=f"Renver::{name}", label=label)
        item.connect("activate", self.run, args, paths)
        return item

    def run(self, _item, args, paths):
        subprocess.Popen(["nvr", *args, *paths], start_new_session=True)
