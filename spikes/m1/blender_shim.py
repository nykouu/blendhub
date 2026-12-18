"""Makes the bpy package from PyPI answer like the `blender` command.

Usage: python blender_shim.py [--background] [--command NAME ARGS...] [--python FILE] [-- ARGS...]
The package starts with factory settings, the program loads saved ones, so this loads them first.
"""
import os
import runpy
import sys

args = sys.argv[1:]
import bpy  # noqa: E402

config = bpy.utils.user_resource('CONFIG')
if os.path.exists(os.path.join(config, "userpref.blend")):
    bpy.ops.wm.read_userpref()

code = 0
if "--command" in args:
    rest = args[args.index("--command") + 1:]
    assert rest[0] == "extension"
    import bl_pkg
    try:
        code = bl_pkg.cli_extension(rest[1:])
    except SystemExit as ex:
        code = ex.code or 0
elif "--python" in args:
    sys.argv = ["blender"] + args
    try:
        runpy.run_path(args[args.index("--python") + 1], run_name="__main__")
    except SystemExit as ex:
        code = ex.code or 0
    except Exception:
        import traceback
        traceback.print_exc()
        code = 1
sys.stdout.flush()
sys.stderr.flush()
os._exit(code)
