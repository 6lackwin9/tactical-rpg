# Emberwake Google Flow Asset Pipeline & Production Plan

> Connects **Google Flow (Nano Banana 3 + Image Editor + Flow Tools + Reusable Characters)** to **`tactical-rpg`** and **`SpriteForge`** through `My Drive/image_pipeline/flow/` and [`tools/flow_ingest.py`](../../../../tools/flow_ingest.py).

---

## 1. Leveraging Google Flow's December 2026 Upgrades

> **Important cutoff**: Google retires **Nano Banana Pro** in Flow on **December 22, 2026**. All new batches target **Nano Banana 3** (launched Dec 8, 2026).

| New Flow Feature (Nov–Dec 2026) | How Emberwake Uses It | Concrete Time/Quality Win |
| :--- | :--- | :--- |
| **Nano Banana 3: Up to 14 Reference Images** | Attach `STYLE_ANCHORS/` (palette + line-weight + grimdark lighting) + environment ref + **4–6 Reusable Characters** in one prompt. | Multi-character Story CGs (`vg_debate_4`, `vg_act2_open`, `vg_ending_*`) stay identity-locked with zero costume/hair bleed. |
| **Native Transparent Background PNGs** | Enable transparent PNG generation/download for `portrait_bust`, `vn_full_body`, `prop`, `prop_sheet`, and `2x2` boss key-art. | Eliminates edge halo bleed; `flow_ingest.py` composites native alpha over a chroma key before calling `pixelize.py`, so dark hair/iron armor is never eaten. |
| **Layer Extraction (Dec 8 Flow Tools)** | Generate one master Story CG (`vg_act2_open`, `vg_debate_4`, `vg_ending_*`) and run **Layer Extraction** to split Subject / Background / Foreground. | One generation yields **both** the Story CG (`1120x472`) **and** a clean, empty VN Stage backdrop (`1280x720`) with identical architecture and lighting. |
| **Interactive Object Editor & Batch Edit (up to 5 images)** | Click a weapon, crest, or lamp to `Edit`, `Color`, `Extract`, or `Remove` in place; batch-edit up to 5 assets together. | Fix one wrong sigil or warm/cool tint across an entire Act's backdrops or portraits in ~30 seconds without regenerating or spending extra credits. |
| **Reusable Characters & Project Collections** | Save each Founder, Hub Keeper, and Act 2/3 Boss once in a Flow Collection (`Emberwake Cast`). | Reuse the exact face/cloak/weapon across bust portrait → `340x340` VN full-body → Story CGs → SpriteForge rig reference. |
| **Expanded Aspect Ratios (`21:9`, `16:9`, `1:1`)** | Generate `story_cg` and `battle_backdrop` natively in **`21:9`**, `vn_stage` in **`16:9`**, and portraits/VN actors in **`1:1`**. | `21:9` (`2.33:1`) matches Emberwake's `1120x472` (`2.37:1`) Story CG plates with virtually zero cropping loss. |
| **Custom Flow Tools & `Character Arc` / `Pixel Machine`** | Build 2 reusable Flow Tools (`Emberwake Bust Card` & `Emberwake Stage Strip`); use `Character Arc` for Stage I→IV Calcification looks. | One-click style repeatability across batches without re-pasting long style headers. |

---

## 2. Division of Labor: Flow vs. SpriteForge

- **Google Flow (Reference-Locked Detail & Narrative Art)**:
  - Named character bust portraits (`240x240` framed), `340x340` transparent VN full-body sprites, and expression variants.
  - Ultra-wide Story CGs & Ending plates (`1120x472`), VN stage backdrops (`1280x720`), battle backdrops (`384x52`), and World/Region maps.
  - High-detail architectural prop sheets (4–6 props per sheet, transparent PNG) and `2x2` boss key-art turnarounds (`saint_aberration`, `dreaming_core`).
- **SpriteForge + `tactical-rpg` Tools (Frame-Exact & Procedural Seam Math)**:
  - 4-dir animated combat/walk strips (`idle`, `walk`, `windup*`, `dash`, `attack`, `stagger`, `dazed`, `death`) calibrated to Flow's character turnaround/portrait.
  - Seamless 168-tile terrain transitions (`tools/tiles/compose.py`), 9-slice UI frames, and `stage.fx.json` lantern/tint lighting.

---

## 3. Shared Drive Handoff Bus (`My Drive/image_pipeline/flow/`)

```text
My Drive/image_pipeline/flow/
├── STYLE_ANCHORS/          # Permanent Flow Collection (6 locked Act 1 gold-standard PNGs)
└── batches/
    └── <batch_id>/         # Self-contained production batch
        ├── MANIFEST.json   # Machine-readable ingest spec for tools/flow_ingest.py
        ├── PROMPTS.md      # Copy-paste cards grouped by Flow Ingredient set
        ├── raw/            # User drops Flow PNGs or bulk Flow .zip here
        ├── processed/      # flow_ingest.py outputs + contact_sheet.png
        └── STATUS.md       # PROMPTED -> RAW_UPLOADED -> PROCESSED -> APPROVED -> MERGED
```

### Standard Run Loop

1. **Prep**: Agent creates `batches/<batch_id>/{MANIFEST.json, PROMPTS.md, STATUS.md}` on Drive.
2. **Generate in Flow**: Open your `Emberwake` Flow project (with `STYLE_ANCHORS/` loaded), paste prompts from `PROMPTS.md`, use Interactive Editor / Batch Edit for quick tweaks, and export PNGs or a `.zip` into `raw/`.
3. **Ingest**: Tell Antigravity `"ingest <batch_id>"` → runs `python3 tools/flow_ingest.py <local_batch>` → uploads `processed/contact_sheet.png` and shows it in chat.
4. **Ship**: Reply `"approve all"` (or `"redo #2"`) → agent runs `flow_ingest.py --install`, runs `tools/fc.sh content check`, commits, and merges to `develop`/`main`.

---

## 4. Full Character, Background & Story Scene Asset Plan (Acts 2 & 3)

### Batch 0 — `test_flow_01` (4-Asset End-to-End Smoke Test, Ready Now)

Validates all 4 Flow categories + Nano Banana 3's 14-ref, transparent PNG, `21:9`, and Layer Extraction features on real missing Act 2 assets:

| # | Asset ID | Category | Flow Setup | Target Path | Output Size |
| :-: | :--- | :--- | :--- | :--- | :--- |
| 1 | `penitent_bell_warden` | `portrait_bust` | `1:1`, transparent PNG, faction `corrupted` | `portraits/bosses/penitent_bell_warden.png` | `240x240` |
| 2 | `inquisitor_general_ruthven` | `vn_full_body` | `1:1`, transparent PNG, anchored to Ruthven bust | `portraits/full_body/inquisitor_general_ruthven.png` | `340x340` |
| 3 | `vg_act2_open` | `story_cg` | `21:9`, 4 refs (`m5_gate` + Kaelen/Sabina/Berek) + **Layer Extract** BG → `vn_high_bastion_stage` | `backgrounds/story/vg_act2_open.png` | `1120x472` |
| 4 | `high_bastion` | `battle_backdrop` | `21:9`, anchored to `tallow_vats.png` grimdark curve | `backgrounds/battle/high_bastion.png` | `384x52` |

### Batch 1 — `act2_chars_01` (Remaining Act 2 Portraits & Key VN Actors — 8 assets)

- **Missing Act 2 Busts (`240x240`, transparent PNG)**:
  1. `suture_priest` (`portraits/elites/suture_priest.png`, faction `clerisy`)
  2. `first_apostle_saint_warden` (`portraits/bosses/first_apostle_saint_warden.png`, faction `corrupted`)
  3. `lucan` (`portraits/npcs/lucan.png`, faction `hearth`)
  4. `wren` (`portraits/npcs/wren.png`, faction `hearth`)
- **Act 2 VN Full-Body Actors (`340x340`, transparent PNG, anchored to existing busts)**:
  5. `chief_anatomist_lazar` (`portraits/full_body/chief_anatomist_lazar.png`)
  6. `foundry_master_jessop` (`portraits/full_body/foundry_master_jessop.png`)
  7. `lucan` (`portraits/full_body/lucan.png`)
  8. `wren` (`portraits/full_body/wren.png`)

### Batch 2 — `act2_scenes_01` (Act 2 Story CGs, VN Stages & Zone Backdrops — 6 assets)

- **Story CGs (`1120x472`, `21:9` multi-ref)**:
  1. `vg_debate_4` (`backgrounds/story/vg_debate_4.png`) — Lazar's crimson Lullaby House ledger by the coke-brazier (Sabina, Berek, Talia refs)
  2. `vg_act2_spire_gate` (`backgrounds/story/vg_act2_spire_gate.png`) — First Extinguishers' sarcophagus & black-iron Mantle Chasm lift
- **VN Stage Backdrop (`1280x720`, `16:9` — or Layer-Extracted from `vg_act2_open`)**:
  3. `vn_high_bastion_stage` (`backgrounds/story/vn_high_bastion_stage.png`) — Upper Cinderreach ramparts under cold magnesium arc-lamps
- **High Bastion Sub-Zone Battle Backdrops (`384x52`, `21:9` + Batch Edit cohesion)**:
  4. `high_bastion_cloisters` (`backgrounds/battle/high_bastion_cloisters.png`) — Leaded-glass surgical arches
  5. `high_bastion_belltower` (`backgrounds/battle/high_bastion_belltower.png`) — Bronze curfew bell yoke & ash spire
  6. `high_bastion_crypts` (`backgrounds/battle/high_bastion_crypts.png`) — First Extinguishers' marble sarcophagi

### Batch 3 — `act3_chars_01` (Act 3 Missing Portraits, 2×2 Boss Key-Art & VN Actors — 8 assets)

- **Missing Act 3 Busts (`240x240`, transparent PNG)**:
  1. `chorus_cantor` (`portraits/elites/chorus_cantor.png`, faction `clerisy`)
  2. `saint_aberration` (`portraits/bosses/saint_aberration.png`, faction `corrupted`) — `2x2` Crucible captive monstrosity
  3. `dreaming_core` (`portraits/bosses/dreaming_core.png`, faction `creature`) — `2x2` geological caldera heart
  4. `brother_malachi` (`portraits/npcs/brother_malachi.png`, faction `clerisy`)
- **Act 3 VN Full-Body & Boss Standees (`340x340`, transparent PNG)**:
  5. `arch_prelate_othemar` (`portraits/full_body/arch_prelate_othemar.png`) — Half-petrified corpse-king on gilded throne
  6. `cantor_ysolde` (`portraits/full_body/cantor_ysolde.png`) — Bone tuning-fork choir-mistress
  7. `warden_inquisitor_ulric` (`portraits/full_body/warden_inquisitor_ulric.png`) — Stage IV black-stone inquisitor wired to brass hoses
  8. `brother_malachi` (`portraits/full_body/brother_malachi.png`) — Clerisy surveyor with cracked pressure-gauge

### Batch 4 — `act3_scenes_01` (Act 3 Climax CGs, Endings A/B/C & Mantle Backdrops — 7 assets)

- **Ending Plates (`1120x472`, `21:9` multi-ref, Batch-Edited as a unified trilogy)**:
  1. `vg_ending_a` (`backgrounds/story/vg_ending_a.png`) — Black-Iron Severance (Berek driving quenched spikes into cooling Core; Ash-Shroud unbroken)
  2. `vg_ending_b` (`backgrounds/story/vg_ending_b.png`) — The Living Conduit (Sabina locking bone-pins into glowing crown; silent calcifying vigil)
  3. `vg_ending_c` (`backgrounds/story/vg_ending_c.png`) — Stone Martyrdom (four black-stone pillars holding the caldera ceiling under dark sky)
- **VN Stage & Mantle Fissure Battle Backdrops**:
  4. `vn_mantle_fissure_stage` (`backgrounds/story/vn_mantle_fissure_stage.png`, `1280x720`) — Chasm Ingress basalt lip & sulfur steam
  5. `mantle_fissure` (`backgrounds/battle/mantle_fissure.png`, `384x52`) — Sub-basalt bone-ivory rib arches & brass conduits
  6. `mantle_fissure_altar` (`backgrounds/battle/mantle_fissure_altar.png`, `384x52`) — High Altar sacrificial basins above waking abyss
  7. `mantle_fissure_core` (`backgrounds/battle/mantle_fissure_core.png`, `384x52`) — Cracked volcanic caldera heart

### Batch 5 — `act23_props_01` (High Bastion & Mantle Fissure Architectural Prop Sheets — 2 sheets → 12 props)

- 2 transparent `3x2` prop sheets processed via `prop_sheet` (`flow_ingest.py`) into exact `aegis content check` footprints:
  - **Sheet 1 (High Bastion)**: magnesium arc-lamp post, iron stockade cage, guild tallow silo, curfew bell bronze yoke, cloister surgical plinth, reliquary sarcophagus.
  - **Sheet 2 (Mantle Fissure)**: brass marrow conduit valve, bone tuning-fork spire, Clerisy survey gauge tripod, ossuary bone-arch, High Altar basin, volcanic vent fissure.
