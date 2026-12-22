#!/usr/bin/env python3
"""Manifest-driven ingest processor for Google Flow (Nano Banana 3) asset batches.

Reads `<batch_dir>/MANIFEST.json`, extracts any `.zip` archives dropped into
`<batch_dir>/raw/`, matches raw Flow exports to manifest entries, runs the
category-specific Emberwake pixel/framing processor, writes game-ready PNGs to
`<batch_dir>/processed/`, and generates `<batch_dir>/processed/contact_sheet.png`.

With `--install`, copies processed outputs into `games/emberwake/assets/...`.

Categories supported:
- `portrait_bust`   : 240x240 RGBA framed bust via `tools/portraits/pixelize.py`
                      (handles native transparent PNGs cleanly without eating dark armor)
- `vn_full_body`    : 340x340 RGBA transparent pixel-snapped full-body actor (feet anchored)
- `story_cg`        : 1120x472 RGBA ultra-wide (21:9) vignette / ending CG plate
- `vn_stage`        : 1280x720 RGB 16:9 VN conversation backdrop
- `battle_backdrop` : 384x52 RGB wide battle wall/horizon strip (with vertical focus band)
- `prop`            : transparent pixel-snapped prop fitted to target cell bounds
- `prop_sheet`      : multi-prop grid auto-sliced into individual fitted props

Usage:
    python3 tools/flow_ingest.py <batch_dir> [--install] [--dry-run] [--only id1,id2]
"""

from __future__ import annotations

import argparse
import json
import pathlib
import shutil
import subprocess
import sys
import tempfile
import zipfile
from collections import deque
from PIL import Image, ImageDraw, ImageOps

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
PIXELIZE_PY = REPO_ROOT / "tools" / "portraits" / "pixelize.py"
ASSETS_ROOT = REPO_ROOT / "games" / "emberwake" / "assets"

BG_TOL = 32
CHROMA_KEY = (255, 0, 255)


def has_real_alpha(im: Image.Image, edge_frac: float = 0.08) -> bool:
    """True when the image already has meaningful transparency around its edges (e.g. Nano Banana 3 transparent PNG)."""
    if im.mode != "RGBA":
        return False
    w, h = im.size
    px = im.load()
    border = (
        [(x, 0) for x in range(w)]
        + [(x, h - 1) for x in range(w)]
        + [(0, y) for y in range(h)]
        + [(w - 1, y) for y in range(h)]
    )
    clear = sum(1 for x, y in border if px[x, y][3] < 32)
    return clear >= len(border) * edge_frac


def strip_edge_bg(im: Image.Image, tol: int = BG_TOL) -> Image.Image:
    """Flood-fills opaque uniform edge background to alpha=0 if the image is not already transparent."""
    rgba = im.convert("RGBA")
    if has_real_alpha(rgba):
        return rgba
    w, h = rgba.size
    px = rgba.load()
    bg = px[2, 2][:3]
    tol2 = tol * tol
    seen = bytearray(w * h)
    q: deque[tuple[int, int]] = deque()
    for x in range(w):
        q.append((x, 0))
        q.append((x, h - 1))
    for y in range(h):
        q.append((0, y))
        q.append((w - 1, y))
    while q:
        x, y = q.popleft()
        if not (0 <= x < w and 0 <= y < h):
            continue
        idx = y * w + x
        if seen[idx]:
            continue
        seen[idx] = 1
        r, g, b, a = px[x, y]
        if a < 32:
            px[x, y] = (0, 0, 0, 0)
            q.extend(((x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)))
            continue
        if (r - bg[0]) ** 2 + (g - bg[1]) ** 2 + (b - bg[2]) ** 2 <= tol2:
            px[x, y] = (0, 0, 0, 0)
            q.extend(((x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)))
    return rgba


def tight_crop_alpha(im: Image.Image, threshold: int = 24) -> Image.Image:
    rgba = im.convert("RGBA")
    alpha = rgba.getchannel("A").point(lambda a: 255 if a >= threshold else 0)
    bbox = alpha.getbbox()
    return rgba.crop(bbox) if bbox else rgba


def cover_crop(im: Image.Image, target_w: int, target_h: int, focus_y: float = 0.5) -> Image.Image:
    """Aspect-preserving cover crop with controllable vertical focus (0.0=top, 0.5=center, 1.0=bottom)."""
    src_w, src_h = im.size
    scale = max(target_w / src_w, target_h / src_h)
    nw = max(target_w, int(round(src_w * scale)))
    nh = max(target_h, int(round(src_h * scale)))
    resized = im.resize((nw, nh), Image.LANCZOS)
    x0 = (nw - target_w) // 2
    y0 = int(round((nh - target_h) * max(0.0, min(1.0, focus_y))))
    return resized.crop((x0, y0, x0 + target_w, y0 + target_h))


def _threshold_native_alpha(im: Image.Image) -> Image.Image:
    """Zeroes every pixel with alpha < 128 (both outer background and enclosed holes) without flood-filling RGB."""
    rgba = im.convert("RGBA")
    px = rgba.load()
    w, h = rgba.size
    for y in range(h):
        for x in range(w):
            r, g, b, a = px[x, y]
            if a < 128:
                px[x, y] = (0, 0, 0, 0)
            elif a < 255:
                px[x, y] = (r, g, b, 255)
    return rgba


def process_portrait_bust(src: pathlib.Path, out: pathlib.Path, spec: dict) -> None:
    """Runs `tools/portraits/pixelize.py` on a Flow bust, preserving native alpha across enclosed holes."""
    faction = spec.get("faction", "hearth")
    reduce_mode = spec.get("reduce", "auto")
    rim = spec.get("rim", "edge")
    im = Image.open(src).convert("RGBA")
    out.parent.mkdir(parents=True, exist_ok=True)
    if has_real_alpha(im):
        portraits_dir = str(PIXELIZE_PY.parent)
        if portraits_dir not in sys.path:
            sys.path.insert(0, portraits_dir)
        import pixelize as PX  # type: ignore

        orig_cut = PX.cut_background
        orig_clear = PX.clear_corner
        try:
            PX.cut_background = _threshold_native_alpha
            PX.clear_corner = lambda img, frac=0.08: img
            framed, _n = PX.pixelize(
                str(src),
                grid=PX.GRID,
                mark=False,
                rim=rim,
                faction=faction,
                backdrop="corner",
                reduce=reduce_mode,
            )
            framed.save(out)
        finally:
            PX.cut_background = orig_cut
            PX.clear_corner = orig_clear
        return

    cmd = [
        sys.executable,
        str(PIXELIZE_PY),
        str(src),
        str(out),
        "120",
        "--faction",
        faction,
        "--rim",
        rim,
        "--reduce",
        reduce_mode,
    ]
    subprocess.run(cmd, check=True)


def process_vn_full_body(src: pathlib.Path, out: pathlib.Path, spec: dict) -> None:
    """Produces a 340x340 RGBA pixel-snapped full-body VN actor with feet anchored at baseline."""
    tw, th = spec.get("target_px", [340, 340])
    pixel_step = int(spec.get("pixel_step", 2))
    baseline = float(spec.get("baseline", 0.96))
    margin_top = float(spec.get("margin_top", 0.04))

    im = strip_edge_bg(Image.open(src))
    cropped = tight_crop_alpha(im)
    max_w = int(tw * 0.92)
    max_h = int(th * (baseline - margin_top))
    scale = min(max_w / max(1, cropped.width), max_h / max(1, cropped.height))
    sw = max(1, int(round(cropped.width * scale)))
    sh = max(1, int(round(cropped.height * scale)))

    if pixel_step > 1:
        gw = max(1, sw // pixel_step)
        gh = max(1, sh // pixel_step)
        rgb = cropped.resize((gw, gh), Image.LANCZOS)
        # Crisp alpha edge after downscale so no murky fringe appears on VN stage
        a = rgb.getchannel("A").point(lambda v: 255 if v >= 120 else 0)
        rgb.putalpha(a)
        fitted = rgb.resize((gw * pixel_step, gh * pixel_step), Image.NEAREST)
    else:
        fitted = cropped.resize((sw, sh), Image.LANCZOS)

    canvas = Image.new("RGBA", (tw, th), (0, 0, 0, 0))
    x0 = (tw - fitted.width) // 2
    y0 = int(round(th * baseline)) - fitted.height
    canvas.alpha_composite(fitted, (x0, max(0, y0)))
    out.parent.mkdir(parents=True, exist_ok=True)
    canvas.save(out)


def process_story_cg(src: pathlib.Path, out: pathlib.Path, spec: dict) -> None:
    """Produces a 1120x472 RGBA ultra-wide story CG / ending plate."""
    tw, th = spec.get("target_px", [1120, 472])
    focus_y = float(spec.get("focus_y", 0.5))
    im = Image.open(src).convert("RGBA")
    cropped = cover_crop(im, tw, th, focus_y=focus_y)
    out.parent.mkdir(parents=True, exist_ok=True)
    cropped.save(out)


def process_vn_stage(src: pathlib.Path, out: pathlib.Path, spec: dict) -> None:
    """Produces a 1280x720 RGB 16:9 VN stage conversation backdrop."""
    tw, th = spec.get("target_px", [1280, 720])
    focus_y = float(spec.get("focus_y", 0.5))
    im = Image.open(src).convert("RGB")
    cropped = cover_crop(im, tw, th, focus_y=focus_y)
    out.parent.mkdir(parents=True, exist_ok=True)
    cropped.save(out)


def process_battle_backdrop(src: pathlib.Path, out: pathlib.Path, spec: dict) -> None:
    """Produces a 384x52 RGB ultra-wide battle wall/horizon strip."""
    tw, th = spec.get("target_px", [384, 52])
    focus_y = float(spec.get("focus_y", 0.45))
    im = Image.open(src).convert("RGB")
    cropped = cover_crop(im, tw, th, focus_y=focus_y)
    out.parent.mkdir(parents=True, exist_ok=True)
    cropped.save(out)


def process_prop(src: pathlib.Path, out: pathlib.Path, spec: dict) -> None:
    """Produces a transparent pixel-snapped prop fitted inside target_px [w, h]."""
    tw, th = spec.get("target_px", [64, 96])
    im = strip_edge_bg(Image.open(src))
    cropped = tight_crop_alpha(im)
    scale = min(tw / max(1, cropped.width), th / max(1, cropped.height))
    nw = max(1, int(round(cropped.width * scale)))
    nh = max(1, int(round(cropped.height * scale)))
    fitted = cropped.resize((nw, nh), Image.LANCZOS)
    a = fitted.getchannel("A").point(lambda v: 255 if v >= 110 else 0)
    fitted.putalpha(a)
    canvas = Image.new("RGBA", (tw, th), (0, 0, 0, 0))
    canvas.alpha_composite(fitted, ((tw - nw) // 2, th - nh))
    out.parent.mkdir(parents=True, exist_ok=True)
    canvas.save(out)


def process_prop_sheet(src: pathlib.Path, processed_dir: pathlib.Path, spec: dict) -> list[tuple[str, pathlib.Path, str]]:
    """Slices a uniform grid Flow prop sheet into individual fitted props."""
    cols, rows = spec.get("grid", [3, 2])
    items = spec.get("items", [])
    im = Image.open(src).convert("RGBA")
    cw = im.width // cols
    ch = im.height // rows
    results: list[tuple[str, pathlib.Path, str]] = []
    with tempfile.TemporaryDirectory() as td:
        for idx, item in enumerate(items):
            r, c = divmod(idx, cols)
            cell = im.crop((c * cw, r * ch, (c + 1) * cw, (r + 1) * ch))
            cell_path = pathlib.Path(td) / f"cell_{idx}.png"
            cell.save(cell_path)
            aid = item["id"]
            out_path = processed_dir / f"{aid}.png"
            process_prop(cell_path, out_path, item)
            results.append((aid, out_path, item.get("target_path", "")))
    return results


def unpack_raw_zips(raw_dir: pathlib.Path, extract_dir: pathlib.Path) -> list[pathlib.Path]:
    """Collects all raw PNG/JPG/WEBP images from raw_dir plus any `.zip` archives inside raw_dir."""
    exts = {".png", ".jpg", ".jpeg", ".webp"}
    files: list[pathlib.Path] = []
    if not raw_dir.exists():
        return files
    for p in sorted(raw_dir.rglob("*")):
        if p.is_file() and p.suffix.lower() in exts:
            files.append(p)
    for zp in sorted(raw_dir.glob("*.zip")):
        sub = extract_dir / zp.stem
        sub.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(zp) as zf:
            zf.extractall(sub)
        for p in sorted(sub.rglob("*")):
            if p.is_file() and p.suffix.lower() in exts and "__MACOSX" not in p.parts:
                files.append(p)
    return files


def find_raw_match(entry: dict, raw_files: list[pathlib.Path]) -> pathlib.Path | None:
    """Matches a manifest entry by explicit `raw_file`, exact stem, or stem prefix/substring."""
    explicit = entry.get("raw_file")
    if explicit:
        for f in raw_files:
            if f.name == explicit or f.stem == explicit:
                return f
    aid = entry["id"].lower()
    aliases = [aid] + [a.lower() for a in entry.get("aliases", [])]
    # 1. Exact stem match
    for alias in aliases:
        for f in raw_files:
            if f.stem.lower() == alias:
                return f
    # 2. Prefix or substring match (prefer highest version suffix e.g. _v2)
    matches = [f for f in raw_files if any(alias in f.stem.lower() for alias in aliases)]
    if matches:
        matches.sort(key=lambda p: p.name.lower())
        return matches[-1]
    return None


def build_contact_sheet(rows: list[tuple[str, pathlib.Path, pathlib.Path, str]], out_path: pathlib.Path) -> None:
    """Builds a labeled side-by-side contact sheet (RAW -> PROCESSED) for fast visual sign-off."""
    if not rows:
        return
    thumb_w, thumb_h = 300, 200
    pad = 16
    label_h = 38
    row_h = thumb_h + label_h + pad
    sheet_w = pad * 3 + thumb_w * 2
    sheet_h = pad + len(rows) * row_h + pad

    sheet = Image.new("RGB", (sheet_w, sheet_h), (18, 19, 24))
    draw = ImageDraw.Draw(sheet)

    for i, (aid, raw_p, proc_p, target_rel) in enumerate(rows):
        y = pad + i * row_h
        draw.rectangle([pad - 2, y - 2, sheet_w - pad + 2, y + thumb_h + label_h], outline=(70, 62, 56))
        for col, (label, img_p) in enumerate([("RAW", raw_p), ("PROCESSED", proc_p)]):
            x = pad + col * (thumb_w + pad)
            # Checkerboard backing to verify transparency
            box = Image.new("RGBA", (thumb_w, thumb_h), (28, 30, 36, 255))
            bdraw = ImageDraw.Draw(box)
            for gy in range(0, thumb_h, 16):
                for gx in range(0, thumb_w, 16):
                    if (gx // 16 + gy // 16) % 2 == 0:
                        bdraw.rectangle([gx, gy, gx + 15, gy + 15], fill=(38, 40, 48, 255))
            im = Image.open(img_p).convert("RGBA")
            sz_txt = f"{im.width}x{im.height} {im.mode}"
            fitted = ImageOps.contain(im, (thumb_w - 8, thumb_h - 8), Image.NEAREST if im.width <= 384 else Image.LANCZOS)
            box.alpha_composite(fitted, ((thumb_w - fitted.width) // 2, (thumb_h - fitted.height) // 2))
            sheet.paste(box.convert("RGB"), (x, y))
            draw.text((x + 6, y + thumb_h + 4), f"{label}: {sz_txt}", fill=(210, 200, 185))
        draw.text((pad + 6, y + thumb_h + 20), f"{aid}  ->  {target_rel}", fill=(235, 190, 120))

    out_path.parent.mkdir(parents=True, exist_ok=True)
    sheet.save(out_path)


def run_batch(batch_dir: pathlib.Path, install: bool = False, dry_run: bool = False, only: set[str] | None = None) -> int:
    manifest_path = batch_dir / "MANIFEST.json"
    if not manifest_path.exists():
        print(f"error: missing {manifest_path}", file=sys.stderr)
        return 1
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    raw_dir = batch_dir / "raw"
    proc_dir = batch_dir / "processed"
    proc_dir.mkdir(parents=True, exist_ok=True)

    missing: list[str] = []
    sheet_rows: list[tuple[str, pathlib.Path, pathlib.Path, str]] = []
    installed = 0

    with tempfile.TemporaryDirectory() as td:
        raw_files = unpack_raw_zips(raw_dir, pathlib.Path(td))
        print(f"[flow_ingest] batch={manifest.get('batch_id', batch_dir.name)} raw_files={len(raw_files)}")

        for entry in manifest.get("assets", []):
            aid = entry["id"]
            if only and aid not in only:
                continue
            cat = entry["category"]
            src = find_raw_match(entry, raw_files)
            if src is None:
                missing.append(aid)
                print(f"  MISSING  {aid} ({cat}) -> drop raw/{aid}.png or matching file")
                continue

            target_rel = entry.get("target_path", "")
            out_path = proc_dir / f"{aid}.png"
            if dry_run:
                print(f"  DRY-RUN  {aid} ({cat}) <- {src.name} -> {target_rel}")
                continue

            if cat == "portrait_bust":
                process_portrait_bust(src, out_path, entry)
                sheet_rows.append((aid, src, out_path, target_rel))
            elif cat == "vn_full_body":
                process_vn_full_body(src, out_path, entry)
                sheet_rows.append((aid, src, out_path, target_rel))
            elif cat == "story_cg":
                process_story_cg(src, out_path, entry)
                sheet_rows.append((aid, src, out_path, target_rel))
            elif cat == "vn_stage":
                process_vn_stage(src, out_path, entry)
                sheet_rows.append((aid, src, out_path, target_rel))
            elif cat == "battle_backdrop":
                process_battle_backdrop(src, out_path, entry)
                sheet_rows.append((aid, src, out_path, target_rel))
            elif cat == "prop":
                process_prop(src, out_path, entry)
                sheet_rows.append((aid, src, out_path, target_rel))
            elif cat == "prop_sheet":
                for sub_id, sub_out, sub_target in process_prop_sheet(src, proc_dir, entry):
                    sheet_rows.append((sub_id, src, sub_out, sub_target))
                    if install and sub_target:
                        dest = ASSETS_ROOT / sub_target
                        dest.parent.mkdir(parents=True, exist_ok=True)
                        shutil.copy2(sub_out, dest)
                        installed += 1
                print(f"  OK       {aid} ({cat}) <- {src.name}")
                continue
            else:
                print(f"error: unknown category '{cat}' on {aid}", file=sys.stderr)
                return 1

            print(f"  OK       {aid} ({cat}) <- {src.name} -> {out_path.name}")
            if install and target_rel:
                dest = ASSETS_ROOT / target_rel
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(out_path, dest)
                installed += 1

        if sheet_rows and not dry_run:
            cs = proc_dir / "contact_sheet.png"
            build_contact_sheet(sheet_rows, cs)
            print(f"[flow_ingest] wrote contact sheet: {cs}")

    print(f"[flow_ingest] processed={len(sheet_rows)} missing={len(missing)} installed={installed}")
    return 0 if not missing else 2


def main() -> int:
    ap = argparse.ArgumentParser(description="Ingest a Google Flow asset batch via MANIFEST.json")
    ap.add_argument("batch_dir", type=pathlib.Path, help="Path to batch folder containing MANIFEST.json and raw/")
    ap.add_argument("--install", action="store_true", help="Copy processed assets into games/emberwake/assets/")
    ap.add_argument("--dry-run", action="store_true", help="List raw->manifest matches without writing files")
    ap.add_argument("--only", default="", help="Comma-separated asset ids to process")
    args = ap.parse_args()
    only = {s.strip() for s in args.only.split(",") if s.strip()} or None
    return run_batch(args.batch_dir, install=args.install, dry_run=args.dry_run, only=only)


if __name__ == "__main__":
    raise SystemExit(main())
