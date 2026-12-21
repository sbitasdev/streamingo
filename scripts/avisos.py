"""Genera AVISOS-TERCEROS.txt: la licencia de cada dependencia que va dentro de streamingo.exe.

Las licencias MIT, Apache, BSD, ISC… piden acompañar el programa con su aviso. Lo llama
empaquetar.ps1; también se puede lanzar solo:

    python scripts/avisos.py dist/AVISOS-TERCEROS.txt
"""
import json
import os
import subprocess
import sys

# Archivos de licencia que se buscan en la carpeta de cada crate.
NOMBRES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE", "LICENSE-MIT", "LICENSE-APACHE", "LICENSE-BSD")


# Paquetes que no traen el texto en el crate (está en la raíz de su repositorio).
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
associated documentation files (the "Software"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the
following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial
portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT
LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO
EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
THE USE OR OTHER DEALINGS IN THE SOFTWARE."""
EXTRA = {
    "webview2-com": [("LICENSE (MIT)", "Copyright (c) the webview2-rs authors (https://github.com/wravery/webview2-rs)\n\n" + MIT)],
    "webview2-com-macros": [("LICENSE (MIT)", "Copyright (c) the webview2-rs authors (https://github.com/wravery/webview2-rs)\n\n" + MIT)],
    "webview2-com-sys": [
        ("LICENSE (MIT)", "Copyright (c) the webview2-rs authors (https://github.com/wravery/webview2-rs)\n\n" + MIT),
        ("WebView2LoaderStatic.lib",
         "Incluye el cargador estático del Microsoft Edge WebView2 SDK, Copyright (C) Microsoft Corporation,\n"
         "redistribuible según la licencia del SDK: https://www.nuget.org/packages/Microsoft.Web.WebView2"),
    ],
}


def dependencias():
    """Los paquetes que se compilan para Windows (sin los de desarrollo), sin Streamingo."""
    salida = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", "x86_64-pc-windows-msvc"],
        check=True, capture_output=True, text=True, encoding="utf-8",
    ).stdout
    meta = json.loads(salida)
    por_id = {p["id"]: p for p in meta["packages"]}
    nodos = {n["id"]: n for n in meta["resolve"]["nodes"]}
    raiz = meta["resolve"]["root"]
    vistos, pendientes = set(), [raiz]
    while pendientes:
        i = pendientes.pop()
        for d in nodos[i]["deps"]:
            # Solo las normales y de compilación (build.rs); las de tests no van en el exe.
            if any(k["kind"] in (None, "build") for k in d["dep_kinds"]) and d["pkg"] not in vistos:
                vistos.add(d["pkg"])
                pendientes.append(d["pkg"])
    return sorted((por_id[i] for i in vistos), key=lambda p: (p["name"], p["version"]))


def textos(paquete):
    carpeta = os.path.dirname(paquete["manifest_path"])
    archivos = []
    for f in sorted(os.listdir(carpeta)):
        base = f.upper().split(".")[0]
        if any(base == n or base.startswith(n + "-") or base.startswith(n + "_") for n in NOMBRES):
            ruta = os.path.join(carpeta, f)
            if os.path.isfile(ruta):
                with open(ruta, encoding="utf-8", errors="replace") as h:
                    archivos.append((f, h.read().strip()))
    if paquete.get("license_file"):
        ruta = os.path.join(carpeta, paquete["license_file"])
        if os.path.isfile(ruta) and all(f != os.path.basename(ruta) for f, _ in archivos):
            with open(ruta, encoding="utf-8", errors="replace") as h:
                archivos.append((os.path.basename(ruta), h.read().strip()))
    return archivos


def main():
    destino = sys.argv[1] if len(sys.argv) > 1 else "AVISOS-TERCEROS.txt"
    deps = dependencias()
    sin_texto = []
    partes = [
        "Streamingo usa estas bibliotecas de terceros. Cada una conserva su licencia, que se reproduce\n"
        f"a continuación ({len(deps)} paquetes).\n",
    ]
    for p in deps:
        cab = f"{p['name']} {p['version']} — {p.get('license') or 'licencia en su archivo'}"
        if p.get("repository"):
            cab += f"\n{p['repository']}"
        cuerpo = textos(p) or EXTRA.get(p["name"], [])
        if not cuerpo:
            sin_texto.append(p["name"])
        partes.append("=" * 78 + "\n" + cab + "\n" + "=" * 78)
        for nombre, texto in cuerpo:
            partes.append(f"--- {nombre} ---\n{texto}\n")
        if not cuerpo:
            partes.append(f"(El paquete no trae el texto; su licencia es {p.get('license')}.)\n")
    with open(destino, "w", encoding="utf-8", newline="\r\n") as h:
        h.write("\n".join(partes))
    print(f"{destino}: {len(deps)} paquetes")
    if sin_texto:
        print("sin archivo de licencia propio:", ", ".join(sin_texto))


if __name__ == "__main__":
    main()
