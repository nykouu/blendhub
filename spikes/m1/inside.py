"""Runs inside Blender. Does the steps named after `--` in order and prints one JSON line."""
import json
import os
import shutil
import sys
import time

import bpy

prefs = bpy.context.preferences
out = {}


def addon(module):
    return prefs.addons.get(module)


for step in sys.argv[sys.argv.index("--") + 1:]:
    name, _, arg = step.partition("=")
    if name == "undo":
        prefs.edit.undo_steps = int(arg)
    elif name == "set":  # module:value
        module, value = arg.rsplit(":", 1)
        addon(module).preferences.level = int(value)
    elif name == "save":
        bpy.ops.wm.save_userpref()
    elif name == "legacy":  # zip of an add-on without a manifest
        bpy.ops.preferences.addon_install(filepath=arg, overwrite=True)
        # Python may keep running the old version from its cache, so the cache has to go.
        shutil.rmtree(os.path.join(bpy.utils.user_resource("SCRIPTS"), "addons", "blendhub_legacy", "__pycache__"), ignore_errors=True)
        bpy.ops.preferences.addon_enable(module="blendhub_legacy")
    elif name == "wait":  # ready:go, stays open until the second file exists
        ready, go = arg.split(":")
        open(ready, "w").close()
        while not os.path.exists(go):
            time.sleep(0.1)
    elif name == "blend":
        path, _, packed = arg.partition(":")
        bpy.ops.wm.save_as_mainfile(filepath=path, compress=packed == "zstd")
    elif name == "import":
        try:
            out["import"] = __import__(arg).VALUE
        except ImportError as ex:
            out["import"] = str(ex)

out["version"] = bpy.app.version_string
out["undo"] = prefs.edit.undo_steps
out["paths"] = {k: bpy.utils.user_resource(k) for k in ("CONFIG", "SCRIPTS", "EXTENSIONS", "DATAFILES")}
out["addons"] = {}
for a in prefs.addons:
    if "blendhub" in a.module:
        mod = sys.modules.get(a.module)
        out["addons"][a.module] = {
            "level": getattr(a.preferences, "level", None),
            "code": getattr(mod, "CODE", None),
        }
print("RESULT " + json.dumps(out), flush=True)
