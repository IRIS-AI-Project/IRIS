#!/usr/bin/env python3
"""Process raw 2D Iris pose PNGs from the source ZIP into 96x144 RGBA sprites and manifest.json."""

from __future__ import annotations

import argparse
import io
import json
import os
import zipfile
from dataclasses import dataclass
from pathlib import Path
from typing import Any

import numpy as np
from PIL import Image, ImageDraw

TARGET_WIDTH = 96
TARGET_HEIGHT = 144
CHEST_HEIGHT = 74
ALPHA_CUTOFF = 128

@dataclass(frozen=True)
class FrameSpec:
    id: str
    source: str
    output_file: str
    shift: tuple[int, int]
    anchor: dict[str, Any]
    default_facing: str
    face_overlay: bool
    chest_crop_y: int
    note: str


FRAME_SPECS: tuple[FrameSpec, ...] = (
    FrameSpec(
        id="hold_d0",
        source="D0_7e266fe6.png",
        output_file="hold_d0.png",
        shift=(0, 0),
        anchor={"x": 48, "y": 62, "kind": "torso"},
        default_facing="right",
        face_overlay=True,
        chest_crop_y=0,
        note="Held drag pose 0; torso/face align with standing idle.",
    ),
    FrameSpec(
        id="hold_d1",
        source="D1_2ab2bb29.png",
        output_file="hold_d1.png",
        shift=(0, 0),
        anchor={"x": 48, "y": 62, "kind": "torso"},
        default_facing="right",
        face_overlay=True,
        chest_crop_y=0,
        note="Held drag pose 1; swaying legs while torso/face align with idle.",
    ),
    FrameSpec(
        id="flight_f1",
        source="F1_3c6f035e.png",
        output_file="flight_f1.png",
        shift=(-5, 0),
        anchor={"x": 52, "y": 61, "kind": "torso"},
        default_facing="right",
        face_overlay=False,
        chest_crop_y=0,
        note="Flight pose 1; shifted -5px X to keep torso centered relative to flight_f2 without clipping hair.",
    ),
    FrameSpec(
        id="flight_f2",
        source="F2_499299f6.png",
        output_file="flight_f2.png",
        shift=(-5, 0),
        anchor={"x": 52, "y": 61, "kind": "torso"},
        default_facing="right",
        face_overlay=False,
        chest_crop_y=0,
        note="Flight pose 2; shifted -5px X matching flight_f1 torso/face alignment.",
    ),
    FrameSpec(
        id="flight_f3",
        source="F3_158e455f.png",
        output_file="flight_f3.png",
        shift=(0, 0),
        anchor={"x": 48, "y": 61, "kind": "torso"},
        default_facing="right",
        face_overlay=False,
        chest_crop_y=0,
        note="Flight pre-landing pose 3; upright torso approaching seat.",
    ),
    FrameSpec(
        id="landing_a1_touchdown",
        source="A1_8574da71.png",
        output_file="landing_a1_touchdown.png",
        shift=(0, 0),
        anchor={"x": 48, "y": 85, "kind": "seat"},
        default_facing="right",
        face_overlay=False,
        chest_crop_y=0,
        note="Landing frame 1 (A1_8574da71): right arm hovering above lap before settle; seat at y=85.",
    ),
    FrameSpec(
        id="landing_a1_alt",
        source="A1_e0e8242c.png",
        output_file="landing_a1_alt.png",
        shift=(0, 0),
        anchor={"x": 48, "y": 85, "kind": "seat"},
        default_facing="right",
        face_overlay=False,
        chest_crop_y=0,
        note="Alternate A1_e0e8242c preserved separately; excluded from active landing sequence because body duplicates S0 while face diverges.",
    ),
    FrameSpec(
        id="landing_a2_settle",
        source="A2_57b5a02d.png",
        output_file="landing_a2_settle.png",
        shift=(0, 0),
        anchor={"x": 48, "y": 85, "kind": "seat"},
        default_facing="right",
        face_overlay=False,
        chest_crop_y=0,
        note="Landing frame 2 (A2_57b5a02d): head cushion dip (+2..3px Y) while seat contact stays at y=85.",
    ),
    FrameSpec(
        id="sit_s0",
        source="S0_733fa611.png",
        output_file="sit_s0.png",
        shift=(0, 0),
        anchor={"x": 48, "y": 85, "kind": "seat"},
        default_facing="right",
        face_overlay=True,
        chest_crop_y=0,
        note="Seated pose 0; seat contact at y=85, face aligns with idle.",
    ),
    FrameSpec(
        id="sit_s1",
        source="S1_b7563e9b.png",
        output_file="sit_s1.png",
        shift=(0, 0),
        anchor={"x": 48, "y": 85, "kind": "seat"},
        default_facing="right",
        face_overlay=True,
        chest_crop_y=0,
        note="Seated pose 1 (subtle leg/hand shift); seat contact at y=85, face aligns with idle.",
    ),
    FrameSpec(
        id="lie_l0",
        source="L0_fc8ac3b6.png",
        output_file="lie_l0.png",
        shift=(1, 34),
        anchor={"x": 48, "y": 137, "kind": "surface"},
        default_facing="left",
        face_overlay=False,
        chest_crop_y=74,
        note="Lying pose L0; shifted (+1, +34) to center horizontally around x=48 and align floor contact to y=137.",
    ),
)

SEQUENCES: dict[str, dict[str, Any]] = {
    "hold": {
        "loop": True,
        "frames": [
            {"id": "hold_d0", "ms": 260},
            {"id": "hold_d1", "ms": 260},
        ],
    },
    "flight": {
        "loop": False,
        "frames": [
            {"id": "flight_f1", "ms": 130},
            {"id": "flight_f2", "ms": 130},
            {"id": "flight_f3", "ms": 140},
        ],
    },
    "landing": {
        "loop": False,
        "frames": [
            {"id": "landing_a1_touchdown", "ms": 120},
            {"id": "landing_a2_settle", "ms": 140},
        ],
    },
    "sit": {
        "loop": True,
        "frames": [
            {"id": "sit_s0", "ms": 1400},
            {"id": "sit_s1", "ms": 900},
        ],
    },
    "lie": {
        "loop": True,
        "frames": [
            {"id": "lie_l0", "ms": 1000},
        ],
    },
}


def _cell_bounds(gx: int, gy: int, raw_w: int, raw_h: int) -> tuple[int, int, int, int]:
    x0 = int(round(gx * raw_w / TARGET_WIDTH))
    x1 = max(x0 + 1, int(round((gx + 1) * raw_w / TARGET_WIDTH)))
    y0 = int(round(gy * raw_h / TARGET_HEIGHT))
    y1 = max(y0 + 1, int(round((gy + 1) * raw_h / TARGET_HEIGHT)))
    return x0, y0, min(raw_w, x1), min(raw_h, y1)


def _rgb_luma(rgb: np.ndarray) -> np.ndarray:
    return 0.299 * rgb[..., 0] + 0.587 * rgb[..., 1] + 0.114 * rgb[..., 2]


def resize_nearest_clean(image: Image.Image, cutoff: int = ALPHA_CUTOFF) -> Image.Image:
    """Downscale to 96x144 with Nearest Neighbor and clean binary alpha matching reference idle."""
    rgba = image.convert("RGBA").resize((TARGET_WIDTH, TARGET_HEIGHT), Image.Resampling.NEAREST)
    arr = np.array(rgba, dtype=np.uint8)
    mask = arr[:, :, 3] >= cutoff
    arr[:, :, 3] = np.where(mask, 255, 0)
    arr[~mask, :3] = 0
    return Image.fromarray(arr, "RGBA")


def repair_skipped_contours(
    raw_image: Image.Image,
    nn_image: Image.Image,
) -> tuple[Image.Image, dict[str, int]]:
    """Locally restore contour/thin-strand pixels skipped by NN sampling, strictly backed by source ZIP cells."""
    raw_arr = np.array(raw_image.convert("RGBA"), dtype=np.uint8)
    rh, rw = raw_arr.shape[:2]
    rep = np.array(nn_image.convert("RGBA"), dtype=np.uint8)

    opaque_cov = np.zeros((TARGET_HEIGHT, TARGET_WIDTH), dtype=np.float32)
    dark_cov = np.zeros((TARGET_HEIGHT, TARGET_WIDTH), dtype=np.float32)
    dark_rgb = np.zeros((TARGET_HEIGHT, TARGET_WIDTH, 3), dtype=np.uint8)
    opaque_rgb = np.zeros((TARGET_HEIGHT, TARGET_WIDTH, 3), dtype=np.uint8)

    for gy in range(TARGET_HEIGHT):
        for gx in range(TARGET_WIDTH):
            x0, y0, x1, y1 = _cell_bounds(gx, gy, rw, rh)
            cell = raw_arr[y0:y1, x0:x1]
            total = cell.shape[0] * cell.shape[1]
            op = cell[:, :, 3] >= 160
            op_cnt = int(op.sum())
            if op_cnt == 0:
                continue
            opaque_cov[gy, gx] = op_cnt / total
            op_px = cell[op, :3]
            opaque_rgb[gy, gx] = np.median(op_px, axis=0).astype(np.uint8)
            dk = _rgb_luma(op_px) < 92.0
            dk_cnt = int(dk.sum())
            if dk_cnt > 0:
                dark_cov[gy, gx] = dk_cnt / total
                dark_rgb[gy, gx] = np.median(op_px[dk], axis=0).astype(np.uint8)

    # Pass A: recover dropped thin-strand/tip cells with strong source coverage or opposite-neighbor bridges.
    a = rep[:, :, 3] == 255
    pad_a = np.pad(a, 1, constant_values=False)
    adj8 = (
        pad_a[:-2, :-2] | pad_a[:-2, 1:-1] | pad_a[:-2, 2:] |
        pad_a[1:-1, :-2] | pad_a[1:-1, 2:] |
        pad_a[2:, :-2] | pad_a[2:, 1:-1] | pad_a[2:, 2:]
    )
    bridge = (
        (pad_a[:-2, 1:-1] & pad_a[2:, 1:-1]) |
        (pad_a[1:-1, :-2] & pad_a[1:-1, 2:]) |
        (pad_a[:-2, :-2] & pad_a[2:, 2:]) |
        (pad_a[:-2, 2:] & pad_a[2:, :-2])
    )
    strand_added = 0
    for gy in range(TARGET_HEIGHT):
        for gx in range(TARGET_WIDTH):
            if a[gy, gx] or not adj8[gy, gx]:
                continue
            if opaque_cov[gy, gx] >= 0.55 or (bridge[gy, gx] and opaque_cov[gy, gx] >= 0.30):
                rep[gy, gx, :3] = dark_rgb[gy, gx] if dark_cov[gy, gx] >= 0.24 else opaque_rgb[gy, gx]
                rep[gy, gx, 3] = 255
                strand_added += 1

    # Pass B: restore skipped dark outline pixels on exposed bright borders (sleeves, wrists, hair edges).
    a = rep[:, :, 3] == 255
    pad = np.pad(a, 1, constant_values=False)
    border = a & (~pad[:-2, 1:-1] | ~pad[2:, 1:-1] | ~pad[1:-1, :-2] | ~pad[1:-1, 2:])
    add_outline: list[tuple[int, int, np.ndarray]] = []
    outline_outer = 0
    outline_inner = 0
    for gy in range(TARGET_HEIGHT):
        for gx in range(TARGET_WIDTH):
            if not border[gy, gx] or float(_rgb_luma(rep[gy, gx, :3])) <= 105.0:
                continue
            placed_out = False
            for ny, nx in ((gy - 1, gx), (gy + 1, gx), (gy, gx - 1), (gy, gx + 1)):
                if 0 <= ny < TARGET_HEIGHT and 0 <= nx < TARGET_WIDTH and not a[ny, nx] and dark_cov[ny, nx] >= 0.16:
                    add_outline.append((ny, nx, dark_rgb[ny, nx]))
                    placed_out = True
            if not placed_out and dark_cov[gy, gx] >= 0.12:
                rep[gy, gx, :3] = dark_rgb[gy, gx]
                outline_inner += 1

    for ny, nx, col in add_outline:
        if rep[ny, nx, 3] == 0:
            rep[ny, nx, :3] = col
            rep[ny, nx, 3] = 255
            outline_outer += 1

    return Image.fromarray(rep, "RGBA"), {
        "strand": strand_added,
        "outlineOuter": outline_outer,
        "outlineInner": outline_inner,
    }


def resize_box_premul_clean(image: Image.Image, cutoff: int = ALPHA_CUTOFF) -> Image.Image:
    """Premultiplied BOX downscale with alpha cleanup (used for side-by-side comparison sheets)."""
    arr = np.array(image.convert("RGBA"), dtype=np.float32)
    alpha = arr[:, :, 3:4] / 255.0
    premul = np.concatenate([arr[:, :, :3] * alpha, arr[:, :, 3:4]], axis=-1)
    channels = [
        Image.fromarray(np.clip(premul[:, :, c], 0, 255).astype(np.uint8)).resize(
            (TARGET_WIDTH, TARGET_HEIGHT), Image.Resampling.BOX
        )
        for c in range(4)
    ]
    out = np.stack([np.array(ch, dtype=np.float32) for ch in channels], axis=-1)
    oa = out[:, :, 3:4]
    rgb = np.where(oa > 1.0, np.clip(out[:, :, :3] * (255.0 / np.maximum(oa, 1.0)), 0, 255), 0)
    mask = oa >= cutoff
    clean_a = np.where(mask, 255.0, 0.0)
    rgb = np.where(mask, rgb, 0.0)
    return Image.fromarray(np.concatenate([rgb, clean_a], axis=-1).astype(np.uint8), "RGBA")


def integer_shift_rgba(image: Image.Image, dx: int, dy: int) -> Image.Image:
    """Shift an RGBA 96x144 sprite by exact integer pixels and assert zero opaque clipping."""
    if dx == 0 and dy == 0:
        return image
    arr = np.array(image, dtype=np.uint8)
    ys, xs = np.where(arr[:, :, 3] > 0)
    if len(xs) > 0:
        min_x, max_x = int(xs.min()) + dx, int(xs.max()) + dx
        min_y, max_y = int(ys.min()) + dy, int(ys.max()) + dy
        if min_x < 0 or max_x >= TARGET_WIDTH or min_y < 0 or max_y >= TARGET_HEIGHT:
            raise ValueError(
                f"Integer shift ({dx}, {dy}) would clip opaque pixels: "
                f"x=[{min_x}..{max_x}], y=[{min_y}..{max_y}]"
            )
    shifted = np.zeros_like(arr)
    src_x0 = max(0, -dx)
    src_x1 = min(TARGET_WIDTH, TARGET_WIDTH - dx)
    dst_x0 = max(0, dx)
    dst_x1 = dst_x0 + (src_x1 - src_x0)

    src_y0 = max(0, -dy)
    src_y1 = min(TARGET_HEIGHT, TARGET_HEIGHT - dy)
    dst_y0 = max(0, dy)
    dst_y1 = dst_y0 + (src_y1 - src_y0)

    shifted[dst_y0:dst_y1, dst_x0:dst_x1] = arr[src_y0:src_y1, src_x0:src_x1]
    return Image.fromarray(shifted, "RGBA")


def opaque_bbox(image: Image.Image) -> dict[str, int]:
    arr = np.array(image, dtype=np.uint8)
    ys, xs = np.where(arr[:, :, 3] > 0)
    if len(xs) == 0:
        return {"x0": 0, "y0": 0, "x1": 0, "y1": 0, "width": 0, "height": 0}
    x0, x1 = int(xs.min()), int(xs.max())
    y0, y1 = int(ys.min()), int(ys.max())
    return {
        "x0": x0,
        "y0": y0,
        "x1": x1,
        "y1": y1,
        "width": x1 - x0 + 1,
        "height": y1 - y0 + 1,
    }


def verify_sprite(image: Image.Image, label: str) -> None:
    if image.size != (TARGET_WIDTH, TARGET_HEIGHT):
        raise AssertionError(f"{label}: expected 96x144, got {image.size}")
    if image.mode != "RGBA":
        raise AssertionError(f"{label}: expected RGBA, got {image.mode}")
    arr = np.array(image, dtype=np.uint8)
    unique_alpha = set(np.unique(arr[:, :, 3]).tolist())
    if not unique_alpha.issubset({0, 255}):
        raise AssertionError(f"{label}: non-binary alpha values found: {sorted(unique_alpha)}")
    transparent = arr[:, :, 3] == 0
    if np.any(arr[transparent, :3] != 0):
        raise AssertionError(f"{label}: non-zero RGB on transparent pixels")


def verify_seat_alignment(outputs: dict[str, Image.Image]) -> None:
    """Verify all seated/landing frames share seat contact row y=85."""
    seat_frames = ("landing_a1_touchdown", "landing_a2_settle", "sit_s0", "sit_s1")
    for fid in seat_frames:
        arr = np.array(outputs[fid], dtype=np.uint8)
        a = arr[:, :, 3] == 255
        width_85 = int(a[85, 25:75].sum())
        width_86 = int(a[86, 25:75].sum())
        if width_85 < 44 or width_86 >= width_85 - 6:
            raise AssertionError(
                f"{fid}: seat contact mismatch at y=85 (w85={width_85}, w86={width_86})"
            )


def make_checkerboard(w: int, h: int, cell: int = 8) -> Image.Image:
    cb = Image.new("RGBA", (w, h), (46, 50, 62, 255))
    draw = ImageDraw.Draw(cb)
    for y in range(0, h, cell):
        for x in range(0, w, cell):
            if ((x // cell) + (y // cell)) % 2:
                draw.rectangle([x, y, x + cell - 1, y + cell - 1], fill=(64, 68, 84, 255))
    return cb


def build_preview_sheets(
    outputs: dict[str, Image.Image],
    raw_images: dict[str, Image.Image],
    ref_idle: Image.Image | None,
    preview_dir: Path,
) -> None:
    preview_dir.mkdir(parents=True, exist_ok=True)
    # 1. Main 1x / 2x preview sheet across dark, light, mirrored, and chest-crop rows.
    order = ["ref_idle"] if ref_idle is not None else []
    order.extend(spec.id for spec in FRAME_SPECS)

    cols = 5  # 1x dark, 1x light, 2x dark, 2x light, 2x mirrored dark (or 2x chest)
    cell_w, cell_h = 192, 288
    pad = 14
    label_h = 26
    header_h = 36
    sheet_w = cols * (cell_w + pad) + pad
    sheet_h = header_h + len(order) * (cell_h + label_h + pad) + pad
    sheet = Image.new("RGBA", (sheet_w, sheet_h), (24, 26, 36, 255))
    draw = ImageDraw.Draw(sheet)

    col_titles = [
        "1x (96x144) Dark",
        "1x (96x144) Light",
        "2x (192x288) Dark",
        "2x (192x288) Light",
        "2x Mirrored + Chest",
    ]
    for col, title in enumerate(col_titles):
        draw.text((pad + col * (cell_w + pad) + 6, 10), title, fill=(235, 240, 255, 255))

    dark_bg = (15, 17, 26, 255)
    light_bg = (245, 247, 251, 255)

    for row, fid in enumerate(order):
        spr = ref_idle if fid == "ref_idle" else outputs[fid]
        assert spr is not None
        spr_flip = spr.transpose(Image.Transpose.FLIP_LEFT_RIGHT)
        spr_2x = spr.resize((192, 288), Image.Resampling.NEAREST)
        spr_flip_2x = spr_flip.resize((192, 288), Image.Resampling.NEAREST)
        spec = next((s for s in FRAME_SPECS if s.id == fid), None)
        crop_y = spec.chest_crop_y if spec else 0
        chest = spr.crop((0, crop_y, TARGET_WIDTH, crop_y + CHEST_HEIGHT)).resize(
            (192, CHEST_HEIGHT * 2), Image.Resampling.NEAREST
        )

        y0 = header_h + row * (cell_h + label_h + pad)

        # Col 0: 1x dark centered
        x0 = pad + 0 * (cell_w + pad)
        sheet.paste(Image.new("RGBA", (cell_w, cell_h), dark_bg), (x0, y0))
        sheet.alpha_composite(spr, (x0 + (cell_w - TARGET_WIDTH) // 2, y0 + (cell_h - TARGET_HEIGHT) // 2))

        # Col 1: 1x light centered
        x1 = pad + 1 * (cell_w + pad)
        sheet.paste(Image.new("RGBA", (cell_w, cell_h), light_bg), (x1, y0))
        sheet.alpha_composite(spr, (x1 + (cell_w - TARGET_WIDTH) // 2, y0 + (cell_h - TARGET_HEIGHT) // 2))

        # Col 2: 2x dark
        x2 = pad + 2 * (cell_w + pad)
        sheet.paste(Image.new("RGBA", (cell_w, cell_h), dark_bg), (x2, y0))
        sheet.alpha_composite(spr_2x, (x2, y0))

        # Col 3: 2x light
        x3 = pad + 3 * (cell_w + pad)
        sheet.paste(Image.new("RGBA", (cell_w, cell_h), light_bg), (x3, y0))
        sheet.alpha_composite(spr_2x, (x3, y0))

        # Col 4: 2x mirrored on top + 2x chest crop at bottom (checkerboard)
        x4 = pad + 4 * (cell_w + pad)
        sheet.paste(make_checkerboard(cell_w, cell_h), (x4, y0))
        sheet.alpha_composite(spr_flip_2x, (x4, y0))
        # Draw chest crop in a bordered inset at bottom-right if room or bottom strip
        sheet.paste(Image.new("RGBA", (cell_w, CHEST_HEIGHT * 2), dark_bg), (x4, y0 + cell_h - CHEST_HEIGHT * 2))
        sheet.alpha_composite(chest, (x4, y0 + cell_h - CHEST_HEIGHT * 2))
        draw.line(
            [(x4, y0 + cell_h - CHEST_HEIGHT * 2), (x4 + cell_w - 1, y0 + cell_h - CHEST_HEIGHT * 2)],
            fill=(165, 130, 220, 255),
        )

        # Anchor crosshair on col 2
        anchor = spec.anchor if spec else {"x": 48, "y": 62}
        ax = x2 + int(anchor["x"]) * 2
        ay = y0 + int(anchor["y"]) * 2
        draw.line([(ax - 10, ay), (ax + 10, ay)], fill=(70, 230, 180, 220))
        draw.line([(ax, ay - 10), (ax, ay + 10)], fill=(70, 230, 180, 220))

        draw.text((x0 + 4, y0 + cell_h + 4), f"{fid} ({spec.source if spec else '00_neutral/frame_00'})", fill=(235, 240, 255, 255))

    sheet.save(preview_dir / "preview_1x_2x_sheet.png")

    # 2. Resampling comparison strip (Nearest+alpha128 vs BOX premul+alpha128) for 832x1248 & 960x1440
    comp_ids = ["hold_d0", "hold_d1", "flight_f1", "landing_a1_touchdown", "sit_s0", "sit_s1", "lie_l0"]
    sc = 4
    face_box = (24, 6, 72, 46)
    lie_box = (8, 72, 56, 112)
    fw, fh = (face_box[2] - face_box[0]) * sc, (face_box[3] - face_box[1]) * sc
    comp = Image.new("RGBA", (2 * (fw + pad) + pad, len(comp_ids) * (fh + 22 + pad) + pad), (26, 28, 36, 255))
    cdraw = ImageDraw.Draw(comp)
    bg_l = Image.new("RGBA", (fw, fh), light_bg)
    for r, fid in enumerate(comp_ids):
        spec = next(s for s in FRAME_SPECS if s.id == fid)
        raw = raw_images[spec.source]
        nn_spr = integer_shift_rgba(resize_nearest_clean(raw), *spec.shift)
        bx_spr = integer_shift_rgba(resize_box_premul_clean(raw), *spec.shift)
        box = lie_box if fid == "lie_l0" else face_box
        y0 = pad + r * (fh + 22 + pad)
        for c, (name, spr) in enumerate([("NN+a128", nn_spr), ("BOX+a128", bx_spr)]):
            x0 = pad + c * (fw + pad)
            comp.paste(bg_l, (x0, y0))
            comp.alpha_composite(spr.crop(box).resize((fw, fh), Image.Resampling.NEAREST), (x0, y0))
            cdraw.text((x0 + 2, y0 + fh + 3), f"{fid} {name}", fill=(235, 240, 255, 255))
    comp.save(preview_dir / "resampling_comparison.png")


def process_archive(
    zip_path: Path,
    out_dir: Path,
    ref_idle_path: Path | None = None,
    preview_dir: Path | None = None,
) -> dict[str, Any]:
    out_dir.mkdir(parents=True, exist_ok=True)
    raw_images: dict[str, Image.Image] = {}
    ref_zip_info: dict[str, Any] = {}

    with zipfile.ZipFile(zip_path, "r") as zf:
        for info in zf.infolist():
            if not info.filename.lower().endswith(".png"):
                continue
            data = zf.read(info.filename)
            img = Image.open(io.BytesIO(data))
            img.load()
            base_name = os.path.basename(info.filename)
            if base_name.startswith("frame_13"):
                ref_rgba = img.convert("RGBA")
                verify_sprite(ref_rgba, base_name)
                ref_zip_info = {
                    "source": base_name,
                    "size": list(ref_rgba.size),
                    "bbox": opaque_bbox(ref_rgba),
                    "usedAsIdleReplacement": False,
                }
            else:
                raw_images[base_name] = img

    expected_sources = {spec.source for spec in FRAME_SPECS}
    missing = sorted(expected_sources - set(raw_images.keys()))
    if missing:
        raise FileNotFoundError(f"Missing expected PNG files in ZIP: {missing}")

    outputs: dict[str, Image.Image] = {}
    frames_manifest: dict[str, Any] = {}
    alternates_manifest: dict[str, Any] = {}

    for spec in FRAME_SPECS:
        raw = raw_images[spec.source]
        nn_base = resize_nearest_clean(raw)
        repaired, repaired_counts = repair_skipped_contours(raw, nn_base)
        if spec.face_overlay:
            base_arr = np.array(nn_base, dtype=np.uint8)
            rep_arr = np.array(repaired, dtype=np.uint8)
            eyes_unchanged = np.array_equal(base_arr[27:33, 39:55], rep_arr[27:33, 39:55])
            mouth_unchanged = np.array_equal(base_arr[34:37, 46:50], rep_arr[34:37, 46:50])
            if not (eyes_unchanged and mouth_unchanged):
                raise AssertionError(f"{spec.id}: contour repair altered eye/mouth faceOverlay pixels")
        aligned = integer_shift_rgba(repaired, *spec.shift)
        verify_sprite(aligned, spec.id)

        out_path = out_dir / spec.output_file
        aligned.save(out_path, format="PNG", optimize=True)
        outputs[spec.id] = aligned

        entry = {
            "file": spec.output_file,
            "source": spec.source,
            "sourceSize": [raw.width, raw.height],
            "shift": [spec.shift[0], spec.shift[1]],
            "anchor": spec.anchor,
            "defaultFacing": spec.default_facing,
            "faceOverlay": spec.face_overlay,
            "chestCropY": spec.chest_crop_y,
            "repairedPixels": repaired_counts,
            "bbox": opaque_bbox(aligned),
            "note": spec.note,
        }
        if spec.id == "landing_a1_alt":
            alternates_manifest[spec.id] = entry
        else:
            frames_manifest[spec.id] = entry

    verify_seat_alignment(outputs)

    manifest: dict[str, Any] = {
        "version": 1,
        "canvas": {
            "width": TARGET_WIDTH,
            "height": TARGET_HEIGHT,
            "chestHeight": CHEST_HEIGHT,
        },
        "resampling": "nearest_alpha128_source_contour_repair",
        "reference": ref_zip_info,
        "frames": frames_manifest,
        "sequences": SEQUENCES,
        "alternates": alternates_manifest,
    }

    manifest_path = out_dir / "manifest.json"
    manifest_path.write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")

    ref_idle: Image.Image | None = None
    if ref_idle_path and ref_idle_path.exists():
        ref_idle = Image.open(ref_idle_path).convert("RGBA")

    if preview_dir is not None:
        build_preview_sheets(outputs, raw_images, ref_idle, preview_dir)

    return manifest


def main() -> None:
    parser = argparse.ArgumentParser(description="Process 2D Iris pose archive into 96x144 RGBA sprites.")
    parser.add_argument("--zip", type=Path, required=True, help="Path to source ZIP archive")
    parser.add_argument("--out", type=Path, default=Path("apps/web/public/avatar-2d/poses"), help="Output poses directory")
    parser.add_argument("--ref-idle", type=Path, default=Path("apps/web/public/avatar-2d/00_neutral/frame_00.png"), help="Reference idle frame")
    parser.add_argument("--preview-dir", type=Path, default=None, help="Optional directory to write 1x/2x preview sheets")
    args = parser.parse_args()

    manifest = process_archive(args.zip, args.out, args.ref_idle, args.preview_dir)
    print(
        f"Processed {len(manifest['frames'])} active poses + "
        f"{len(manifest['alternates'])} alternate into {args.out}"
    )


if __name__ == "__main__":
    main()
