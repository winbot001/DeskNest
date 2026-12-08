from __future__ import annotations

import sys
import json
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))

from desknest.models import VIRTUAL_CATEGORY_IDS, AppState, SCHEMA_VERSION
from desknest.store import AppStore
from desknest.vault import DestinationConflict, VaultService


class VaultServiceTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.store = AppStore(self.root / "data")
        self.vault = VaultService(self.store)
        self.category_id = next(
            category.id
            for category in self.store.state.categories
            if category.id not in VIRTUAL_CATEGORY_IDS
        )

    def other_category_id(self) -> str:
        return next(
            category.id
            for category in self.store.state.categories
            if category.id not in VIRTUAL_CATEGORY_IDS and category.id != self.category_id
        )

    def tearDown(self) -> None:
        self.temp.cleanup()

    def make_source(self, name: str, text: str = "hello") -> Path:
        path = self.root / name
        path.write_text(text, encoding="utf-8")
        return path

    def test_defaults_and_round_trip(self) -> None:
        self.assertEqual(
            [category.name for category in self.store.state.categories],
            ["常用", "软件", "AI", "工具", "游戏", "文件"],
        )
        self.assertEqual(self.store.state.favorites_limit, 12)
        loaded = AppState.from_dict(self.store.state.to_dict())
        self.assertEqual(len(loaded.categories), 6)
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
        target = self.other_category_id()
        self.vault.reorder_items([items[2].id], target, 0)
        self.assertEqual(self.vault.items_for_category(target)[0].id, items[2].id)
        self.assertEqual(
            {item.id for item in self.vault.items_for_category(self.category_id)},
            {items[0].id, items[1].id},
        )
        self.vault.reorder_items([items[0].id, items[1].id], self.category_id, 0)
        all_ids = [item.id for item in self.vault.items_for_category(self.category_id)]
        self.assertEqual(all_ids[:2], [items[0].id, items[1].id])
        self.assertEqual(items[2].category_id, target)

    def test_sort_category_by_name_and_added_time(self) -> None:
        for name in ("charlie.txt", "alpha.txt", "bravo.txt"):
            self.vault.import_paths([self.make_source(name)], self.category_id)
        self.vault.sort_category(self.category_id, "name")
        names = [item.display_name for item in self.vault.items_for_category(self.category_id)]
        self.assertEqual(names, ["alpha.txt", "bravo.txt", "charlie.txt"])
        self.vault.sort_category(self.category_id, "added")
        added = [item.display_name for item in self.vault.items_for_category(self.category_id)]
        self.assertEqual(len(added), 3)

    def test_favorites_imports_auto_classify_into_real_categories(self) -> None:
        tool = self.vault.import_paths([self.make_source("Visual Studio Code.lnk")], "favorites").imported[0]
        game = self.vault.import_paths([self.make_source("Granblue Fantasy Demo.lnk")], "favorites").imported[0]
        document = self.vault.import_paths([self.make_source("notes.txt")], "favorites").imported[0]
        app = self.vault.import_paths([self.make_source("Everything.exe")], "favorites").imported[0]
        installer = self.vault.import_paths([self.make_source("WeChat-Setup.msi")], "favorites").imported[0]
        self.assertEqual(tool.category_id, "tools")
        self.assertEqual(game.category_id, "games")
        self.assertEqual(document.category_id, "files")
        self.assertEqual(app.category_id, "software")
        self.assertEqual(installer.category_id, "software")
        for item in (tool, game, document, app, installer):
            self.assertNotIn(item.category_id, VIRTUAL_CATEGORY_IDS)
        self.assertEqual(self.vault.items_for_category("favorites"), [])
        self.assertEqual([item.id for item in self.vault.items_for_category("tools")], [tool.id])
        self.assertEqual([item.id for item in self.vault.items_for_category("games")], [game.id])
        self.assertEqual([item.id for item in self.vault.items_for_category("files")], [document.id])
        self.assertEqual(
            [item.id for item in self.vault.items_for_category("software")],
            [app.id, installer.id],
        )

    def test_favorites_rank_by_launch_count_and_respect_limit(self) -> None:
        items = [
            self.vault.import_paths([self.make_source(f"app-{index}.txt")], self.category_id).imported[0]
            for index in range(4)
        ]
        self.vault.record_launch(items[2].id)
        self.vault.record_launch(items[2].id)
        self.vault.record_launch(items[0].id)
        self.assertEqual(items[2].launch_count, 2)
        self.assertTrue(items[2].last_launched)
        self.assertEqual(
            [item.id for item in self.vault.items_for_category("favorites")],
            [items[2].id, items[0].id],
        )
        for item in items:
            self.vault.record_launch(item.id)
        self.store.state.favorites_limit = 3
        self.store.save()
        self.assertEqual(
            [item.id for item in self.vault.items_for_category("favorites")],
            [items[2].id, items[0].id, items[1].id],
        )
        reloaded = AppStore(self.root / "data")
        self.assertEqual(reloaded.state.favorites_limit, 3)
        self.assertEqual(
            next(item for item in reloaded.state.items if item.id == items[2].id).launch_count,
            3,
        )

    def test_pinned_items_sit_above_frequency_ranking(self) -> None:
        items = [
            self.vault.import_paths([self.make_source(f"pin-{index}.txt")], self.category_id).imported[0]
            for index in range(4)
        ]
        self.vault.record_launch(items[0].id)
        self.vault.move_items_to_category([items[3].id], "favorites")
        self.vault.move_items_to_category([items[2].id], "favorites")
        self.assertTrue(items[3].pinned)
        self.assertEqual(items[3].favorite_order, 0)
        self.assertEqual(items[2].favorite_order, 1)
        self.assertEqual(
            [item.id for item in self.vault.items_for_category("favorites")],
            [items[3].id, items[2].id, items[0].id],
        )
        self.assertEqual(items[2].category_id, self.category_id)
        # Pinned items can be reordered manually.
        self.vault.reorder_items([items[2].id], "favorites", 0)
        self.assertEqual(
            [item.id for item in self.vault.items_for_category("favorites")],
            [items[2].id, items[3].id, items[0].id],
        )
        self.store.state.favorites_limit = 3
        self.store.save()
        self.assertEqual(len(self.vault.items_for_category("favorites")), 3)
        # Moving a pinned icon into a real category unpins it.
        self.vault.move_items_to_category([items[2].id], "tools")
        self.assertFalse(items[2].pinned)
        self.assertEqual(
            [item.id for item in self.vault.items_for_category("favorites")],
            [items[3].id, items[0].id],
        )
        reloaded = AppStore(self.root / "data")
        pinned = next(item for item in reloaded.state.items if item.id == items[3].id)
        self.assertTrue(pinned.pinned)
        self.assertEqual(pinned.favorite_order, 0)

    def test_unpin_keeps_usage_history(self) -> None:
        item = self.vault.import_paths([self.make_source("keep.txt")], self.category_id).imported[0]
        self.vault.record_launch(item.id)
        self.vault.move_items_to_category([item.id], "favorites")
        self.vault.unpin_items([item.id])
        self.assertFalse(item.pinned)
        self.assertEqual(item.launch_count, 1)
        self.assertEqual(
            [entry.id for entry in self.vault.items_for_category("favorites")],
            [item.id],
        )

    def test_virtual_categories_cannot_be_deleted_or_targeted(self) -> None:
        from desknest.vault import VaultError

        with self.assertRaises(VaultError):
            self.vault.delete_category("favorites", self.category_id)
        self.vault.move_items_to_category([], "favorites")

    def test_game_hint_wins_over_program_extension(self) -> None:
        launcher = self.vault.import_paths([self.make_source("Steam.exe")], "favorites").imported[0]
        self.assertEqual(launcher.category_id, "games")

    def test_schema_upgrade_seeds_software_without_resurrecting_others(self) -> None:
        state = self.store.state
        state.schema_version = 1
        state.categories = [category for category in state.categories if category.id != "software"]
        state.categories = [category for category in state.categories if category.id != "files"]
        self.store.save()
        self.vault.seed_new_default_categories()
        ids = [category.id for category in state.categories]
        self.assertIn("software", ids)
        self.assertNotIn("files", ids)
        self.assertEqual(ids.index("software"), 1)
        self.assertEqual(state.schema_version, SCHEMA_VERSION)
        round_tripped = AppState.from_dict(state.to_dict())
        self.assertIn("software", {category.id for category in round_tripped.categories})

    def test_old_profile_migrates_away_from_all_view(self) -> None:
        raw = self.store.state.to_dict()
        raw["schema_version"] = 5
        raw["categories"].insert(1, {"id": "all", "name": "全部", "color": "#64D2FF", "order": 1})
        raw["items"] = [{
            "id": "legacy-all-item", "display_name": "legacy.txt",
            "vault_relative_path": "vault/legacy.txt", "category_id": "all",
            "order": 0, "all_order": 0, "kind": "file", "original_path": "",
            "source_root": "other",
        }]
        migrated = AppState.from_dict(raw)
        ids = [category.id for category in migrated.categories]
        self.assertNotIn("all", ids)
        self.assertEqual(migrated.items[0].category_id, "software")
        self.assertEqual([category.order for category in migrated.categories], list(range(len(ids))))
        self.assertNotIn("all", VIRTUAL_CATEGORY_IDS)

        # Upgrading a schema-2 profile must not resurrect the retired view.
        state = self.store.state
        state.schema_version = 1
        state.categories = [category for category in state.categories if category.id not in {"software", "ai"}]
        self.store.save()
        added = self.vault.seed_new_default_categories()
        self.assertEqual(added, ["software", "ai"])
        self.assertNotIn("all", [category.id for category in state.categories])
        self.assertEqual(state.schema_version, SCHEMA_VERSION)
        self.assertEqual([category.order for category in state.categories], list(range(len(state.categories))))

    def test_schema_four_profile_gains_manual_ai_category(self) -> None:
        state = self.store.state
        state.schema_version = 4
        state.categories = [category for category in state.categories if category.id != "ai"]
        self.store.save()
        added = self.vault.seed_new_default_categories()
        self.assertEqual(added, ["ai"])
        self.assertEqual(
            [(category.id, category.order) for category in state.categories],
            [("favorites", 0), ("software", 1), ("ai", 2),
             ("tools", 3), ("games", 4), ("files", 5)],
        )
        self.assertEqual(state.schema_version, SCHEMA_VERSION)

    def test_category_reorder_moves_to_requested_final_index(self) -> None:
        categories = sorted(self.store.state.categories, key=lambda category: category.order)
        ai = next(category for category in categories if category.id == "ai")
        self.assertTrue(self.vault.reorder_category(ai.id, 0))
        reordered = sorted(self.store.state.categories, key=lambda category: category.order)
        self.assertEqual(reordered[0].id, "ai")
        self.assertEqual([category.order for category in reordered], list(range(len(reordered))))
        reloaded = AppStore(self.root / "data")
        self.assertEqual(
            [category.id for category in sorted(reloaded.state.categories, key=lambda c: c.order)][0],
            "ai",
        )
        self.assertFalse(self.vault.reorder_category(ai.id, 0))

    def test_legacy_items_in_favorites_are_homed_on_load(self) -> None:
        raw = self.store.state.to_dict()
        raw["items"] = [
            {
                "id": "legacy",
                "display_name": "legacy.lnk",
                "vault_relative_path": "vault/legacy/legacy.lnk",
                "category_id": "favorites",
                "order": 0,
                "all_order": 0,
                "kind": "program",
                "original_path": "",
                "source_root": "other",
            }
        ]
        state = AppState.from_dict(raw)
        self.assertEqual(state.items[0].category_id, "software")
        self.assertEqual(state.items[0].launch_count, 0)

    def make_shortcut(self, name: str, target: str) -> Path | None:
        path = self.root / name
        try:
            import pythoncom
            from win32com.client import Dispatch

            pythoncom.CoInitialize()
            try:
                shortcut = Dispatch("WScript.Shell").CreateShortCut(str(path))
                shortcut.TargetPath = target
                shortcut.Save()
            finally:
                pythoncom.CoUninitialize()
        except Exception:
            self.skipTest("WScript.Shell is unavailable")
        return path

    def test_shortcut_target_decides_software_versus_tools(self) -> None:
        program = self.make_shortcut("Photoshop.lnk", r"C:\Program Files\Adobe\Photoshop.exe")
        utility = self.make_shortcut("DiskGenius.lnk", r"C:\Tools\DiskGenius\DiskGenius.exe")
        launcher = self.make_shortcut("Antigravity.lnk", r"C:\Windows\System32\cmd.exe")
        app = self.vault.import_paths([program], "favorites").imported[0]
        tool = self.vault.import_paths([utility], "favorites").imported[0]
        shell = self.vault.import_paths([launcher], "favorites").imported[0]
        self.assertEqual(app.category_id, "software")
        self.assertEqual(tool.category_id, "tools")
        self.assertEqual(shell.category_id, "tools")

    def test_reclassify_moves_only_installed_programs_out_of_tools(self) -> None:
        program = self.make_shortcut("Maya.lnk", r"C:\Program Files\Autodesk\Maya2023\bin\maya.exe")
        utility = self.make_shortcut("HWiNFO.lnk", r"C:\Tools\HWiNFO64\HWiNFO64.exe")
        for path in (program, utility):
            item = self.vault.import_paths([path], "tools").imported[0]
            item.category_id = "tools"
        self.store.state.auto_classify_version = 1
        self.store.save()
        moved = self.vault.reclassify_tools_as_software()
        self.assertEqual(moved, 1)
        names = {item.display_name for item in self.vault.items_for_category("software")}
        self.assertEqual(names, {"Maya"})
        self.assertEqual(
            {item.display_name for item in self.vault.items_for_category("tools")},
            {"HWiNFO"},
        )
        self.assertEqual(self.store.state.auto_classify_version, 2)
        self.assertEqual(self.vault.reclassify_tools_as_software(), 0)

    def test_delete_category_reassigns_items(self) -> None:
        source = self.make_source("demo.txt")
        item = self.vault.import_paths([source], self.category_id).imported[0]
        item.category_id = self.category_id
        self.store.save()
        target = self.other_category_id()
        self.vault.delete_category(self.category_id, target)
        self.assertNotIn(self.category_id, {category.id for category in self.store.state.categories})
        self.assertEqual(self.vault.item_for_id(item.id).category_id, target)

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
