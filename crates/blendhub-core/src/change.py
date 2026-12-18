"""Runs inside Blender and installs, updates or removes add-ons and themes.

Blender starts this with `-- JOBS RESULT`, two file names. JOBS is a list of
  {"do": "install", "repo": ..., "id": ..., "file": ..., "new": true}
  {"do": "remove", "repo": ..., "id": ..., "path": ...}
The repository "legacy" stands for add-ons without a manifest. RESULT gets one entry for each job:
  {"error": text or null, "enabled": true, false or null}
Whether files really changed is checked by Blendhub, because Blender reports success too often.
"""
import json
import os
import shutil
import sys
import traceback

import addon_utils
import bpy

OFFICIAL = "https://extensions.blender.org/api/v1/extensions/"
prefs = bpy.context.preferences


def listed(module):
    return module in prefs.addons


def repository(name, title=None):
    repos = prefs.extensions.repos
    for repo in repos:
        if repo.module == name:
            repo.enabled = True
            return repo
    # The user removed it, or the settings come from an older Blender.
    # Others are set up without their address: Blendhub keeps them up to date, and Blender has no token.
    title, url = ("extensions.blender.org", OFFICIAL) if name == "blender_org" else (title or name, "")
    return repos.new(name=title, module=name, remote_url=url)


def drop_cache(path):
    # Python may keep running the old version from its cache.
    shutil.rmtree(os.path.join(path, "__pycache__"), ignore_errors=True)


def install_extension(job):
    repository(job["repo"], job.get("title"))
    # An update gives the add-on back the state it had, on or off.
    bpy.ops.extensions.package_install_files(
        filepath=job["file"], repo=job["repo"], enable_on_install=job["new"])


def install_legacy(job):
    was_on = listed(job["id"])
    bpy.ops.preferences.addon_install(filepath=job["file"], overwrite=True)
    folder = bpy.utils.user_resource("SCRIPTS", path="addons")
    drop_cache(os.path.join(folder, job["id"]))
    for name in list(sys.modules):
        if name == job["id"] or name.startswith(job["id"] + "."):
            del sys.modules[name]
    if was_on or job["new"]:
        bpy.ops.preferences.addon_enable(module=job["id"])


def remove(job):
    if job["repo"] == "legacy":
        addon_utils.disable(job["id"], default_set=True)
        path = job["path"]
        if os.path.isdir(path):
            shutil.rmtree(path)
        elif os.path.exists(path):
            os.remove(path)
    else:
        repo = repository(job["repo"])
        bpy.ops.extensions.package_uninstall(repo_directory=repo.directory, pkg_id=job["id"])


def run(job):
    error = None
    legacy = job["repo"] == "legacy"
    module = job["id"] if legacy else "bl_ext.{:s}.{:s}".format(job["repo"], job["id"])
    was_on = listed(module)
    try:
        if job["do"] == "remove":
            remove(job)
        elif legacy:
            install_legacy(job)
        else:
            install_extension(job)
    except Exception as ex:
        traceback.print_exc()
        error = str(ex).strip() or type(ex).__name__
    if job["do"] == "remove":
        return {"error": error, "enabled": None}
    is_addon = job.get("addon", True)
    if is_addon and (was_on or job["new"]) and not listed(module):
        # Some add-ons only start when Blender has a window. Keep it on, so that it starts then.
        prefs.addons.new().module = module
    enabled = addon_utils.check(module)[1] if is_addon and listed(module) else None
    return {"error": error, "enabled": enabled}


jobs_path, result_path = sys.argv[sys.argv.index("--") + 1:][:2]
with open(jobs_path, encoding="utf-8") as file:
    jobs = json.load(file)
results = [run(job) for job in jobs]
bpy.ops.wm.save_userpref()
with open(result_path + ".part", "w", encoding="utf-8") as file:
    json.dump(results, file)
os.replace(result_path + ".part", result_path)
