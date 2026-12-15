import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).resolve().parents[1] / "scripts/migrate-profiles.py"


class MigrationTest(unittest.TestCase):
    def test_unrelated_json_and_non_action_entries_are_left_alone(self):
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            (folder / "extra.json").write_text("[]")
            profile = folder / "profile.json"
            original = json.dumps({"keys": [None, {"action": "folder"}]})
            profile.write_text(original)
            subprocess.run([sys.executable, str(SCRIPT), directory], check=True, capture_output=True)
            self.assertEqual(profile.read_text(), original)
            self.assertEqual((folder / "extra.json").read_text(), "[]")
            self.assertFalse(list(folder.glob("*.bak")))

    def test_existing_keys_and_nested_keys_keep_settings_and_backup(self):
        old = "com.emilsvaldmanis.codexlimits"
        new = "com.emilsvaldmanis.quotadeck"
        key = {
            "action": {
                "uuid": old + ".account",
                "plugin": old + ".sdPlugin",
                "name": "Codex Limits",
                "icon": f"plugins/{old}.sdPlugin/icons/action.svg",
                "property_inspector": f"plugins/{old}.sdPlugin/propertyInspector/index.html",
                "states": [{"image": f"plugins/{old}.sdPlugin/icons/fallback.svg"}],
            },
            "settings": {"label": old, "codexHome": "/path/to/account"},
            "states": [{"image": "custom.png"}],
        }
        original = json.dumps({"keys": [key, {"action": {"uuid": "folder"}, "children": [key]}]})
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            path = folder / "Default.json"
            path.write_text(original)
            cmd = [sys.executable, str(SCRIPT), directory]
            subprocess.run([*cmd, "--dry-run"], check=True, capture_output=True)
            self.assertEqual(list(folder.iterdir()), [path])
            self.assertEqual(path.read_text(), original)
            for _ in range(2):
                subprocess.run(cmd, check=True, capture_output=True)
            (backup,) = folder.glob("*.bak")
            self.assertEqual(backup.read_text(), original)
            migrated, nested = json.loads(path.read_text())["keys"]
            self.assertEqual(nested["action"]["uuid"], "folder")
            self.assertEqual(nested["children"], [migrated])
            self.assertEqual(migrated["settings"], key["settings"])
            self.assertEqual(migrated["states"], key["states"])
            action = migrated["action"]
            self.assertEqual(action["uuid"], new + ".account")
            self.assertEqual(action["plugin"], new + ".sdPlugin")
            self.assertEqual(action["name"], "QuotaDeck")
            for field in ("icon", "property_inspector"):
                self.assertEqual(action[field], key["action"][field].replace(old, new))
            self.assertEqual(action["states"][0]["image"], f"plugins/{new}.sdPlugin/icons/fallback.svg")


if __name__ == "__main__":
    unittest.main()
