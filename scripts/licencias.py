"""Reúne las licencias de todo lo que acaba dentro del ejecutable.

    python scripts/licencias.py

Escribe LICENSES-THIRD-PARTY.txt y actualiza la tabla de CREDITS.md. Hay que
volver a pasarlo cuando cambien las dependencias.
"""

import json
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGET = "x86_64-pc-windows-msvc"
NAMES = re.compile(r"^(licen[sc]e|copying|copyright|notice|unlicense)", re.I)
START, END = "<!-- tabla -->", "<!-- fin de la tabla -->"


def packages():
    """Los paquetes que se enlazan, sin los de compilar ni los de probar."""
    out = subprocess.run(
        ["cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", TARGET],
        cwd=ROOT, check=True, capture_output=True, encoding="utf-8",
    )
    data = json.loads(out.stdout)
    nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
    byid = {p["id"]: p for p in data["packages"]}
    macros = {i for i, p in byid.items() if any("proc-macro" in t["kind"] for t in p["targets"])}
    todo = [i for i in data["workspace_members"] if byid[i]["name"] == "eklypse"]
    seen = set()
    while todo:
        current = todo.pop()
        if current in seen or current in macros:
            continue
        seen.add(current)
        todo += [
            d["pkg"] for d in nodes[current]["deps"]
            if any(k["kind"] is None for k in d["dep_kinds"])
        ]
    found = [byid[i] for i in seen if byid[i]["source"]]
    return sorted(found, key=lambda p: (p["name"], p["version"]))


def texts(package):
    folder = Path(package["manifest_path"]).parent
    files = sorted(f for f in folder.iterdir() if f.is_file() and NAMES.match(f.name))
    for file in files:
        text = file.read_text(encoding="utf-8", errors="replace")
        yield "\n".join(line.rstrip() for line in text.strip().splitlines())


def main():
    found = packages()
    by_text, missing = {}, []
    for package in found:
        label = f"{package['name']} {package['version']}"
        got = False
        for text in texts(package):
            by_text.setdefault(text, []).append(label)
            got = True
        if not got:
            missing.append(f"{label}: {package['license']}, {package['repository']}")
    parts = ["Licencias de las bibliotecas incluidas en Eklypse", ""]
    if missing:
        parts += [
            "Estas no traen el texto en su paquete. Eklypse las usa bajo Apache-2.0,",
            "cuyo texto completo aparece más abajo:", "",
        ]
        parts += missing
    for text, users in sorted(by_text.items(), key=lambda item: item[1][0]):
        parts += ["", "=" * 78, *users, "=" * 78, "", text]
    (ROOT / "LICENSES-THIRD-PARTY.txt").write_text(
        "\n".join(parts) + "\n", encoding="utf-8", newline="\n")

    rows = ["| Biblioteca | Versión | Licencia |", "| --- | --- | --- |"]
    for p in found:
        link = p["repository"] or f"https://crates.io/crates/{p['name']}"
        license_ = (p["license"] or "").replace("/", " OR ").replace("  ", " ")
        rows.append(f"| [{p['name']}]({link}) | {p['version']} | {license_} |")
    credits = ROOT / "CREDITS.md"
    page = credits.read_text(encoding="utf-8")
    before, rest = page.split(START, 1)
    after = rest.split(END, 1)[1]
    credits.write_text(
        before + START + "\n\n" + "\n".join(rows) + "\n\n" + END + after,
        encoding="utf-8", newline="\n")
    print(f"{len(found)} bibliotecas, {len(by_text)} textos, {len(missing)} sin archivo")
    print(sorted({p["license"] for p in found}, key=str))


if __name__ == "__main__":
    main()
