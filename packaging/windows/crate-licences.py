"""Prints the licences of the crates that a program is linked with.

Reads the output of `cargo metadata` and follows the normal dependencies of the
root package, because build tools do not end up in the program.
"""

import json
import pathlib
import sys

data = json.load(sys.stdin)
packages = {package["id"]: package for package in data["packages"]}
nodes = {node["id"]: node for node in data["resolve"]["nodes"]}
root = data["resolve"]["root"]

linked, waiting = set(), [root]
while waiting:
    for dep in nodes[waiting.pop()]["deps"]:
        if dep["pkg"] not in linked and any(kind["kind"] is None for kind in dep["dep_kinds"]):
            linked.add(dep["pkg"])
            waiting.append(dep["pkg"])

# Without a source it is a crate of this repository, which LICENSE.txt covers.
for package in sorted((packages[id] for id in linked if packages[id]["source"]), key=lambda package: package["name"]):
    folder = pathlib.Path(package["manifest_path"]).parent
    # A crate can be offered under several licences. All of their texts go in.
    texts = sorted(file for file in folder.iterdir()
                   if file.is_file() and file.name.lower().startswith(("licen", "copying", "unlicense", "notice")))
    if not texts:
        print(f"no licence text in {package['name']} {package['version']} ({package['license']})", file=sys.stderr)
    print("=" * 78)
    print(package["name"], package["version"], "-", package["license"])
    print(package["repository"] or "")
    print("=" * 78)
    for text in texts:
        print(f"\n--- {text.name}\n")
        print(text.read_text(encoding="utf-8", errors="replace").strip())
    print()
