#!/usr/bin/env python3
"""Move existing OpenDeck keys to QuotaDeck while OpenDeck is closed."""

import argparse
import json
import os
import stat
import tempfile
from pathlib import Path

OLD_PLUGIN = "com.emilsvaldmanis.codexlimits"
NEW_PLUGIN = "com.emilsvaldmanis.quotadeck"
OLD_ASSETS = f"plugins/{OLD_PLUGIN}.sdPlugin/"
NEW_ASSETS = f"plugins/{NEW_PLUGIN}.sdPlugin/"


def migrate_asset(obj, field):
    value = obj.get(field)
    if isinstance(value, str) and value.startswith(OLD_ASSETS):
        obj[field] = NEW_ASSETS + value[len(OLD_ASSETS):]


def migrate_keys(keys):
    count = 0
    for key in keys:
        if not isinstance(key, dict):
            continue
        action = key.get("action")
        if isinstance(action, dict) and action.get("uuid") == OLD_PLUGIN + ".account":
            action.update(
                uuid=NEW_PLUGIN + ".account",
                plugin=NEW_PLUGIN + ".sdPlugin",
                name="QuotaDeck",
                tooltip="Choose a coding assistant and track its remaining quota",
            )
            migrate_asset(action, "icon")
            migrate_asset(action, "property_inspector")
            for obj in (key, action):
                for state in obj.get("states") or []:
                    if isinstance(state, dict):
                        migrate_asset(state, "image")
                        migrate_asset(state, "image_override")
            count += 1
        count += migrate_keys(key.get("children") or [])
    return count


def migrate_file(path, dry_run):
    original = path.read_bytes()
    profile = json.loads(original)
    if not isinstance(profile, dict):
        return
    count = migrate_keys(profile.get("keys") or [])
    if not count:
        return
    if dry_run:
        print(f"{path}: {count} key(s) to migrate")
        return

    # A distinct backup for each run allows individual profiles to be restored.
    with tempfile.NamedTemporaryFile(
        dir=path.parent, prefix=path.name + ".", suffix=".bak", delete=False
    ) as backup:
        backup.write(original)
    with tempfile.NamedTemporaryFile(
        dir=path.parent, mode="w", encoding="utf-8", delete=False
    ) as output:
        staged = Path(output.name)
        try:
            json.dump(profile, output, ensure_ascii=False, indent=2)
            output.write("\n")
            output.flush()
            os.fchmod(output.fileno(), stat.S_IMODE(path.stat().st_mode))
            os.replace(staged, path)
        finally:
            staged.unlink(missing_ok=True)
    print(f"{path}: migrated {count} key(s). Backup: {backup.name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    config = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    parser.add_argument("profiles", type=Path, nargs="?", default=config / "opendeck/profiles")
    parser.add_argument("--dry-run", action="store_true", help="list affected profiles")
    args = parser.parse_args()
    if not args.profiles.is_dir():
        parser.exit(1, f"Profile directory not found: {args.profiles}\n")
    for path in sorted(args.profiles.rglob("*.json")):
        migrate_file(path, args.dry_run)


if __name__ == "__main__":
    main()
