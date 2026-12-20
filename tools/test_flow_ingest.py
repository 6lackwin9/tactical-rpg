#!/usr/bin/env python3
"""Unit tests for tools/flow_ingest.py covering all 7 categories, zip unpack, and contact sheet."""

import json
import pathlib
import sys
import tempfile
import unittest
import zipfile
from PIL import Image, ImageDraw

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import flow_ingest as FI


def make_char_png(size=(512, 512), transparent=True) -> Image.Image:
    bg = (0, 0, 0, 0) if transparent else (128, 128, 128, 255)
    im = Image.new("RGBA", size, bg)
    d = ImageDraw.Draw(im)
    w, h = size
    # Head + torso silhouette with dark armor and warm highlights
    d.ellipse([w * 0.35, h * 0.12, w * 0.65, h * 0.38], fill=(185, 145, 115, 255))
    d.rectangle([w * 0.28, h * 0.36, w * 0.72, h * 0.92], fill=(42, 46, 54, 255))
    d.rectangle([w * 0.44, h * 0.44, w * 0.56, h * 0.72], fill=(180, 125, 58, 255))
    return im


def make_scene_png(size=(1344, 576)) -> Image.Image:
    im = Image.new("RGB", size, (24, 26, 34))
    d = ImageDraw.Draw(im)
    d.rectangle([0, 0, size[0], size[1] // 2], fill=(38, 42, 54))
    d.ellipse([size[0] // 2 - 40, 60, size[0] // 2 + 40, 140], fill=(225, 165, 85))
    return im


class FlowIngestTests(unittest.TestCase):
    def test_all_categories_and_zip_unpack_and_contact_sheet(self):
        with tempfile.TemporaryDirectory() as td:
            batch = pathlib.Path(td) / "test_batch"
            raw = batch / "raw"
            raw.mkdir(parents=True)

            # Individual transparent PNGs + a Flow zip archive
            make_char_png(transparent=True).save(raw / "boss_bust.png")
            make_char_png(transparent=True).save(raw / "boss_vn.png")
            make_scene_png((1344, 576)).save(raw / "act2_cg.png")
            make_scene_png((1280, 720)).save(raw / "act2_vn_stage.png")

            zpath = raw / "flow_export.zip"
            with zipfile.ZipFile(zpath, "w") as zf:
                tmp_bg = pathlib.Path(td) / "bastion_bg.png"
                make_scene_png((1344, 576)).save(tmp_bg)
                zf.write(tmp_bg, arcname="bastion_bg.png")

                # 2x1 prop sheet
                sheet = Image.new("RGBA", (512, 256), (0, 0, 0, 0))
                d = ImageDraw.Draw(sheet)
                d.rectangle([40, 30, 210, 230], fill=(120, 90, 60, 255))
                d.ellipse([300, 50, 460, 220], fill=(90, 130, 140, 255))
                tmp_sh = pathlib.Path(td) / "bastion_props.png"
                sheet.save(tmp_sh)
                zf.write(tmp_sh, arcname="bastion_props.png")

            manifest = {
                "batch_id": "unit_test",
                "assets": [
                    {"id": "boss_bust", "category": "portrait_bust", "faction": "corrupted", "target_path": "portraits/bosses/test.png"},
                    {"id": "boss_vn", "category": "vn_full_body", "target_path": "portraits/full_body/test.png"},
                    {"id": "act2_cg", "category": "story_cg", "target_path": "backgrounds/story/test_cg.png"},
                    {"id": "act2_vn_stage", "category": "vn_stage", "target_path": "backgrounds/story/test_stage.png"},
                    {"id": "bastion_bg", "category": "battle_backdrop", "target_path": "backgrounds/battle/test_bg.png"},
                    {
                        "id": "bastion_props",
                        "category": "prop_sheet",
                        "grid": [2, 1],
                        "items": [
                            {"id": "prop_lantern", "target_px": [48, 96], "target_path": "props/test/lantern/v0.png"},
                            {"id": "prop_brazier", "target_px": [64, 64], "target_path": "props/test/brazier/v0.png"},
                        ],
                    },
                ],
            }
            (batch / "MANIFEST.json").write_text(json.dumps(manifest, indent=2))

            rc = FI.run_batch(batch, install=False)
            self.assertEqual(rc, 0)

            proc = batch / "processed"
            for fname, expected in [
                ("boss_bust.png", (240, 240)),
                ("boss_vn.png", (340, 340)),
                ("act2_cg.png", (1120, 472)),
                ("act2_vn_stage.png", (1280, 720)),
                ("bastion_bg.png", (384, 52)),
                ("prop_lantern.png", (48, 96)),
                ("prop_brazier.png", (64, 64)),
            ]:
                with Image.open(proc / fname) as im:
                    self.assertEqual(im.size, expected, fname)
            self.assertTrue((proc / "contact_sheet.png").exists())


if __name__ == "__main__":
    unittest.main()
