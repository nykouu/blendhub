# Milestone 1: testing the risky parts

Run it against an installed Blender:

    python3 run.py /path/to/blender-folder [/path/to/another ...]

Every instance is created in a temporary folder. Normal Blender settings are not touched.
Each run saves its details in `results-latest.json`.
Reading compressed `.blend` files needs the `zstandard` Python package or the `zstd` command.

## Results, 17 December 2026

Tested with 5.3.1, 5.2.6 LTS and 4.5.18 LTS, using Blender's official Python packages from PyPI
through `blender_shim.py`. Details are in `results.json`.

The normal Blender 5.3.1 program was also tested. It passed everything except the legacy update and the
unchanged build folder. Both came from Python's cache files, and the tests now handle them.

| Assumption | Result |
| --- | --- |
| Instances sharing a build keep separate settings and add-ons | Holds |
| The build folder is never changed | Holds, apart from Python's `__pycache__` folders |
| Add-on preferences survive an update and a rollback | Holds |
| Same for legacy add-ons (update only) | Holds |
| A file can be installed into a store's repository without a connection | Holds |
| Bundled Python dependencies are set up | Holds |
| An instance copied to a newer or older version keeps its settings | Holds, all six directions |
| The saved version can be read from a `.blend` file, compressed or not | Holds |

## What the app has to do because of this

- **Never trust the exit code.** Blender returns 0 even when an install fails. Read the add-on back instead.
- **Never install while the instance runs.** Blender overwrites the preferences when it saves.
  The add-on files stay on disk, but the add-on is turned off.
- **Keep one repository per add-on.** The same add-on in two repositories becomes two add-ons with separate preferences.
- **Clear `__pycache__` after updating a legacy add-on.** Python can keep running the old version from its cache
  when both files have the same size and were written in the same second. Extensions are not affected,
  because Blender replaces their whole folder.
- **Skip `__pycache__` when checking a build for damage.** Blender writes there while it runs.

## Not tested yet

- Blender 4.2. Its settings folder works, but its Python package crashes when loading saved preferences.
- A Superhive repository and token outside Blender. This needs a real account.
- Anything involving graphics drivers, or add-ons that download or compile extra software.
