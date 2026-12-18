#!/usr/bin/env python3
"""Blendhub milestone 1: checks the assumptions the app depends on, against real Blender builds.

    python3 run.py /path/to/blender-folder [/path/to/another ...]

Every instance lives in a temporary folder. Normal Blender settings are never read or written.
A build given as "python:/path/to/venv/bin/python" uses the bpy package through blender_shim.py.
"""
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ID = "blendhub_demo"

INIT = '''import bpy
CODE = "{v}"
{extra}
class Prefs(bpy.types.AddonPreferences):
    bl_idname = __package__ or __name__
    level: bpy.props.IntProperty(default=1)
def register(): bpy.utils.register_class(Prefs)
def unregister(): bpy.utils.unregister_class(Prefs)
'''


def manifest(v, low="4.2.0", wheels=""):
    return f'''schema_version = "1.0.0"
id = "{ID}"
version = "{v}"
name = "Blendhub Demo"
tagline = "Test add-on for Blendhub"
maintainer = "Blendhub"
type = "add-on"
blender_version_min = "{low}"
license = ["SPDX:GPL-3.0-or-later"]
{wheels}
'''


def zipped(path, files):
    with zipfile.ZipFile(path, "w") as z:
        for name, data in files.items():
            z.writestr(name, data)
    return path


def make_packages(d):
    wheel = d / "blendhub_dep-1.0-py3-none-any.whl"
    zipped(wheel, {
        "blendhub_dep.py": "VALUE = 'from wheel'\n",
        "blendhub_dep-1.0.dist-info/METADATA": "Metadata-Version: 2.1\nName: blendhub_dep\nVersion: 1.0\n",
        "blendhub_dep-1.0.dist-info/WHEEL": "Wheel-Version: 1.0\nGenerator: x\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
        "blendhub_dep-1.0.dist-info/RECORD": "",
    })
    p = {}
    for v in ("1.0.0", "1.1.0"):
        p[v] = zipped(d / f"demo-{v}.zip", {"blender_manifest.toml": manifest(v), "__init__.py": INIT.format(v=v, extra="")})
    p["future"] = zipped(d / "demo-9.zip", {"blender_manifest.toml": manifest("9.0.0", "99.0.0"), "__init__.py": INIT.format(v="9.0.0", extra="")})
    p["broken"] = d / "broken.zip"
    p["broken"].write_bytes(b"not a zip")
    p["wheel"] = zipped(d / "demo-w.zip", {
        "blender_manifest.toml": manifest("1.2.0", wheels=f'wheels = ["./wheels/{wheel.name}"]'),
        "__init__.py": INIT.format(v="1.2.0", extra=""), f"wheels/{wheel.name}": wheel.read_bytes()})
    for v in ("1, 0, 0", "1, 1, 0"):
        n = v.replace(", ", ".")
        info = f'bl_info = {{"name": "Legacy Demo", "version": ({v}), "blender": (3, 0, 0), "category": "Development"}}'
        p["legacy" + n] = zipped(d / f"legacy-{n}.zip", {"blendhub_legacy/__init__.py": info + "\n" + INIT.format(v=n, extra="")})
    return p


class Build:
    def __init__(self, spec):
        if spec.startswith("python:"):
            python = Path(spec[7:]).absolute()
            self.cmd, self.root = [str(python), str(HERE / "blender_shim.py")], next(python.parent.parent.glob("lib/python*/site-packages/bpy"))
        else:
            exe = Path(spec).expanduser().resolve()
            if exe.is_dir():  # the unpacked folder was given
                exe = exe / "blender"
            if not (exe.is_file() and os.access(exe, os.X_OK)):
                sys.exit(f"No Blender program found at {exe}")
            self.cmd, self.root = [str(exe)], exe.parent

    def env(self, inst):
        e = {k: v for k, v in os.environ.items() if not k.startswith("BLENDER_")}
        e.update(BLENDER_USER_RESOURCES=str(inst))
        return e

    def ext(self, inst, *args):
        return subprocess.run([*self.cmd, "--background", "--command", "extension", *map(str, args)], env=self.env(inst), capture_output=True, text=True, timeout=180)

    def args(self, *steps):
        return [*self.cmd, "--background", "--python", str(HERE / "inside.py"), "--", *map(str, steps)]

    def do(self, inst, *steps):
        r = subprocess.run(self.args(*steps), env=self.env(inst), capture_output=True, text=True, timeout=180)
        m = re.search(r"^RESULT (.*)$", r.stdout, re.M)
        if not m:
            raise RuntimeError(r.stdout[-800:] + r.stderr[-1500:])
        return json.loads(m[1])


def digest(root):
    """Fingerprint of a build. Skips __pycache__, which Blender itself fills while running."""
    h = hashlib.sha256()
    for f in sorted(root.rglob("*")):
        if f.is_file() and "__pycache__" not in f.parts:
            s = f.stat()
            h.update(f"{f.relative_to(root)} {s.st_size} {s.st_mtime_ns}".encode())
    return h.hexdigest()


def unpack(path):
    try:
        import io
        import zstandard
        return zstandard.ZstdDecompressor().stream_reader(io.BytesIO(path.read_bytes()), read_across_frames=True).read(64)
    except ImportError:
        return subprocess.run(["zstd", "-dcq", str(path)], capture_output=True).stdout


def can_unpack():
    import importlib.util
    return bool(importlib.util.find_spec("zstandard") or shutil.which("zstd"))


def blend_version(path):
    """Blender version that saved a file, from its header. Needs no Blender."""
    raw = path.read_bytes()
    if raw[:4] == b"\x28\xb5\x2f\xfd" or raw[:4] == b"\x5e\x2a\x4d\x18":
        raw = unpack(path)
    head = raw[:20]
    if m := re.match(rb"BLENDER\d\d-\d\dv(\d\d)(\d\d)", head):
        return f"{int(m[1])}.{int(m[2])}"
    if m := re.match(rb"BLENDER[-_][vV](\d)(\d\d)", head):
        return f"{int(m[1])}.{int(m[2])}"
    return None


def tests(b, tmp, pk, log):
    def inst(n):
        d = tmp / n
        d.mkdir()
        return d

    def local(i, *steps, repo="user_default"):
        return b.do(i, *steps)["addons"].get(f"bl_ext.{repo}.{ID}")

    def install(i, what, repo="user_default"):
        return b.ext(i, "install-file", "--repo", repo, "--enable", pk[what])

    before = digest(b.root)
    home = tmp / "x"
    A, B = inst("a"), inst("b")
    version = b.do(A, "undo=77", "save")["version"]
    log("version", version, None)
    ra, rb = b.do(A), b.do(B)
    log("Two instances on one build keep separate settings", ra["undo"] == 77 and rb["undo"] != 77, f"undo steps {ra['undo']} and {rb['undo']}")
    log("All user folders are inside the instance", all(p.startswith(str(A)) for p in ra["paths"].values()), "")

    r = install(A, "1.0.0")
    a = local(A)
    log("Install from a file works and enables the add-on", r.returncode == 0 and a and a["code"] == "1.0.0", f"exit {r.returncode}, {a}")
    log("The other instance does not get the add-on", local(B) is None, "")
    a = local(A, f"set=bl_ext.user_default.{ID}:42", "save")
    r = install(A, "1.1.0")
    a = local(A)
    log("Add-on preferences survive an update", bool(a) and a["code"] == "1.1.0" and a["level"] == 42, str(a))
    r = install(A, "1.0.0")
    a = local(A)
    log("Rolling back to an older zip works and keeps preferences", bool(a) and a["code"] == "1.0.0" and a["level"] == 42, str(a))

    C = inst("c")
    r = b.ext(C, "repo-add", "--name", "Superhive", "--url", "https://repository.invalid/index.json", "superhive")
    ok = r.returncode == 0
    r = install(C, "1.0.0", "superhive")
    local(C, f"set=bl_ext.superhive.{ID}:42", "save", repo="superhive")
    r2 = install(C, "1.1.0", "superhive")
    a = local(C, repo="superhive")
    log("A file can be installed into a store's own repository, offline", ok and bool(a) and a["code"] == "1.1.0" and a["level"] == 42, f"exit {r.returncode}/{r2.returncode}, {a}")
    install(C, "1.1.0", "user_default")
    d = b.do(C)["addons"]
    log("Same add-on in two repositories counts as two, with separate preferences", len(d) == 2 and d.get(f"bl_ext.user_default.{ID}", {}).get("level") == 1, str(d))

    D = inst("d")
    b.do(D, f"legacy={pk['legacy1.0.0']}", "set=blendhub_legacy:42", "save")
    b.do(D, f"legacy={pk['legacy1.1.0']}", "save")
    a = b.do(D)["addons"].get("blendhub_legacy")
    log("Legacy add-on update keeps preferences", bool(a) and a["code"] == "1.1.0" and a["level"] == 42, str(a))

    E = inst("e")
    r = install(E, "wheel")
    got = b.do(E, "import=blendhub_dep").get("import")
    log("Bundled Python dependencies are set up", got == "from wheel", str(got))

    F = inst("f")
    for what, label in (("future", "too new for this Blender"), ("broken", "damaged zip")):
        r = install(F, what)
        msg = (r.stdout + r.stderr).strip().splitlines()
        log(f"Exit code of a failed install ({label})", None, f"exit {r.returncode}: {msg[-1] if msg else ''}")
        log(f"Failed install leaves no add-on ({label})", local(F) is None, "")

    G = inst("g")
    b.do(G, "save")
    ready, go = tmp / "ready", tmp / "go"
    for f in (ready, go):
        f.unlink(missing_ok=True)
    p = subprocess.Popen(b.args(f"wait={ready}:{go}", "undo=55", "save"), env=b.env(G), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    t = time.time()
    while not ready.exists() and time.time() - t < 60:
        time.sleep(0.1)
    install(G, "1.0.0")
    during = local(G)
    go.touch()
    p.wait(60)
    after = local(G)
    files = (G / "extensions/user_default" / ID / "__init__.py").exists()
    log("Installing into a running instance is unsafe (add-on lost when it saves)", bool(during) and after is None, f"before close {during}, after close {after}, files still on disk: {files}")

    f = tmp / "plain.blend"
    z = tmp / "packed.blend"
    b.do(B, f"blend={f}", f"blend={z}:zstd")
    want = ".".join(version.split()[0].split(".")[:2])
    got = [blend_version(f), blend_version(z) if can_unpack() else "skipped"]
    log("Saved Blender version can be read from a .blend file", got[0] == want and got[1] in (want, "skipped"), str(got))
    log("The build folder is never changed, apart from Python caches", digest(b.root) == before, "")
    return A, version


def main():
    specs = sys.argv[1:]
    if not specs:
        sys.exit(__doc__)
    report, bad = [], 0
    with tempfile.TemporaryDirectory(prefix="blendhub-m1-") as t:
        t = Path(t)
        (t / "pk").mkdir()
        pk = make_packages(t / "pk")
        done = []
        for n, s in enumerate(specs):
            b = Build(s)
            rows = []
            (t / str(n)).mkdir()

            def log(name, ok, detail):
                nonlocal bad
                if name == "version":
                    print(f"\n== Blender {ok}", flush=True)
                    return
                rows.append((name, None if ok is None else bool(ok), detail))
                bad += ok is not None and not ok
                print(("NOTE  " if ok is None else "PASS  " if ok else "FAIL  ") + name + (f"  [{detail}]" if detail else ""), flush=True)

            try:
                A, version = tests(b, t / str(n), pk, log)
                done.append((b, A, version))
            except Exception as ex:
                version = s
                log("Tests stopped early, Blender crashed or gave no result", False, str(ex).strip()[-300:] or type(ex).__name__)
            report.append({"version": version, "results": rows})
        print("\n== Moving an instance between versions", flush=True)
        for b1, A, v1 in done:
            for b2, _, v2 in done:
                if b1 is b2:
                    continue
                copy = t / "copy"
                shutil.copytree(A, copy)
                try:
                    r = b2.do(copy)
                    a = r["addons"].get(f"bl_ext.user_default.{ID}")
                    text = f"undo steps {r['undo']}, add-on {a}"
                    ok = r["undo"] == 77 and bool(a) and a["level"] == 42
                except Exception as ex:
                    ok, text = False, str(ex)[-200:]
                shutil.rmtree(copy)
                print(f"{'kept ' if ok else 'LOST '} {v1} -> {v2}  [{text}]", flush=True)
                report.append({"move": [v1, v2], "kept": ok, "detail": text})
    print(f"\n{bad} check(s) did not match what the plan assumes")
    (HERE / "results-latest.json").write_text(json.dumps(report, indent=1))


main()
