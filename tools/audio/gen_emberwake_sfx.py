#!/usr/bin/env python3
"""Generate 16 grimdark Tallow & Iron SFX WAVs for Emberwake.

Outputs 44100 Hz, 16-bit signed PCM mono WAV files into:
  games/emberwake/assets/audio/sfx/

Audio-feel invariants (ENGINE-55 / audio_feel.json):
- Zero leading silence: every sound crosses |sample| >= 0.08 within 1.0 ms (<= 44 samples).
- Clean peak normalization (combat impacts 0.78-0.88, utility/footsteps/UI 0.55-0.65).
- Zero DC offset, zero clipping, smooth 8-15 ms cosine fade-out tail (zero end click).
- 100% deterministic pure-Python synthesis (no external packages required).
"""

from __future__ import annotations

import math
import os
import random
import struct
import wave
from pathlib import Path

SR = 44100
TWO_PI = 2.0 * math.pi


def clamp(x: float, lo: float = -1.0, hi: float = 1.0) -> float:
    return lo if x < lo else (hi if x > hi else x)


def make_buf(duration_ms: float) -> list[float]:
    return [0.0] * int(round(SR * duration_ms / 1000.0))


def add_buf(dst: list[float], src: list[float], gain: float = 1.0, offset_ms: float = 0.0) -> None:
    off = int(round(SR * offset_ms / 1000.0))
    n_dst = len(dst)
    for i, v in enumerate(src):
        idx = i + off
        if 0 <= idx < n_dst:
            dst[idx] += v * gain


def svf_filter(
    samples: list[float],
    mode: str,
    fc_start: float,
    fc_end: float | None = None,
    q: float = 1.0,
    exp_sweep: bool = True,
) -> list[float]:
    """Chamberlin/Cytomic-style state-variable filter with optional frequency sweep."""
    if fc_end is None:
        fc_end = fc_start
    n = len(samples)
    out = [0.0] * n
    ic1 = 0.0
    ic2 = 0.0
    inv_q = 1.0 / max(0.35, q)
    ratio = fc_end / max(1.0, fc_start) if exp_sweep else (fc_end - fc_start)
    for i, v0 in enumerate(samples):
        u = i / max(1, n - 1)
        fc = (fc_start * (ratio**u)) if exp_sweep else (fc_start + ratio * u)
        fc = clamp(fc, 25.0, SR * 0.44)
        g = math.tan(math.pi * fc / SR)
        k = inv_q
        a1 = 1.0 / (1.0 + g * (g + k))
        a2 = g * a1
        a3 = g * a2
        v3 = v0 - ic2
        v1 = a1 * ic1 + a2 * v3
        v2 = ic2 + a2 * ic1 + a3 * v3
        ic1 = 2.0 * v1 - ic1
        ic2 = 2.0 * v2 - ic2
        if mode == "lp":
            out[i] = v2
        elif mode == "bp":
            out[i] = v1
        elif mode == "hp":
            out[i] = v0 - k * v1 - v2
        else:
            raise ValueError(f"unknown filter mode: {mode}")
    return out


def white_noise(n: int, rng: random.Random) -> list[float]:
    return [rng.uniform(-1.0, 1.0) for _ in range(n)]


def add_swept_body(
    buf: list[float],
    f_start: float,
    f_end: float,
    f_tau_ms: float,
    amp_tau_ms: float,
    gain: float,
    offset_ms: float = 0.0,
    drive: float = 1.0,
    phase0: float = 0.35,
) -> None:
    """Add a pitch-dropping percussive body thud with immediate attack."""
    off = int(round(SR * offset_ms / 1000.0))
    f_tau = max(1e-4, f_tau_ms / 1000.0)
    a_tau = max(1e-4, amp_tau_ms / 1000.0)
    phase = phase0
    n = len(buf)
    for i in range(max(0, off), n):
        t = (i - off) / SR
        f = f_end + (f_start - f_end) * math.exp(-t / f_tau)
        env = math.exp(-t / a_tau)
        if env < 1e-5:
            break
        val = math.sin(phase)
        if drive > 1.0:
            val = math.tanh(val * drive) / math.tanh(drive)
        buf[i] += val * env * gain
        phase += TWO_PI * f / SR


def add_modal_bank(
    buf: list[float],
    modes: list[tuple[float, float, float]],
    offset_ms: float = 0.0,
    gain: float = 1.0,
    pitch_drop_pct: float = 0.0,
    pitch_tau_ms: float = 12.0,
    rng: random.Random | None = None,
    cosine_onset: bool = False,
) -> None:
    """Add damped metallic/woody modal oscillators: (freq_hz, amp, decay_tau_ms)."""
    off = int(round(SR * offset_ms / 1000.0))
    n = len(buf)
    p_tau = max(1e-4, pitch_tau_ms / 1000.0)
    for idx, (freq, amp, tau_ms) in enumerate(modes):
        tau = max(1e-4, tau_ms / 1000.0)
        if cosine_onset:
            # Start near peak cosine/half-quadrant for crisp physical strike at sample 0
            phase = 0.5 * math.pi * (1 if idx % 2 == 0 else -1)
        elif rng is not None:
            phase = rng.uniform(0.0, TWO_PI)
        else:
            phase = 0.4 + 0.9 * idx
        for i in range(max(0, off), n):
            t = (i - off) / SR
            env = math.exp(-t / tau)
            if env < 1e-5:
                break
            f = freq * (1.0 + pitch_drop_pct * math.exp(-t / p_tau))
            buf[i] += math.sin(phase) * env * amp * gain
            phase += TWO_PI * f / SR


def add_snap_transient(
    buf: list[float],
    rng: random.Random,
    offset_ms: float = 0.0,
    gain: float = 0.5,
    fc_low: float = 1800.0,
    fc_high: float = 4200.0,
    tau_ms: float = 2.4,
) -> None:
    """Immediate crisp physical contact transient starting at sample 0 of offset."""
    n = min(len(buf), int(round(SR * max(tau_ms * 7.0, 12.0) / 1000.0)))
    raw = white_noise(n, rng)
    # Seed sample 0-3 with coherent physical strike energy so onset is guaranteed immediate
    raw[0] = 1.0
    if n > 1:
        raw[1] = 0.72
    if n > 2:
        raw[2] = -0.55
    if n > 3:
        raw[3] = 0.40
    filt = svf_filter(raw, "bp", fc_high, fc_low, q=1.1, exp_sweep=True)
    tau = max(1e-4, tau_ms / 1000.0)
    for i in range(n):
        t = i / SR
        filt[i] *= math.exp(-t / tau)
    # Normalize transient peak to 1.0 before scaling by gain
    pk = max((abs(x) for x in filt), default=1.0)
    if pk > 1e-9:
        inv = gain / pk
        add_buf(buf, filt, gain=inv, offset_ms=offset_ms)


def add_micro_room(buf: list[float], taps: list[tuple[float, float]], lp_hz: float = 2400.0) -> list[float]:
    """Add subtle short physical reflections (vault/iron/stone body)."""
    wet = [0.0] * len(buf)
    for delay_ms, g in taps:
        add_buf(wet, buf, gain=g, offset_ms=delay_ms)
    wet = svf_filter(wet, "lp", lp_hz, lp_hz * 0.75, q=0.75)
    return [a + b for a, b in zip(buf, wet)]


def finalize(
    buf: list[float],
    target_peak: float,
    fade_out_ms: float = 10.0,
    soft_clip: float = 0.0,
    fade_in_ms: float = 0.30,
) -> list[float]:
    """DC-block, optional gentle saturation, micro fade-in & cosine fade-out, peak normalize."""
    n = len(buf)
    if n == 0:
        return buf

    # 1-pole DC blocker (~24 Hz corner)
    r = 0.9965
    dc_clean = [0.0] * n
    prev_x = 0.0
    prev_y = 0.0
    for i, x in enumerate(buf):
        y = x - prev_x + r * prev_y
        dc_clean[i] = y
        prev_x = x
        prev_y = y

    if soft_clip > 0.0:
        scale = 1.0 + soft_clip
        inv_tanh = 1.0 / math.tanh(scale)
        dc_clean = [math.tanh(x * scale) * inv_tanh for x in dc_clean]

    # Build window (micro cosine fade-in to prevent sample-0 click + smooth cosine fade-out)
    win = [1.0] * n
    in_n = min(n // 8, max(2, int(round(SR * fade_in_ms / 1000.0))))
    for k in range(in_n):
        u = k / in_n
        win[k] = 0.5 * (1.0 - math.cos(math.pi * u))
    out_n = min(n // 3, int(round(SR * fade_out_ms / 1000.0)))
    if out_n > 1:
        start = n - out_n
        for k in range(out_n):
            u = k / (out_n - 1)
            win[start + k] *= 0.5 * (1.0 + math.cos(math.pi * u))
        win[-1] = 0.0

    # Apply window
    out = [x * w for x, w in zip(dc_clean, win)]

    # Exact zero-DC correction weighted by the window (keeps out[0] == 0 and out[-1] == 0!)
    w_sum = sum(win)
    if w_sum > 1e-9:
        dc_adj = sum(out) / w_sum
        out = [x - dc_adj * w for x, w in zip(out, win)]

    # Peak normalize
    peak = max((abs(x) for x in out), default=0.0)
    if peak > 1e-9:
        g = target_peak / peak
        out = [clamp(x * g, -0.98, 0.98) for x in out]

    return out


# ---------------------------------------------------------------------------
# 16 Grimdark Tallow & Iron SFX Generators
# ---------------------------------------------------------------------------


def gen_hit(rng: random.Random) -> list[float]:
    """~170ms: heavy iron-on-leather/bone cleaving impact."""
    buf = make_buf(170.0)
    # Sharp transient snap at t=0ms
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.72, fc_low=1600.0, fc_high=4400.0, tau_ms=2.2)
    # Punchy 95 -> 42 Hz body thud
    add_swept_body(buf, 95.0, 42.0, f_tau_ms=24.0, amp_tau_ms=44.0, gain=0.88, drive=1.55, phase0=0.45)
    # Secondary bone/rib knock
    add_swept_body(buf, 235.0, 118.0, f_tau_ms=11.0, amp_tau_ms=18.0, gain=0.42, drive=1.25, phase0=0.9)
    # Inharmonic metallic blade partial resonance
    add_modal_bank(
        buf,
        [
            (615.0, 0.24, 34.0),
            (1185.0, 0.19, 44.0),
            (1940.0, 0.14, 36.0),
            (2890.0, 0.09, 24.0),
            (4120.0, 0.06, 14.0),
        ],
        offset_ms=0.0,
        gain=0.68,
        pitch_drop_pct=0.025,
        pitch_tau_ms=8.0,
        cosine_onset=True,
    )
    # Filtered leather/flesh noise burst
    n_len = int(SR * 0.095)
    noise = svf_filter(white_noise(n_len, rng), "bp", 1550.0, 290.0, q=1.15)
    for i in range(n_len):
        t = i / SR
        noise[i] *= math.exp(-t / 0.026) * 0.44
    add_buf(buf, noise, offset_ms=0.0)

    buf = add_micro_room(buf, [(4.8, 0.14), (10.5, 0.08)], lp_hz=2000.0)
    return finalize(buf, target_peak=0.85, fade_out_ms=12.0, soft_clip=0.35)


def gen_crit(rng: random.Random) -> list[float]:
    """~280ms: devastating armor-rending steel crunch."""
    buf = make_buf(280.0)
    # Bright steel chime transient at t=0ms
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.85, fc_low=2400.0, fc_high=6200.0, tau_ms=2.8)
    add_modal_bank(
        buf,
        [
            (3420.0, 0.26, 22.0),
            (5180.0, 0.18, 16.0),
            (6640.0, 0.11, 11.0),
        ],
        offset_ms=0.0,
        gain=0.65,
        cosine_onset=True,
    )
    # Sub-bass 110 -> 34 Hz slam
    add_swept_body(buf, 110.0, 34.0, f_tau_ms=30.0, amp_tau_ms=78.0, gain=0.95, drive=1.8, phase0=0.45)
    # Double-layered metallic clang (t=0ms + t=15ms shearing bite)
    clang_modes = [
        (248.0, 0.26, 135.0),
        (418.0, 0.24, 115.0),
        (792.0, 0.22, 95.0),
        (1345.0, 0.19, 82.0),
        (2120.0, 0.15, 68.0),
        (3195.0, 0.10, 44.0),
    ]
    add_modal_bank(buf, clang_modes, offset_ms=0.0, gain=0.62, pitch_drop_pct=0.03, pitch_tau_ms=10.0, cosine_onset=True)
    # Second sheared armor layer slightly detuned
    clang_modes2 = [(f * 1.037, a * 0.78, tau * 0.85) for (f, a, tau) in clang_modes]
    add_modal_bank(buf, clang_modes2, offset_ms=15.0, gain=0.58, pitch_drop_pct=0.02, pitch_tau_ms=9.0, rng=rng)
    add_snap_transient(buf, rng, offset_ms=15.0, gain=0.46, fc_low=1400.0, fc_high=3900.0, tau_ms=3.2)

    # Armor-rending crunch noise burst
    n_len = int(SR * 0.13)
    raw = white_noise(n_len, rng)
    crunch = svf_filter(raw, "bp", 2500.0, 520.0, q=1.0)
    for i in range(n_len):
        t = i / SR
        # Micro-stutter envelope for jagged mail/plate tear
        grit = 0.65 + 0.35 * math.sin(TWO_PI * 118.0 * t)
        crunch[i] *= math.exp(-t / 0.038) * grit * 0.42
    add_buf(buf, crunch, offset_ms=4.0)

    # Ringing dark iron tail
    add_modal_bank(
        buf,
        [
            (182.0, 0.18, 170.0),
            (532.0, 0.14, 145.0),
            (918.0, 0.11, 125.0),
            (1485.0, 0.08, 105.0),
        ],
        offset_ms=6.0,
        gain=0.48,
        rng=rng,
    )

    buf = add_micro_room(buf, [(5.5, 0.16), (13.0, 0.10), (22.0, 0.05)], lp_hz=2600.0)
    return finalize(buf, target_peak=0.88, fade_out_ms=15.0, soft_clip=0.42)


def gen_break(rng: random.Random) -> list[float]:
    """~310ms: poise/guard shatter — fracture crack, cascading iron rattle, stagger drop."""
    buf = make_buf(310.0)
    # Sharp metallic fracture crack at t=0ms
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.86, fc_low=2000.0, fc_high=5800.0, tau_ms=2.4)
    add_modal_bank(
        buf,
        [
            (1840.0, 0.28, 28.0),
            (2960.0, 0.24, 22.0),
            (4340.0, 0.16, 16.0),
            (920.0, 0.22, 42.0),
        ],
        offset_ms=0.0,
        gain=0.72,
        pitch_drop_pct=0.05,
        pitch_tau_ms=7.0,
        cosine_onset=True,
    )
    # Low heavy stagger drop
    add_swept_body(buf, 88.0, 32.0, f_tau_ms=40.0, amp_tau_ms=92.0, gain=0.86, offset_ms=2.0, drive=1.55, phase0=0.45)

    # Cascading iron buckle/chain rattle bursts
    rattles = [
        (18.0, 0.62, 1.00),
        (43.0, 0.54, 1.14),
        (72.0, 0.44, 0.92),
        (106.0, 0.34, 1.23),
        (144.0, 0.24, 1.07),
        (184.0, 0.15, 0.96),
    ]
    for t_ms, g, pitch in rattles:
        add_snap_transient(buf, rng, offset_ms=t_ms, gain=0.34 * g, fc_low=1700.0 * pitch, fc_high=4800.0 * pitch, tau_ms=2.6)
        add_modal_bank(
            buf,
            [
                (1360.0 * pitch, 0.22, 26.0),
                (2290.0 * pitch, 0.19, 22.0),
                (3610.0 * pitch, 0.15, 18.0),
                (4980.0 * pitch, 0.10, 12.0),
            ],
            offset_ms=t_ms,
            gain=0.55 * g,
            rng=rng,
        )

    # Secondary plate-collapse clatter noise
    n_len = int(SR * 0.18)
    clatter = svf_filter(white_noise(n_len, rng), "bp", 3100.0, 850.0, q=1.2)
    for i in range(n_len):
        t = i / SR
        clatter[i] *= math.exp(-t / 0.055) * 0.25
    add_buf(buf, clatter, offset_ms=10.0)

    buf = add_micro_room(buf, [(6.2, 0.15), (14.5, 0.09)], lp_hz=2800.0)
    return finalize(buf, target_peak=0.86, fade_out_ms=15.0, soft_clip=0.30)


def gen_miss(rng: random.Random) -> list[float]:
    """~150ms: crisp polearm/blade air-slicing whoosh starting immediately at t=0ms."""
    buf = make_buf(150.0)
    n = len(buf)
    # Immediate crisp blade-edge air shear onset at t=0ms (ensures < 1ms onset)
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.34, fc_low=1500.0, fc_high=2600.0, tau_ms=5.5)

    # Primary polearm shaft wind sweep: 1800 -> 480 Hz
    raw1 = white_noise(n, rng)
    raw1[0] = 0.85
    raw1[1] = -0.65
    whoosh1 = svf_filter(raw1, "bp", 1800.0, 480.0, q=2.1, exp_sweep=True)

    # Secondary steel-edge whistle sweep: 2850 -> 780 Hz
    raw2 = white_noise(n, rng)
    whoosh2 = svf_filter(raw2, "bp", 2850.0, 780.0, q=3.4, exp_sweep=True)

    # Soft low air displacement body
    raw3 = white_noise(n, rng)
    whoosh3 = svf_filter(raw3, "lp", 520.0, 210.0, q=0.9, exp_sweep=True)

    for i in range(n):
        t = i / SR
        # Immediate energy at t=0, peaking cleanly around 18ms, decaying to 150ms
        env1 = (0.35 + 0.65 * (1.0 - math.exp(-t / 0.008))) * math.exp(-t / 0.044)
        env2 = (0.28 + 0.72 * (1.0 - math.exp(-t / 0.006))) * math.exp(-t / 0.032)
        env3 = (0.20 + 0.80 * (1.0 - math.exp(-t / 0.012))) * math.exp(-t / 0.052)
        buf[i] += whoosh1[i] * env1 * 0.92 + whoosh2[i] * env2 * 0.45 + whoosh3[i] * env3 * 0.32

    return finalize(buf, target_peak=0.76, fade_out_ms=14.0, soft_clip=0.10)


def gen_mitigated(rng: random.Random) -> list[float]:
    """~160ms: glancing iron-on-iron ricochet (1650/2480/3710 Hz inharmonic bell modes)."""
    buf = make_buf(160.0)
    # Sharp glancing steel contact tick at t=0ms
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.68, fc_low=2200.0, fc_high=5600.0, tau_ms=1.8)
    # Crisp high metallic clink — 1650 / 2480 / 3710 Hz inharmonic bell modes
    add_modal_bank(
        buf,
        [
            (1650.0, 0.36, 48.0),
            (2480.0, 0.30, 38.0),
            (3710.0, 0.22, 26.0),
            (5190.0, 0.11, 14.0),
            (1672.0, 0.12, 42.0),  # slight double-mode shimmer of plate steel
        ],
        offset_ms=0.0,
        gain=0.82,
        pitch_drop_pct=0.022,
        pitch_tau_ms=5.0,
        cosine_onset=True,
    )
    # Tight iron plate body knock so it sounds forged, not thin
    add_swept_body(buf, 420.0, 265.0, f_tau_ms=8.0, amp_tau_ms=15.0, gain=0.26, drive=1.1, phase0=0.8)

    buf = add_micro_room(buf, [(4.2, 0.12), (9.8, 0.06)], lp_hz=3600.0)
    return finalize(buf, target_peak=0.80, fade_out_ms=12.0, soft_clip=0.15)


def gen_defend(rng: random.Random) -> list[float]:
    """~210ms: heavy steel buckler/halberd brace lock (double-click clack t=0ms + t=35ms + low iron resonance)."""
    buf = make_buf(210.0)
    # Clack 1 at t=0ms: buckler/haft engagement
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.70, fc_low=1300.0, fc_high=3600.0, tau_ms=2.2)
    add_swept_body(buf, 148.0, 74.0, f_tau_ms=12.0, amp_tau_ms=22.0, gain=0.58, offset_ms=0.0, drive=1.35, phase0=0.55)
    add_modal_bank(
        buf,
        [
            (545.0, 0.25, 24.0),
            (1195.0, 0.20, 20.0),
            (2180.0, 0.14, 15.0),
            (3240.0, 0.08, 10.0),
        ],
        offset_ms=0.0,
        gain=0.66,
        cosine_onset=True,
    )

    # Clack 2 at t=35ms: heavy brace lock seat
    add_snap_transient(buf, rng, offset_ms=35.0, gain=0.76, fc_low=1100.0, fc_high=3100.0, tau_ms=2.5)
    add_swept_body(buf, 128.0, 62.0, f_tau_ms=18.0, amp_tau_ms=42.0, gain=0.74, offset_ms=35.0, drive=1.45, phase0=0.55)
    add_modal_bank(
        buf,
        [
            (462.0, 0.28, 48.0),
            (985.0, 0.22, 38.0),
            (1860.0, 0.15, 28.0),
            (2910.0, 0.09, 18.0),
        ],
        offset_ms=35.0,
        gain=0.70,
        pitch_drop_pct=0.015,
        pitch_tau_ms=8.0,
        rng=rng,
    )

    # Low iron stance resonance
    add_modal_bank(
        buf,
        [
            (164.0, 0.24, 95.0),
            (296.0, 0.16, 78.0),
            (488.0, 0.10, 64.0),
        ],
        offset_ms=35.0,
        gain=0.55,
        rng=rng,
    )

    buf = add_micro_room(buf, [(5.0, 0.13), (11.5, 0.07)], lp_hz=2200.0)
    return finalize(buf, target_peak=0.80, fade_out_ms=14.0, soft_clip=0.25)


def gen_heal(rng: random.Random) -> list[float]:
    """~340ms: grimdark apothecary/censer restoration (warm muted bronze D4+A4+E5 + ember breath)."""
    buf = make_buf(340.0)
    n = len(buf)
    # Immediate muted bronze clapper tap at t=0ms (ensures crisp onset < 1ms without harshness)
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.32, fc_low=520.0, fc_high=1350.0, tau_ms=4.5)

    # Warm muted bronze censer chime: D4 (293.66), A4 (440.0), E5 (659.25) + grounding D3 (146.83)
    chime = [0.0] * n
    add_modal_bank(
        chime,
        [
            (146.83, 0.24, 185.0),  # D3 grounding body
            (293.66, 0.36, 175.0),  # D4
            (295.10, 0.12, 160.0),  # gentle bronze beating
            (440.00, 0.28, 155.0),  # A4
            (441.80, 0.09, 140.0),
            (659.25, 0.18, 130.0),  # E5
            (812.00, 0.06, 75.0),   # faint bronze inharmonic partial (2.76 * D4)
            (1174.66, 0.04, 48.0),  # muted upper glow
        ],
        offset_ms=0.0,
        gain=0.85,
        cosine_onset=True,
    )
    # Low-pass the chime so it stays grounded, warm, and atmospheric (not arcade bright)
    chime = svf_filter(chime, "lp", 1500.0, 760.0, q=0.75)
    add_buf(buf, chime, gain=0.92)

    # Soft ember breath noise (warm censer draft)
    breath = svf_filter(white_noise(n, rng), "bp", 920.0, 520.0, q=1.5)
    for i in range(n):
        t = i / SR
        env = (0.25 + 0.75 * (1.0 - math.exp(-t / 0.025))) * math.exp(-t / 0.115)
        buf[i] += breath[i] * env * 0.22

    buf = add_micro_room(buf, [(9.0, 0.14), (19.5, 0.09), (32.0, 0.05)], lp_hz=1350.0)
    return finalize(buf, target_peak=0.76, fade_out_ms=15.0, soft_clip=0.10)


def gen_buff(rng: random.Random) -> list[float]:
    """~280ms: resolute iron stance/focus swell (leather strap pull transient + deep low-fifth brass/iron hum)."""
    buf = make_buf(280.0)
    n = len(buf)
    # Crisp leather strap pull + gauntlet buckle transient at t=0ms
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.58, fc_low=750.0, fc_high=2400.0, tau_ms=4.0)
    strap_len = int(SR * 0.065)
    strap = svf_filter(white_noise(strap_len, rng), "bp", 680.0, 1450.0, q=1.8)
    for i in range(strap_len):
        t = i / SR
        strap[i] *= math.exp(-t / 0.022) * 0.34
    add_buf(buf, strap, offset_ms=0.0)

    # Deep warm low-fifth brass/iron hum (D2 + A2 + D3 + A3 + F#3 faint iron fifth/octave)
    hum = [0.0] * n
    freqs = [
        (73.42, 0.34),   # D2
        (110.00, 0.30),  # A2 (fifth)
        (146.83, 0.28),  # D3
        (220.00, 0.22),  # A3
        (293.66, 0.12),  # D4
        (330.00, 0.08),  # E4/brass overtone
        (440.00, 0.05),  # A4
    ]
    for idx, (f, a) in enumerate(freqs):
        ph = 0.5 * math.pi if idx < 3 else 0.7 * idx
        for i in range(n):
            t = i / SR
            # Immediate grounded base + resolute swell peaking ~65ms then settling
            swell = (0.38 + 0.62 * (1.0 - math.exp(-t / 0.032))) * math.exp(-max(0.0, t - 0.055) / 0.115)
            # Subtle rich brassy odd harmonic via soft tanh
            s = math.sin(ph) + 0.25 * math.sin(2.0 * ph) + 0.12 * math.sin(3.0 * ph)
            hum[i] += s * a * swell
            ph += TWO_PI * f / SR
    hum = [math.tanh(x * 1.35) for x in hum]
    hum = svf_filter(hum, "lp", 960.0, 440.0, q=0.95)
    add_buf(buf, hum, gain=0.88)

    buf = add_micro_room(buf, [(7.5, 0.13), (16.0, 0.07)], lp_hz=1500.0)
    return finalize(buf, target_peak=0.78, fade_out_ms=15.0, soft_clip=0.18)


def gen_debuff(rng: random.Random) -> list[float]:
    """~300ms: eerie caustic/marrow affliction (dissonant minor-second resonance + vitriol hiss + bone rattle)."""
    buf = make_buf(300.0)
    n = len(buf)
    # Sharp marrow/caustic strike onset at t=0ms
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.60, fc_low=1100.0, fc_high=3400.0, tau_ms=3.0)

    # Dissonant minor-second dark resonance (C#3 138.59 + D3 146.83 + G#3 207.65 + A3 220.0)
    drone = [0.0] * n
    add_modal_bank(
        drone,
        [
            (138.59, 0.30, 170.0),
            (146.83, 0.30, 175.0),
            (207.65, 0.20, 145.0),
            (220.00, 0.20, 140.0),
            (415.30, 0.11, 95.0),
            (440.00, 0.11, 90.0),
        ],
        offset_ms=0.0,
        gain=0.75,
        pitch_drop_pct=0.04,
        pitch_tau_ms=65.0,
        cosine_onset=True,
    )
    drone = [math.tanh(x * 1.6) for x in drone]
    drone = svf_filter(drone, "lp", 1150.0, 520.0, q=1.1)
    add_buf(buf, drone, gain=0.78)

    # Filtered vitriol/acid hiss with caustic sputter modulation
    hiss = svf_filter(white_noise(n, rng), "bp", 2900.0, 1150.0, q=1.7)
    for i in range(n):
        t = i / SR
        sputter = 0.65 + 0.35 * math.sin(TWO_PI * 73.0 * t + 0.9 * math.sin(TWO_PI * 19.0 * t))
        env = (0.45 + 0.55 * (1.0 - math.exp(-t / 0.012))) * math.exp(-t / 0.105)
        buf[i] += hiss[i] * env * sputter * 0.42

    # Subtle dry bone rattle taps
    for t_ms, g, fscale in [(34.0, 0.48, 1.0), (82.0, 0.36, 1.15), (128.0, 0.24, 0.92)]:
        add_snap_transient(buf, rng, offset_ms=t_ms, gain=0.28 * g, fc_low=1150.0 * fscale, fc_high=2450.0 * fscale, tau_ms=2.2)
        add_modal_bank(
            buf,
            [(980.0 * fscale, 0.18, 12.0), (1740.0 * fscale, 0.14, 9.0)],
            offset_ms=t_ms,
            gain=0.42 * g,
            rng=rng,
        )

    buf = add_micro_room(buf, [(7.0, 0.13), (17.0, 0.08)], lp_hz=1900.0)
    return finalize(buf, target_peak=0.78, fade_out_ms=15.0, soft_clip=0.25)


def gen_defeat(rng: random.Random) -> list[float]:
    """~520ms: fallen armored body thud + deep distant Sunk Ward cast-iron bell toll (110 Hz + inharmonic partials)."""
    buf = make_buf(520.0)
    n = len(buf)
    # Fallen armored body heavy thud at t=0ms
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.65, fc_low=750.0, fc_high=2600.0, tau_ms=3.2)
    add_swept_body(buf, 92.0, 30.0, f_tau_ms=36.0, amp_tau_ms=110.0, gain=0.95, offset_ms=0.0, drive=1.7, phase0=0.45)

    # Armor settle clatter (t=0ms, t=46ms, t=98ms)
    for t_ms, g in [(0.0, 0.65), (46.0, 0.40), (98.0, 0.22)]:
        add_snap_transient(buf, rng, offset_ms=t_ms, gain=0.30 * g, fc_low=1100.0, fc_high=3200.0, tau_ms=3.5)
        add_modal_bank(
            buf,
            [(520.0, 0.18, 30.0), (1140.0, 0.14, 24.0), (2080.0, 0.10, 18.0)],
            offset_ms=t_ms,
            gain=0.44 * g,
            rng=rng,
        )

    # Deep distant Sunk Ward cast-iron bell toll (110 Hz fundamental + dark minor-third hum & inharmonic partials)
    bell = [0.0] * n
    add_modal_bank(
        bell,
        [
            (55.0, 0.22, 340.0),    # sub-hum
            (110.0, 0.42, 320.0),   # 110 Hz fundamental
            (130.6, 0.26, 280.0),   # dark minor-third tierce partial
            (166.1, 0.18, 230.0),   # fifth partial
            (222.4, 0.20, 195.0),   # nominal octave (slightly sharp cast iron)
            (301.8, 0.13, 145.0),   # inharmonic bell partial
            (398.5, 0.08, 105.0),
            (534.0, 0.05, 70.0),
        ],
        offset_ms=0.0,
        gain=0.82,
        pitch_drop_pct=0.012,
        pitch_tau_ms=25.0,
        cosine_onset=True,
    )
    # Distant damp fog-muffled low-pass on bell
    bell = svf_filter(bell, "lp", 980.0, 420.0, q=0.8)
    add_buf(buf, bell, gain=0.85)

    buf = add_micro_room(buf, [(11.0, 0.16), (24.0, 0.10), (41.0, 0.06)], lp_hz=1200.0)
    return finalize(buf, target_peak=0.85, fade_out_ms=15.0, soft_clip=0.30)


def gen_move_step(rng: random.Random) -> list[float]:
    """~95ms: crisp wet-cobblestone iron-shod tactical boot step."""
    buf = make_buf(95.0)
    # Immediate stone grit + iron hobnail click at t=0ms
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.72, fc_low=1900.0, fc_high=4600.0, tau_ms=2.0)
    # Damped boot heel thud
    add_swept_body(buf, 155.0, 62.0, f_tau_ms=11.0, amp_tau_ms=18.0, gain=0.78, offset_ms=0.0, drive=1.25, phase0=0.5)
    # Subtle iron heel-plate stone tap
    add_modal_bank(
        buf,
        [(1420.0, 0.16, 10.0), (2640.0, 0.11, 7.5)],
        offset_ms=0.0,
        gain=0.48,
        cosine_onset=True,
    )
    # Wet cobblestone grit scuff + tiny toe settle at 24ms
    n_len = int(SR * 0.055)
    grit = svf_filter(white_noise(n_len, rng), "bp", 2300.0, 880.0, q=1.1)
    for i in range(n_len):
        t = i / SR
        grit[i] *= math.exp(-t / 0.014) * 0.34
    add_buf(buf, grit, offset_ms=2.0)
    add_snap_transient(buf, rng, offset_ms=24.0, gain=0.24, fc_low=1100.0, fc_high=2600.0, tau_ms=3.0)

    return finalize(buf, target_peak=0.62, fade_out_ms=10.0, soft_clip=0.15)


def gen_map_step(rng: random.Random) -> list[float]:
    """~105ms: subtle damp iron-slate street footstep with soft stone tap (immediate onset at t=0ms)."""
    buf = make_buf(105.0)
    # Immediate damp slate tap at t=0ms (darker than combat boot step, non-fatiguing)
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.52, fc_low=950.0, fc_high=2150.0, tau_ms=2.6)
    # Dark damped heel thud
    add_swept_body(buf, 132.0, 56.0, f_tau_ms=12.0, amp_tau_ms=20.0, gain=0.80, offset_ms=0.0, drive=1.15, phase0=0.55)
    # Soft toe-roll tap at 28ms
    add_snap_transient(buf, rng, offset_ms=28.0, gain=0.28, fc_low=750.0, fc_high=1650.0, tau_ms=3.2)
    add_swept_body(buf, 118.0, 58.0, f_tau_ms=10.0, amp_tau_ms=16.0, gain=0.32, offset_ms=28.0, phase0=0.6)
    # Damp slate grit whisper
    n_len = int(SR * 0.062)
    grit = svf_filter(white_noise(n_len, rng), "lp", 1550.0, 720.0, q=0.8)
    for i in range(n_len):
        t = i / SR
        grit[i] *= math.exp(-t / 0.018) * 0.24
    add_buf(buf, grit, offset_ms=1.0)

    return finalize(buf, target_peak=0.56, fade_out_ms=11.0, soft_clip=0.10)


def gen_ui_click(rng: random.Random) -> list[float]:
    """~48ms: crisp mechanical forged-iron latch tick (short, clean, zero harshness, immediate onset)."""
    buf = make_buf(48.0)
    # Immediate forged-iron latch tick
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.70, fc_low=1350.0, fc_high=3100.0, tau_ms=1.5)
    # Clean dark-iron latch resonance
    add_modal_bank(
        buf,
        [
            (780.0, 0.28, 7.5),
            (1640.0, 0.20, 5.5),
            (2580.0, 0.11, 3.8),
        ],
        offset_ms=0.0,
        gain=0.72,
        cosine_onset=True,
    )
    # Tiny mechanical seat weight
    add_swept_body(buf, 220.0, 125.0, f_tau_ms=5.0, amp_tau_ms=7.0, gain=0.35, offset_ms=0.0, phase0=0.65)
    return finalize(buf, target_peak=0.58, fade_out_ms=8.0, soft_clip=0.10)


def gen_ui_confirm(rng: random.Random) -> list[float]:
    """~110ms: weighty brass-and-iron seal clack + subtle warm low-bronze ping."""
    buf = make_buf(110.0)
    # Weighty iron seal clack at t=0ms
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.66, fc_low=1100.0, fc_high=2800.0, tau_ms=2.0)
    add_swept_body(buf, 175.0, 92.0, f_tau_ms=10.0, amp_tau_ms=16.0, gain=0.52, offset_ms=0.0, drive=1.2, phase0=0.55)
    add_modal_bank(
        buf,
        [
            (320.0, 0.24, 16.0),
            (760.0, 0.18, 14.0),
            (1510.0, 0.12, 11.0),
        ],
        offset_ms=0.0,
        gain=0.65,
        cosine_onset=True,
    )
    # Secondary latch catch + subtle warm low-bronze ping at t=18ms
    add_snap_transient(buf, rng, offset_ms=18.0, gain=0.34, fc_low=950.0, fc_high=2200.0, tau_ms=2.2)
    ping = [0.0] * len(buf)
    add_modal_bank(
        ping,
        [
            (329.63, 0.34, 42.0),  # E4 warm bronze
            (493.88, 0.24, 34.0),  # B4 fifth
            (659.25, 0.14, 26.0),  # E5
            (912.00, 0.06, 16.0),  # bronze overtone
        ],
        offset_ms=18.0,
        gain=0.72,
        cosine_onset=True,
    )
    ping = svf_filter(ping, "lp", 1650.0, 950.0, q=0.75)
    add_buf(buf, ping, gain=0.76)

    return finalize(buf, target_peak=0.62, fade_out_ms=12.0, soft_clip=0.10)


def gen_ui_back(rng: random.Random) -> list[float]:
    """~80ms: muted dark wood/leather closure thud (descending soft pitch)."""
    buf = make_buf(80.0)
    # Soft muted leather/wood touch onset at t=0ms
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.48, fc_low=520.0, fc_high=1350.0, tau_ms=2.8)
    # Descending dark wood-box closure thud
    add_swept_body(buf, 205.0, 102.0, f_tau_ms=18.0, amp_tau_ms=20.0, gain=0.88, offset_ms=0.0, drive=1.15, phase0=0.55)
    add_swept_body(buf, 410.0, 245.0, f_tau_ms=14.0, amp_tau_ms=14.0, gain=0.36, offset_ms=0.0, phase0=0.8)
    # Subtle muted wood cavity tap
    wood = [0.0] * len(buf)
    add_modal_bank(
        wood,
        [(315.0, 0.22, 16.0), (590.0, 0.12, 11.0)],
        offset_ms=0.0,
        gain=0.55,
        pitch_drop_pct=0.08,
        pitch_tau_ms=14.0,
        cosine_onset=True,
    )
    wood = svf_filter(wood, "lp", 1050.0, 580.0, q=0.8)
    add_buf(buf, wood, gain=0.72)

    return finalize(buf, target_peak=0.58, fade_out_ms=10.0, soft_clip=0.10)


def gen_ui_error(rng: random.Random) -> list[float]:
    """~150ms: dull low iron deadbolt thunk (two tight low mechanical knocks)."""
    buf = make_buf(150.0)
    # Knock 1 at t=0ms
    add_snap_transient(buf, rng, offset_ms=0.0, gain=0.54, fc_low=550.0, fc_high=1550.0, tau_ms=2.5)
    add_swept_body(buf, 136.0, 68.0, f_tau_ms=14.0, amp_tau_ms=22.0, gain=0.82, offset_ms=0.0, drive=1.35, phase0=0.55)
    add_modal_bank(
        buf,
        [(278.0, 0.24, 18.0), (438.0, 0.16, 14.0), (720.0, 0.10, 10.0)],
        offset_ms=0.0,
        gain=0.60,
        cosine_onset=True,
    )

    # Knock 2 at t=62ms (slightly lower, heavier deadbolt stop)
    add_snap_transient(buf, rng, offset_ms=62.0, gain=0.56, fc_low=480.0, fc_high=1350.0, tau_ms=2.8)
    add_swept_body(buf, 116.0, 56.0, f_tau_ms=16.0, amp_tau_ms=26.0, gain=0.88, offset_ms=62.0, drive=1.40, phase0=0.55)
    add_modal_bank(
        buf,
        [(236.0, 0.26, 22.0), (384.0, 0.17, 16.0), (635.0, 0.10, 12.0)],
        offset_ms=62.0,
        gain=0.62,
        cosine_onset=True,
    )

    buf = svf_filter(buf, "lp", 2100.0, 1450.0, q=0.75)
    return finalize(buf, target_peak=0.63, fade_out_ms=12.0, soft_clip=0.15)


GENERATORS = [
    ("hit", 101, gen_hit),
    ("crit", 102, gen_crit),
    ("break", 103, gen_break),
    ("miss", 104, gen_miss),
    ("mitigated", 105, gen_mitigated),
    ("defend", 106, gen_defend),
    ("heal", 107, gen_heal),
    ("buff", 108, gen_buff),
    ("debuff", 109, gen_debuff),
    ("defeat", 110, gen_defeat),
    ("move_step", 111, gen_move_step),
    ("map_step", 112, gen_map_step),
    ("ui_click", 113, gen_ui_click),
    ("ui_confirm", 114, gen_ui_confirm),
    ("ui_back", 115, gen_ui_back),
    ("ui_error", 116, gen_ui_error),
]


def write_wav(path: Path, samples: list[float]) -> None:
    pcm = [int(round(clamp(x, -1.0, 1.0) * 32767.0)) for x in samples]
    data = struct.pack(f"<{len(pcm)}h", *pcm)
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(SR)
        wf.writeframes(data)


def analyze_wav(path: Path) -> dict[str, float | int]:
    with wave.open(str(path), "rb") as wf:
        ch = wf.getnchannels()
        sw = wf.getsampwidth()
        sr = wf.getframerate()
        n = wf.getnframes()
        raw = wf.readframes(n)
    assert ch == 1 and sw == 2 and sr == SR, f"Unexpected WAV format in {path}: {ch}ch {sw*8}b {sr}Hz"
    vals = [s / 32767.0 for s in struct.unpack(f"<{n}h", raw)]
    peak = max(abs(x) for x in vals)
    rms = math.sqrt(sum(x * x for x in vals) / n)
    dc = sum(vals) / n
    tail_abs = abs(vals[-1])
    onset_idx = next((i for i, x in enumerate(vals) if abs(x) >= 0.08), -1)
    onset_ms = (onset_idx / sr * 1000.0) if onset_idx >= 0 else -1.0
    max_first_44 = max(abs(x) for x in vals[:44])
    return {
        "frames": n,
        "dur_ms": n / sr * 1000.0,
        "peak": peak,
        "rms": rms,
        "dc": dc,
        "tail": tail_abs,
        "onset_idx": onset_idx,
        "onset_ms": onset_ms,
        "first44_peak": max_first_44,
        "bytes": os.path.getsize(path),
    }


def main() -> None:
    repo_root = Path(__file__).resolve().parents[2]
    out_dir = repo_root / "games" / "emberwake" / "assets" / "audio" / "sfx"
    out_dir.mkdir(parents=True, exist_ok=True)

    print(
        f"{'File':<16} {'Dur(ms)':>8} {'Peak':>6} {'RMS':>6} {'DC':>8} "
        f"{'Onset(ms)':>10} {'OnsetIdx':>8} {'1st44Pk':>8} {'Tail':>7} {'Bytes':>7}"
    )
    print("-" * 94)

    failures: list[str] = []
    for name, seed, fn in GENERATORS:
        rng = random.Random(seed)
        samples = fn(rng)
        out_path = out_dir / f"{name}.wav"
        write_wav(out_path, samples)
        m = analyze_wav(out_path)
        print(
            f"{name + '.wav':<16} {m['dur_ms']:>8.1f} {m['peak']:>6.3f} {m['rms']:>6.3f} "
            f"{m['dc']:>+8.5f} {m['onset_ms']:>10.3f} {m['onset_idx']:>8d} "
            f"{m['first44_peak']:>8.3f} {m['tail']:>7.4f} {m['bytes']:>7d}"
        )
        if m["onset_idx"] < 0 or m["onset_idx"] >= 44:
            failures.append(f"{name}.wav: onset_idx={m['onset_idx']} (>= 44)")
        if m["first44_peak"] <= 0.08:
            failures.append(f"{name}.wav: first44_peak={m['first44_peak']:.3f} (<= 0.08)")
        if m["peak"] >= 0.99:
            failures.append(f"{name}.wav: clipping risk peak={m['peak']:.3f}")
        if abs(m["dc"]) > 0.01:
            failures.append(f"{name}.wav: high DC offset {m['dc']:+.5f}")
        if m["tail"] > 0.005:
            failures.append(f"{name}.wav: non-zero tail {m['tail']:.4f}")

    if failures:
        raise SystemExit("Audio invariant failures:\n  " + "\n  ".join(failures))
    print("\nAll 16 WAVs generated and passed all audio-feel invariants.")


if __name__ == "__main__":
    main()
