from __future__ import annotations

import sys
import json
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))

from desknest.models import AppState
from desknest.store import AppStore
from desknest.vault import DestinationConflict, VaultService


class VaultServiceTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.store = AppStore(self.root / "data")
        self.vault = VaultService(self.store)
        self.category_id = self.store.state.categories[0].id

    def tearDown(self) -> None:
        self.temp.cleanup()

    def make_source(self, name: str, text: str = "hello") -> Path:
        path = self.root / name
        path.write_text(text, encoding="utf-8")
        return path

    def test_defaults_and_round_trip(self) -> None:
        self.assertEqual([category.name for category in self.store.state.categories], ["常用", "工具", "游戏", "文件"])
        loaded = AppState.from_dict(self.store.state.to_dict())
        self.assertEqual(len(loaded.categories), 4)
        self.assertEqual(loaded.window.width, 860)

    def test_import_moves_source_and_persists(self) -> None:
        source = self.make_source("demo.txt")
        result = self.vault.import_paths([source], self.category_id)
        self.assertFalse(result.failed)
        self.assertEqual(len(result.imported), 1)
        self.assertFalse(source.exists())
        item = result.imported[0]
        self.assertTrue(self.vault.item_path(item).exists())
        reloaded = AppStore(self.root / "data")
        self.assertEqual(len(reloaded.state.items), 1)
        self.assertEqual(reloaded.state.items[0].display_name, "demo.txt")

    def test_copy_import_keeps_source_and_marks_copy(self) -> None:
        source = self.make_source("copy-me.txt")
        result = self.vault.import_paths([source], self.category_id, copy_only=True)
        self.assertFalse(result.failed)
        item = result.imported[0]
        self.assertTrue(source.exists())
        self.assertTrue(self.vault.item_path(item).exists())
        self.assertTrue(item.source_retained)

    def test_batch_import_keeps_partial_failures(self) -> None:
        source = self.make_source("ok.txt")
        missing = self.root / "missing.txt"
        result = self.vault.import_paths([source, missing], self.category_id)
        self.assertEqual(len(result.imported), 1)
        self.assertEqual(len(result.failed), 1)
        self.assertFalse(source.exists())
        self.assertFalse(missing.exists())

    def test_move_out_renames_on_conflict(self) -> None:
        source = self.make_source("same.txt", "source")
        item = self.vault.import_paths([source], self.category_id).imported[0]
        destination = self.root / "out"
        destination.mkdir()
        (destination / "same.txt").write_text("existing", encoding="utf-8")
        result = self.vault.move_items_to([item.id], destination, rename_on_conflict=True)
        self.assertFalse(result.failed)
        self.assertTrue((destination / "same.txt").exists())
        self.assertTrue((destination / "same (2).txt").exists())
        self.assertFalse(self.store.state.items)

    def test_conflict_without_rename_is_reported(self) -> None:
        source = self.make_source("same.txt")
        item = self.vault.import_paths([source], self.category_id).imported[0]
        destination = self.root / "out"
        destination.mkdir()
        (destination / "same.txt").write_text("existing", encoding="utf-8")
        result = self.vault.move_items_to([item.id], destination)
        self.assertEqual(len(result.failed), 1)
        self.assertTrue(self.vault.item_path(item).exists())

    def test_reorder_and_category_move(self) -> None:
        items = []
        for index in range(3):
            source = self.make_source(f"{index}.txt")
            items.append(self.vault.import_paths([source], self.category_id).imported[0])
        target = self.store.state.categories[1]
        self.vault.reorder_items([items[2].id], target.id, 0)
        self.assertEqual(self.vault.items_for_category(target.id)[0].id, items[2].id)
        self.assertEqual({item.id for item in self.vault.items_for_category(self.category_id)}, {item.id for item in items})
        self.vault.reorder_items([items[0].id, items[1].id], self.category_id, 0)
        all_ids = [item.id for item in self.vault.items_for_category(self.category_id)]
        self.assertEqual(all_ids[:2], [items[0].id, items[1].id])
        self.assertIn(items[2].id, all_ids)

    def test_sort_category_by_name_and_added_time(self) -> None:
        for name in ("charlie.txt", "alpha.txt", "bravo.txt"):
            self.vault.import_paths([self.make_source(name)], self.category_id)
        self.vault.sort_category(self.category_id, "name")
        names = [item.display_name for item in self.vault.items_for_category(self.category_id)]
        self.assertEqual(names, ["alpha.txt", "bravo.txt", "charlie.txt"])
        self.vault.sort_category(self.category_id, "added")
        added = [item.display_name for item in self.vault.items_for_category(self.category_id)]
        self.assertEqual(len(added), 3)

    def test_favorites_is_all_view_and_new_items_auto_classify(self) -> None:
        tool = self.vault.import_paths([self.make_source("Visual Studio Code.lnk")], self.category_id).imported[0]
        game = self.vault.import_paths([self.make_source("Granblue Fantasy Demo.lnk")], self.category_id).imported[0]
        document = self.vault.import_paths([self.make_source("notes.txt")], self.category_id).imported[0]
        self.assertEqual(tool.category_id, "tools")
        self.assertEqual(game.category_id, "games")
        self.assertEqual(document.category_id, "files")
        self.assertEqual(len(self.vault.items_for_category(self.category_id)), 3)
        self.assertEqual([item.id for item in self.vault.items_for_category("tools")], [tool.id])
        self.assertEqual([item.id for item in self.vault.items_for_category("games")], [game.id])
        self.assertEqual([item.id for item in self.vault.items_for_category("files")], [document.id])

    def test_delete_category_reassigns_items(self) -> None:
        source = self.make_source("demo.txt")
        item = self.vault.import_paths([source], self.category_id).imported[0]
        item.category_id = self.category_id
        self.store.save()
        target = self.store.state.categories[1]
        self.vault.delete_category(self.category_id, target.id)
        self.assertNotIn(self.category_id, {category.id for category in self.store.state.categories})
        self.assertEqual(self.vault.item_for_id(item.id).category_id, target.id)

    def test_finalize_external_move(self) -> None:
        source = self.make_source("drag.txt")
        item = self.vault.import_paths([source], self.category_id).imported[0]
        stored = self.vault.item_path(item)
        moved_to = self.root / "moved.txt"
        stored.replace(moved_to)
        warnings = self.vault.finalize_external_move([item.id])
        self.assertFalse(warnings)
        self.assertIsNone(self.vault.item_for_id(item.id))

    def test_corrupt_primary_recovers_from_backup(self) -> None:
        self.store.state.autostart = True
        self.store.save()
        self.store.state.window.width = 800
        self.store.save()
        self.store.data_file.write_text("{broken", encoding="utf-8")
        recovered = AppStore(self.root / "data")
        self.assertTrue(recovered.state.autostart)
        recovered.reconcile()
        self.assertTrue(json.loads(self.store.data_file.read_text(encoding="utf-8"))["autostart"])

    def test_reconcile_marks_missing_without_deleting_orphans(self) -> None:
        source = self.make_source("lost.txt")
        item = self.vault.import_paths([source], self.category_id).imported[0]
        self.vault.item_path(item).unlink()
        orphan = self.store.vault_dir / "orphan-id"
        orphan.mkdir()
        (orphan / "keep.txt").write_text("keep", encoding="utf-8")
        orphans = self.store.reconcile()
        self.assertTrue(self.vault.item_for_id(item.id).missing)
        self.assertIn("orphan-id", orphans)
        self.assertTrue((orphan / "keep.txt").exists())


if __name__ == "__main__":
    unittest.main()
