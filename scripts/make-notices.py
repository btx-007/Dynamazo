"""Writes packaging/THIRD-PARTY-NOTICES.txt: every library built into Dynamazo's programs with its licence.

Reads `cargo metadata` and the licence files in the downloaded crates (all systems, no test or build tools).
Equal texts are printed once. Run it after changing dependencies: python scripts/make-notices.py
"""
import json
import os
import re
import subprocess

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
PROGRAMS = ["dynamazo-app", "dynamazo-cli", "dynamazo-launch", "dynamazo-filter"]
IS_LICENCE = re.compile(r"^(copying|notice|unlicense|copyright|ofl|ufl|hack-regular\.txt|egui-icons\.txt)|licen[cs]e", re.I)
SOURCE = (".rs", ".py", ".toml", ".yml", ".sh", ".json", ".xml", ".ttf")
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit
persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""

meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked"], cwd=ROOT, check=True,
                                 capture_output=True).stdout)
packages = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
todo = [i for i, p in packages.items() if p["name"] in PROGRAMS]
seen = set(todo)
while todo:
    for d in nodes[todo.pop()]["deps"]:
        if any(k["kind"] is None for k in d["dep_kinds"]) and d["pkg"] not in seen:
            seen.add(d["pkg"])
            todo.append(d["pkg"])
libs = sorted((packages[i] for i in seen if packages[i]["source"]), key=lambda p: (p["name"], p["version"]))

texts, missing = {}, []
for p in libs:
    folder = os.path.dirname(p["manifest_path"])
    found = []
    for d, subdirs, files in os.walk(folder):
        subdirs[:] = [s for s in subdirs if s not in ("tests", "benches", "examples", "target")]
        found += [os.path.join(d, f) for f in files if IS_LICENCE.search(f) and not f.endswith(SOURCE)]
    name = f"{p['name']} {p['version']}"
    if not found:
        missing.append(p)
    for f in sorted(found):
        with open(f, encoding="utf-8", errors="replace") as h:
            text = "\n".join(line.rstrip() for line in h.read().replace("\r\n", "\n").strip().split("\n"))
        key = re.sub(r"\s+", " ", text)
        names = texts.setdefault(key, (text, []))[1]
        if name not in names:
            names.append(name)

line = "=" * 100
out = ["DYNAMAZO: LICENCES OF THE LIBRARIES IT CONTAINS", "",
       "Dynamazo itself is licensed under the Apache License 2.0 (LICENSE.txt). It contains the libraries below.", "",
       "rawler (GNU Lesser General Public License 2.1) reads camera RAW files. Its source code:",
       "https://github.com/dnglab/dnglab and https://crates.io/crates/rawler. It is built into the programs unchanged.",
       "You may change it and build Dynamazo with your own version: Dynamazo's complete source code and build",
       "instructions are at https://github.com/btx-007/Dynamazo. You may also examine the programs for that purpose.", "",
       "option-ext (Mozilla Public License 2.0) is used unchanged; source: https://crates.io/crates/option-ext.", "",
       "Where a library offers a choice of licences, the most permissive one (MIT, Apache-2.0 or similar) is used.",
       "The source of every library is at https://crates.io/crates/<name>.", "", line, "LIBRARIES", line, ""]
out += [f"{p['name']} {p['version']}: {p['license']}" for p in libs]
if missing:
    out += ["", line, "Libraries that come without a licence file. Their authors, and the licence they name:", line, ""]
    for p in missing:
        who = ", ".join(re.sub(r"\s*<[^>]*>", "", a) for a in p["authors"]) or f"the {p['name']} authors"
        out.append(f"{p['name']} {p['version']}: {p['license']}. Copyright (c) {who}")
    out += ["", "MIT License, for those of them that offer it:", "", MIT, "",
            "Apache License 2.0, for the others: see LICENSE.txt."]
for text, names in sorted(texts.values(), key=lambda t: t[1][0]):
    out += ["", line, *(", ".join(names[i:i + 4]) for i in range(0, len(names), 4)), line, "", text]
path = os.path.join(ROOT, "packaging", "THIRD-PARTY-NOTICES.txt")
with open(path, "w", encoding="utf-8", newline="\n") as h:
    h.write("\n".join(out) + "\n")
print(f"{len(libs)} libraries, {len(texts)} texts, {os.path.getsize(path) // 1024} KB")
print("without a licence file:", ", ".join(f"{p['name']} ({p['license']})" for p in missing))
