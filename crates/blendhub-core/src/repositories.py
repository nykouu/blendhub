"""Runs inside Blender and writes its repositories to the file named after `--`. Tokens stay inside."""
import json
import sys

import bpy

answer = sys.argv[sys.argv.index("--") + 1]
repos = [
    {
        "module": r.module,
        "name": r.name,
        "url": r.remote_url if r.use_remote_url else "",
        "token": bool(r.use_access_token),
    }
    for r in bpy.context.preferences.extensions.repos
    if not getattr(r, "source", "USER") == "SYSTEM"
]
with open(answer, "w", encoding="utf-8") as file:
    json.dump(repos, file)
