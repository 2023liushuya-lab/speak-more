"""Regression for Finder's complete picture-mode icon-view schema.

The reference is Obsidian 1.13.7's shipped DS_Store and a macOS 27 Finder A/B:
adding only the three RGB reals made the original background/icon layout render.
These tests use the real DSStore codec; native mounts and image decoding are
covered by that actual UDZO/Finder experiment, not emulated here.
"""

import contextlib
import importlib.util
import io
from pathlib import Path
import plistlib
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from ds_store import DSStore


SPEC = importlib.util.spec_from_file_location(
    "macos_dmg_layout", Path(__file__).with_name("macos-dmg-layout.py")
)
layout = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(layout)
RGB = ("backgroundColorRed", "backgroundColorGreen", "backgroundColorBlue")


class FinderPictureSchemaTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="openless-dmg-schema-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.volume = self.root / "volume"
        contents = self.volume / "OpenLess.app/Contents"
        contents.mkdir(parents=True)
        (contents / "Info.plist").write_bytes(
            plistlib.dumps({"CFBundleShortVersionString": "1.2.3"})
        )
        (self.volume / "Applications").symlink_to("/Applications")
        background = self.root / "src-tauri/dmg/background.tiff"
        background.parent.mkdir(parents=True)
        background.write_bytes(b"controlled-background-fixture")
        self.dmg = {
            "windowPosition": {"x": 120, "y": 120},
            "windowSize": {"width": 768, "height": 512},
            "appPosition": {"x": 216, "y": 253},
            "applicationFolderPosition": {"x": 552, "y": 253},
        }
        self.style = {"iconSize": 128, "textSize": 14, "retinaBackground": "dmg/background.tiff"}
        mocks = contextlib.ExitStack()
        self.addCleanup(mocks.close)
        mocks.enter_context(patch.object(layout, "APP_ROOT", self.root))
        mocks.enter_context(patch.object(layout, "settings", return_value=(
            {"productName": "OpenLess", "version": "1.2.3"}, self.dmg, self.style
        )))
        mocks.enter_context(patch.object(layout.Alias, "for_file", return_value=
            SimpleNamespace(to_bytes=lambda: b"controlled-alias-fixture")))
        mocks.enter_context(patch.object(layout.Alias, "from_bytes", return_value=
            SimpleNamespace(target=SimpleNamespace(posix_path="/.background/installer-background.tiff"))))
        mocks.enter_context(patch.object(layout, "mounted", side_effect=
            lambda _image: contextlib.nullcontext(self.volume)))
        mocks.enter_context(patch.object(layout, "verify_retina_background"))

    def verify(self):
        with contextlib.redirect_stdout(io.StringIO()):
            layout.verify_layout(self.root / "fixture.dmg")

    def replace_component(self, key, value, remove=False):
        layout.write_layout(self.volume)
        with DSStore.open(str(self.volume / ".DS_Store"), "r+") as store:
            icon = store["."]["icvp"]
            if remove:
                del icon[key]
            else:
                icon[key] = value
            store["."]["icvp"] = icon

    def test_writer_preserves_version_one_and_complete_rgb_real_values(self):
        layout.write_layout(self.volume)
        with DSStore.open(str(self.volume / ".DS_Store"), "r") as store:
            icon = store["."]["icvp"]
            self.assertEqual(icon["viewOptionsVersion"], 1)
            self.assertEqual(store["."]["icvl"], (b"type", b"icnv"))
            for key in RGB:
                self.assertIs(type(icon[key]), float)
                self.assertEqual(icon[key], 1.0)
        self.verify()

    def test_each_missing_rgb_component_is_rejected(self):
        for key in RGB:
            with self.subTest(key=key):
                self.replace_component(key, None, remove=True)
                with self.assertRaisesRegex(ValueError, "RGB real components"):
                    self.verify()

    def test_non_real_or_non_white_component_is_rejected(self):
        for value in (1, True, "1.0", 0.0):
            with self.subTest(value=value):
                self.replace_component("backgroundColorRed", value)
                with self.assertRaisesRegex(ValueError, "RGB real components"):
                    self.verify()


class BuildDmgAndAssetsTests(unittest.TestCase):
    def test_build_dmg_creates_rw_resizes_applies_layout_converts_and_verifies(self):
        temporary = tempfile.TemporaryDirectory(prefix="speak-more-dmg-build-test-")
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        volume = root / "volume"
        (volume / "Speak More.app/Contents").mkdir(parents=True)
        (volume / "Speak More.app/Contents/Info.plist").write_bytes(
            plistlib.dumps({"CFBundleShortVersionString": "0.1.0-beta.5"})
        )
        (volume / "Applications").symlink_to("/Applications")
        background = root / "src-tauri/dmg/background.tiff"
        background.parent.mkdir(parents=True)
        background.write_bytes(b"controlled-background-fixture")
        output_dmg = root / "out/SpeakMore.dmg"
        output_dmg.parent.mkdir(parents=True)
        output_dmg.write_bytes(b"stale-dmg")

        dmg = {
            "windowPosition": {"x": 120, "y": 120},
            "windowSize": {"width": 768, "height": 512},
            "appPosition": {"x": 216, "y": 206},
            "applicationFolderPosition": {"x": 552, "y": 206},
        }
        style = {"iconSize": 128, "textSize": 14, "retinaBackground": "dmg/background.tiff"}
        seen_commands = []
        created_rw_paths = []
        mounted_volume = root / "mounted-vol"
        mounted_volume.mkdir()

        def fake_run(cmd, **_kwargs):
            seen_commands.append(cmd)
            if cmd[:2] == [layout.HDIUTIL, "create"]:
                rw = Path(cmd[-1])
                created_rw_paths.append(rw)
                rw.write_bytes(b"rw")
                return SimpleNamespace(stdout="", stderr="")
            if cmd[:2] == [layout.HDIUTIL, "resize"] and "-limits" in cmd:
                return SimpleNamespace(stdout="10000\t20000\t999999\n", stderr="")
            if cmd[:2] == [layout.HDIUTIL, "convert"]:
                Path(cmd[-1]).write_bytes(b"udzo")
            return SimpleNamespace(stdout="", stderr="")

        with contextlib.ExitStack() as mocks:
            mocks.enter_context(patch.object(layout, "APP_ROOT", root))
            mocks.enter_context(
                patch.object(
                    layout,
                    "settings",
                    return_value=(
                        {"productName": "Speak More", "version": "0.1.0-beta.5"},
                        dmg,
                        style,
                    ),
                )
            )
            mocks.enter_context(patch.object(layout, "verify_retina_background"))
            write_mock = mocks.enter_context(patch.object(layout, "write_layout"))
            verify_mock = mocks.enter_context(patch.object(layout, "verify_layout"))
            mocks.enter_context(
                patch.object(
                    layout,
                    "mounted",
                    side_effect=lambda _img, writable=False: contextlib.nullcontext(mounted_volume),
                )
            )
            mocks.enter_context(patch.object(layout.subprocess, "run", side_effect=fake_run))

            layout.build_dmg(volume, output_dmg, "Speak More")

        self.assertEqual(len(created_rw_paths), 1)
        rw_path = str(created_rw_paths[0])
        self.assertFalse(created_rw_paths[0].parent.exists())
        self.assertEqual(
            seen_commands,
            [
                [
                    layout.HDIUTIL,
                    "create",
                    "-quiet",
                    "-fs",
                    "HFS+",
                    "-format",
                    "UDRW",
                    "-volname",
                    "Speak More",
                    "-srcfolder",
                    str(volume.resolve()),
                    rw_path,
                ],
                [layout.HDIUTIL, "resize", "-limits", rw_path],
                [layout.HDIUTIL, "resize", "-quiet", "-sectors", str(20000 + 65536), rw_path],
                ["/bin/sync"],
                [
                    layout.HDIUTIL,
                    "convert",
                    rw_path,
                    "-quiet",
                    "-format",
                    "UDZO",
                    "-imagekey",
                    "zlib-level=9",
                    "-o",
                    str(output_dmg.resolve()),
                ],
                [layout.HDIUTIL, "verify", "-quiet", str(output_dmg.resolve())],
            ],
        )
        write_mock.assert_called_once_with(mounted_volume)
        verify_mock.assert_called_once_with(output_dmg.resolve())
        self.assertEqual(output_dmg.read_bytes(), b"udzo")

        # Failure during convert must propagate without verify_layout and still clean up temp rw.dmg.
        created_rw_paths.clear()
        def fail_on_convert(cmd, **_kwargs):
            if cmd[:2] == [layout.HDIUTIL, "convert"]:
                raise RuntimeError("convert failed")
            return fake_run(cmd)

        with contextlib.ExitStack() as mocks:
            mocks.enter_context(patch.object(layout, "APP_ROOT", root))
            mocks.enter_context(
                patch.object(
                    layout,
                    "settings",
                    return_value=(
                        {"productName": "Speak More", "version": "0.1.0-beta.5"},
                        dmg,
                        style,
                    ),
                )
            )
            mocks.enter_context(patch.object(layout, "verify_retina_background"))
            mocks.enter_context(patch.object(layout, "write_layout"))
            verify_fail_mock = mocks.enter_context(patch.object(layout, "verify_layout"))
            mocks.enter_context(
                patch.object(
                    layout,
                    "mounted",
                    side_effect=lambda _img, writable=False: contextlib.nullcontext(mounted_volume),
                )
            )
            mocks.enter_context(patch.object(layout.subprocess, "run", side_effect=fail_on_convert))

            with self.assertRaisesRegex(RuntimeError, "convert failed"):
                layout.build_dmg(volume, output_dmg, "Speak More")

        self.assertEqual(len(created_rw_paths), 1)
        self.assertFalse(created_rw_paths[0].parent.exists())
        verify_fail_mock.assert_not_called()

    def test_checked_in_speak_more_dmg_assets_and_layout_match_config(self):
        app, dmg, style = layout.settings()
        self.assertEqual(app["productName"], "Speak More")
        background = layout.APP_ROOT / "src-tauri" / style["retinaBackground"]
        self.assertTrue(background.is_file())
        layout.verify_retina_background(background, dmg["windowSize"])

        width = dmg["windowSize"]["width"]
        height = dmg["windowSize"]["height"]
        half_icon = style["iconSize"] / 2
        app_pos = dmg["appPosition"]
        folder_pos = dmg["applicationFolderPosition"]

        self.assertGreater(folder_pos["x"] - app_pos["x"], style["iconSize"])
        for pos in (app_pos, folder_pos):
            self.assertGreaterEqual(pos["x"] - half_icon, 0)
            self.assertLessEqual(pos["x"] + half_icon, width)
            self.assertGreaterEqual(pos["y"] - half_icon, 110)
            # Keep icon + bottom Finder label cleanly above the y=330 first-open guide card.
            self.assertLessEqual(pos["y"] + half_icon + 40, 330)
            self.assertLess(pos["y"] + half_icon, height)


if __name__ == "__main__":
    unittest.main()
