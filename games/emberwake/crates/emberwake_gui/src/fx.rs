//! Battle effects, the timeline part (FX1-L1, spec games/emberwake/docs/specs/FX1.md section 4): how a popped action
//! reaches its target (`Delivery`, 4.3), when it lands (`impact_at`, 4.2 step 2 and decision "Attack timing on the
//! board" A: the attack clip's `impact` frame), the queue of impacts waiting to show the step's hit (`Impact`, rules I
//! and F; rule P waits for them in `BattleScreen::tick`), the struck token's shake (4.5) and the anchors of both board
//! views (4.1). Slice 2: the looks (`style`, 4.3 and 4.4.1-4.4.2 with the `arcane_bolt` and `shield_bash` rows), the
//! effects they push on the engine's live list (`delivery_effects` at the pop, `impact_effects` at the impact, with the
//! crit and mitigated modifiers) and the battle shakes (4.5). FX1-L2: the skill rows of 4.4.3 (beams, falling orbs,
//! volleys, shockwaves, sweeps, area aims), support and items (4.4.4), falls, the miss's overshoot and sidestep (4.3),
//! a swing up or down turned toward its target, and the impact budget under the live list's cap. Engine-only: Godot
//! had token tweens in `scripts/ui/combat/fx_presets.gd` (its hit shake is ported here without the bug that kept it
//! on one side; its miss sidestep smaller). Presentation only: nothing here reads or changes the battle.
//! STATUSFX1-L (spec STATUSFX1.md sections 3-4): the status looks on the tokens (`status_looks`: looped effects at the
//! head, body and feet, tints, stealth's alpha), one per slot cycling (`status_frame`), pending at half alpha, the
//! apply burst at the impact.
//! PR5-33 (LAYER-UP-DATA): no table here names a skill, weapon family or status id: the data picks the looks by key (a
//! skill's and a weapon family's `fx`, a family's `fx_far`, a status row's `fx`; `emberwake_data::looks`).
//! PR5-53 (VFX-DATA1): every look key's parameters are the data's effect presets (kind `fx_presets`,
//! `emberwake_data::looks::FxPreset`): an action's look from the catalog the `Act` carries (`style_of`), the status
//! looks from the table `install_status_looks` sets (`status_table`). No per-look table is left here: a key without a
//! row of its role draws that role's neutral look (`neutral`, `NEUTRAL_STATUS`), and the content check warns of it.

use crate::stage::{Geom, View};
use crate::tuning::Tuning;
use aegis_ui::canvas::Rgba;
use aegis_ui::fx::{Beam, Effect, Flash, Layer, Look, Looped, Orbit, Prim, Projectile, Pt, Ring, Shake, ShakeTable, Sparks, Trail, MAX_LIVE};
use emberwake_battle::event::EventKind;
use emberwake_battle::grid::V2;
use emberwake_data::looks::{FamilyLook, FxDelivery, FxPreset, FxRole, FxShotLook, FxSlot};
use indexmap::IndexMap;

/// How an action's effect reaches its target (4.3; its timing, 4.2 step 2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Delivery {
    /// No effect (move, defend, focus, rest, status; 4.3 rule 7): the step's changes show at once.
    None,
    /// A swing or a blow: it lands at the attack clip's impact frame (`melee_hit_ms` for a clip without one).
    Melee,
    /// A shot flying `speed` px/s, raised `arc` px at its middle: it leaves at the attack clip's impact frame
    /// (`launch_ms` without one, or with `shot_from_clip` off) and lands after its travel.
    Shot { speed: f32, arc: f32 },
    /// A beam (FX1-L2, `arc_lance`): it lands as it leaves, at the attack clip's impact frame (as a shot's release;
    /// `launch_ms` without one).
    Beam,
    /// Support and items: they land at `launch_ms`.
    Cast,
}

/// What `delivery` reads of a popped action: the command kind (`attack`, `area`, `support`, `item`, else none), the
/// skill's look key (PR5-33: its `fx`, "" none), the look of the actor's main weapon family (its item family row's,
/// `family_look`; None: no row), whether that weapon is ranged (`Equipment::is_ranged_weapon`) or deals magic damage,
/// and the grid distance to the target or aim; for an item, whether it is used on its user and whether it deals
/// damage (a damage consumable). PR5-53: the catalog's effect presets the looks read (None: every look neutral).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Act<'a> {
    pub kind: &'a str,
    pub fx: &'a str,
    pub family: Option<&'a FamilyLook>,
    pub ranged: bool,
    pub magic: bool,
    pub dist: i32,
    pub on_self: bool,
    pub harms: bool,
    pub presets: Option<&'a Presets>,
}

/// PR5-53: the effect presets by look key (`Catalog::fx_presets`).
pub type Presets = IndexMap<String, FxPreset>;

impl<'a> Act<'a> {
    /// An action of `kind` with the skill look key `fx` ("" = none) by a wielder of a weapon whose family looks
    /// `family` (`ranged` when it is a ranged weapon) `dist` cells from its aim; not magic, not on the actor, not
    /// harmful (the flags `popped` reads from the command).
    pub fn new(kind: &'a str, fx: &'a str, family: Option<&'a FamilyLook>, ranged: bool, dist: i32) -> Self {
        Act { kind, fx, family, ranged, magic: false, dist, on_self: false, harms: false, presets: None }
    }

    /// PR4-2 (AUDIT-10): the `Act` of popped command `cmd` by unit `unit` with skill row `skill` (None = none) and its
    /// main weapon `weapon`, `dist` cells from its aim, on catalog `cat` (`BattleScreen::popped_impact` and the FX
    /// tests read it): the kind is `act_kind`'s, the look key the skill's `fx`, the family look and range the
    /// weapon's (`family_look`), magic a `magic` weapon damage type, and an item use lands on the actor when it
    /// targets itself and harms when the item deals damage; the looks read the catalog's effect presets (PR5-53).
    pub fn popped(cmd: &emberwake_battle::command::CmdKind, unit: usize, skill: Option<&'a emberwake_data::SkillDef>, weapon: Option<&'a emberwake_rules::gear::Equipment>, dist: i32, cat: &'a emberwake_data::Catalog) -> Self {
        let family = family_look(cat, weapon.map_or("", |w| w.weapon_type()));
        let ranged = weapon.is_some_and(|w| w.is_ranged_weapon());
        let mut act = Act::new(act_kind(cmd), skill.map_or("", |s| s.fx.as_str()), family, ranged, dist);
        act.magic = weapon.is_some_and(|w| aegis_core::json::s(&w.item.raw, "damage_type") == "magic");
        act.presets = Some(&cat.fx_presets);
        if let emberwake_battle::command::CmdKind::Item { target, item, .. } = cmd {
            (act.on_self, act.harms) = (*target == unit, item.damage > 0);
        }
        act
    }
}

/// PR5-33: the look of weapon family `family` on catalog `cat` (its item family row's; None: no row). No weapon (""
/// or the kit's `unarmed` gear token) fights with bare hands: the kit's fist family (`emberwake_rules::damage::FIST`).
pub fn family_look<'a>(cat: &'a emberwake_data::Catalog, family: &str) -> Option<&'a FamilyLook> {
    let family = if family.is_empty() || family == "unarmed" { emberwake_rules::damage::FIST } else { family };
    cat.family_looks.get(family)
}

/// R4-2 (3), C28: the `Act` kind of a popped command (the battle's step -> FX seam, `BattleScreen::popped_impact`):
/// `attack`, `area`, `support` or `item`; "" for every other command (a move, a guard, a rest, a focus, a status
/// block, a target switch), which has no effect (`style` gives no delivery).
pub fn act_kind(kind: &emberwake_battle::command::CmdKind) -> &'static str {
    use emberwake_battle::command::CmdKind;
    match kind {
        CmdKind::Attack { .. } => "attack",
        CmdKind::Area { .. } => "area",
        CmdKind::Support { .. } => "support",
        CmdKind::Item { .. } => "item",
        _ => "",
    }
}

/// A projectile's flight over `px` at `speed` px/s in clock ms, clamped to the tuning's travel range (4.2 step 2).
pub fn travel_ms(px: f32, speed: f32, t: &Tuning) -> u64 {
    let ms = if speed > 0.0 { (px.max(0.0) / speed * 1000.0).round() as u64 } else { t.travel_max_ms };
    ms.clamp(t.travel_min_ms, t.travel_max_ms)
}

/// The clock ms the action lands (4.2 step 2), from `t0` (the pop, or the end of the actor's slide): a blow at the
/// attack clip's impact frame (`clip_ms`, the ms before it), else `melee_hit_ms`; a shot leaves at `clip_ms` (with
/// `shot_from_clip`) or `launch_ms` and flies `path_px`; a cast at `launch_ms`. None: no delivery (at once).
pub fn impact_at(d: Delivery, t0: u64, clip_ms: Option<u64>, path_px: f32, t: &Tuning) -> Option<u64> {
    match d {
        Delivery::None => None,
        Delivery::Melee => Some(t0 + clip_ms.unwrap_or(t.melee_hit_ms)),
        Delivery::Shot { speed, .. } => {
            let launch = clip_ms.filter(|_| t.shot_from_clip).unwrap_or(t.launch_ms);
            Some(t0 + launch + travel_ms(path_px, speed, t))
        }
        Delivery::Beam => Some(t0 + clip_ms.filter(|_| t.shot_from_clip).unwrap_or(t.launch_ms)),
        Delivery::Cast => Some(t0 + t.launch_ms),
    }
}

/// An effect's anchor on a unit at `c` (4.1): the Stage's chest point (the foot raised a third of the sprite); the
/// Flat token's centre raised 2 px.
pub fn anchor(geo: &Geom, c: V2) -> (f32, f32) {
    let (x, y) = geo.chest(c);
    match geo.view {
        View::Stage => (x as f32, y as f32),
        View::Flat => (x as f32, y as f32 - 2.0),
    }
}

/// What one unit shows on the board after a step (rule I: the board keeps the state before the step until the impact).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    pub hp: i32,
    pub alive: bool,
    pub guarded: bool,
    /// WINDUP1 W6, W7: its poise is broken this round; it has the Staggered status (active or pending); a wind-up of
    /// its shows after the step (one that ended waits for the impact).
    pub broken: bool,
    pub staggered: bool,
    pub winding: bool,
}

/// The board feedback of one step, held until its action lands (rule I) or fired at once.
#[derive(Debug, Clone, PartialEq)]
pub struct Impact {
    /// The clock ms it lands; None until the actor's clip is known (`BattleScreen::resolve_impacts`).
    pub at: Option<u64>,
    /// The popped action: its actor, the delivery, `t0`, its actor's clip candidates, the cells it goes between.
    pub actor: usize,
    pub delivery: Delivery,
    pub t0: u64,
    pub clips: Vec<String>,
    /// WINDUP1 W4: the actor's clip starts at its `strike` frame (it struck from a wind-up the board showed), so the
    /// impact comes the ms between `strike` and `impact` after `t0`.
    pub strike: bool,
    pub from: V2,
    pub to: V2,
    /// Each unit's state after the step (the tokens react to it at the impact).
    pub after: Vec<Shown>,
    /// The floats (unit, text, colour), the units whose HP fell (hit flash and token shake), the sounds (sfx keys).
    pub floats: Vec<(usize, String, Rgba)>,
    pub struck: Vec<usize>,
    pub sounds: Vec<String>,
    /// Slice 2: the action's look, an area (its impact effects play on each struck unit), its effect seed, its skill's
    /// blocks (a Heavy hit shakes), and from the step's log the modifiers and whether it broke a unit.
    pub style: Style,
    pub area: bool,
    pub seed: u64,
    pub blocks: i32,
    pub mods: Mods,
    pub broke: bool,
    /// The delivery effects are on the live list (pushed once, when `at` is known).
    pub launched: bool,
    /// FX1-L2: an area's cells (a volley's arrows, a shockwave's rings, a beam's end), its radius in cells around the
    /// aim (the aim ring), and an attack's target unit (a miss's sidestep).
    pub cells: Vec<V2>,
    pub radius: i32,
    pub target: Option<usize>,
    /// STATUSFX1-L: each unit's statuses with a look after the step (`marks_of`; they show at the impact, rule I).
    pub marks: Vec<Vec<Mark>>,
    /// INPUT1 PB1: the action's impact tracers (they draw from the impact).
    pub traces: Vec<Trace>,
    /// PORTRAITFX1-P (5.3, 6.2 row 3): the step's portrait events (unit, event) the panel portraits react to at the
    /// impact.
    pub portrait: Vec<(usize, &'static str)>,
}

/// INPUT1 PB1: one impact tracer, a straight line between two cells' token centres in its colour, dashed for a miss.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Trace {
    pub from: V2,
    pub to: V2,
    pub col: Rgba,
    pub dashed: bool,
}

impl Impact {
    /// Any HP fell in the step (the hit-stop holds).
    pub fn hit(&self) -> bool {
        !self.struck.is_empty()
    }
}

/// The hit-stop a firing impact holds (4.2 step 3): `hit_stop_ms` when any HP fell, else none.
pub fn hit_stop(i: &Impact, t: &Tuning) -> f64 {
    if i.hit() {
        t.hit_stop_ms as f64
    } else {
        0.0
    }
}

/// 4.5, the struck token's shake: `px` to the right, then the left, switching every 30 wall ms from its impact for
/// `flash_ms`; 0 after it and under reduce motion (x only; FX1 fixes the shake that kept to one side).
pub fn token_shake(px: i32, age_ms: u64, flash_ms: u64, reduce_motion: bool) -> i32 {
    if reduce_motion || age_ms >= flash_ms {
        return 0;
    }
    if (age_ms / 30).is_multiple_of(2) {
        px
    } else {
        -px
    }
}

/// The hit flash's silhouette colour (FQ7: white at alpha 150).
pub const FLASH: Rgba = [255, 255, 255, 150];

/// 4.3, a miss: the target steps `SIDESTEP_PX` away from its attacker over `SIDESTEP_OUT_MS` and back over
/// `SIDESTEP_BACK_MS` (clock ms; Godot `FxPresets` miss, smaller for the 40 px tokens); a shot flies `OVERSHOOT_PX` past.
pub const SIDESTEP_PX: f32 = 3.0;
pub const SIDESTEP_OUT_MS: u64 = 80;
pub const SIDESTEP_BACK_MS: u64 = 140;
pub const OVERSHOOT_PX: f32 = 8.0;

/// How far (px) a sidestepping target stands from its place `age_ms` after the miss's impact: out over 80 ms, back
/// over 140 ms, then 0.
pub fn sidestep_px(age_ms: u64) -> f32 {
    if age_ms < SIDESTEP_OUT_MS {
        SIDESTEP_PX * age_ms as f32 / SIDESTEP_OUT_MS as f32
    } else if age_ms < SIDESTEP_OUT_MS + SIDESTEP_BACK_MS {
        SIDESTEP_PX * (1.0 - (age_ms - SIDESTEP_OUT_MS) as f32 / SIDESTEP_BACK_MS as f32)
    } else {
        0.0
    }
}

/// A sidestep: the unit, the clock ms of its miss's impact and the unit direction away from the attacker (board px).
pub type Sidestep = (usize, u64, Pt);

/// Unit `i`'s sidestep offset (whole px) at clock `now`: the latest sidestep it started (none: 0, 0).
pub fn sidestep_of(steps: &[Sidestep], i: usize, now: u64) -> (i32, i32) {
    match steps.iter().rev().find(|s| s.0 == i && now >= s.1) {
        Some(&(_, at, d)) => {
            let k = sidestep_px(now - at);
            ((d.0 * k).round() as i32, (d.1 * k).round() as i32)
        }
        None => (0, 0),
    }
}

/// The unit direction from `a` to `b` ((1, 0) when they meet).
pub fn unit_dir(a: Pt, b: Pt) -> Pt {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-4 {
        (1.0, 0.0)
    } else {
        (dx / len, dy / len)
    }
}

// ---- The looks (FX1 4.3, 4.4.1-4.4.2 and the L1 rows of 4.4.3; FX1_TASKS section 8) ------------------------------

/// The art bible's effect hues (FX1_TASKS 8) the code's own effects use: Polished Steel (a hit for 0, the neutral
/// looks), Linen (the neutral looks, the fall dust), Ash (the fall dust) and the crit hue Arterial Red. PR5-53: every
/// other hue is the data's (the effect presets' colours).
pub const STEEL: Rgba = [0x9c, 0xa3, 0xaf, 255];
pub const LINEN: Rgba = [0xd9, 0xcb, 0xb4, 255];
pub const ASH: Rgba = [0x6b, 0x72, 0x80, 255];
pub const CRIT: Rgba = [0xe1, 0x1d, 0x48, 255];

const fn alpha(c: Rgba, a: u8) -> Rgba {
    [c[0], c[1], c[2], a]
}

/// A swing's trail (4.4.1): radius, the arc from and to (deg; 0 = toward the target, negative = up), width, colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Swing {
    pub radius: f32,
    pub from_deg: f32,
    pub to_deg: f32,
    pub width: u8,
    pub col: Rgba,
}

/// A spark burst row: count, the two colours, the direction (None: along the attack, from the actor to the struck
/// unit), spread, speed, gravity and size (gravity 120 and size 1 unless the row gives them); FX1-L2: its life (0:
/// `spark_ms`) and whether it rises from the foot point instead of the chest (support motes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Burst {
    pub count: u8,
    pub cols: [Rgba; 2],
    pub dir: Option<f32>,
    pub spread: f32,
    pub speed: f32,
    pub gravity: f32,
    pub size: u8,
    pub ms: u32,
    pub foot: bool,
}

/// A growing ring (radius `r0` to `r1`) or a flash (an `r0` x `r1` ellipse) on the struck unit, for `ms`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bloom {
    pub r0: f32,
    pub r1: f32,
    pub col: Rgba,
    pub ms: u32,
}

/// What an action shows on each unit it lands on (4.4: rings, flashes and sparks).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Hit {
    pub ring: Option<Bloom>,
    pub flash: Option<Bloom>,
    pub sparks: Option<Burst>,
}

/// A beam's look (4.4.3 `arc_lance`): width (1-3), core and glow colours, life.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    pub width: u8,
    pub core: Rgba,
    pub glow: Rgba,
    pub ms: u32,
}

/// What an area's aim shows (4.4.3 BURST rows): a ring from `ring.r0` to `ring.r1` px per cell of the area's radius
/// (32 x 0.6) and a flash, at the aim cell's foot point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aim {
    pub ring: Bloom,
    pub flash: Option<Bloom>,
}

/// An action's look (4.3): its delivery (and timing), the swing trail or the projectile, and its impact. FX1-L2 (the
/// rows of 4.4.3-4.4.4): a beam to the area's far end, rings along the area's cells from the actor out (`wave`, on
/// the ground), one shot per area cell (`volley`, at most that many; 0 one shot), a shot falling from `drop` px above
/// the target, the aim's ring and flash, and an impact on the actor instead of the target (`on_actor`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    pub delivery: Delivery,
    pub swing: Option<Swing>,
    pub shot: Option<Look>,
    pub hit: Hit,
    pub beam: Option<Ray>,
    pub wave: Option<Bloom>,
    pub volley: u8,
    pub drop: f32,
    pub aim: Option<Aim>,
    pub on_actor: bool,
}

const NONE: Style = Style { delivery: Delivery::None, swing: None, shot: None, hit: Hit { ring: None, flash: None, sparks: None }, beam: None, wave: None, volley: 0, drop: 0.0, aim: None, on_actor: false };

const fn burst(count: u8, cols: [Rgba; 2], spread: f32, speed: f32) -> Burst {
    Burst { count, cols, dir: None, spread, speed, gravity: 120.0, size: 1, ms: 0, foot: false }
}

const fn bloom(r0: f32, r1: f32, col: Rgba, a: u8, ms: u32) -> Option<Bloom> {
    Some(Bloom { r0, r1, col: alpha(col, a), ms })
}

/// A volley's arrows launch this far apart (clock ms).
pub const VOLLEY_GAP_MS: u64 = 30;
/// A shockwave's rings start this far apart, cell by cell from the actor out (clock ms).
pub const WAVE_GAP_MS: u64 = 40;

// ---- PR5-53 (VFX-DATA1): the looks from the data's effect presets ---------------------------------------------------

/// The look keys the code picks by itself (FX1 4.3-4.4): the blow, shot and support of an action without a look key of
/// its own (4.4.1's sword row, 4.4.2's bow row, 4.4.4's mend motes), the strike at 2 or more cells with no other look
/// (4.4.2's reach bolt), magic damage at range (the arcane bolt), a damage item's impact (the firebomb) and the flask an
/// item flies in. Their parameters are the data's (kind `fx_presets`), like every other key's.
pub const DEFAULT_BLOW: &str = "slash";
pub const DEFAULT_SHOT: &str = "arrow";
pub const DEFAULT_SUPPORT: &str = "heal_motes";
pub const REACH_KEY: &str = "reach_bolt";
pub const MAGIC_KEY: &str = "arcane_orb";
pub const BOMB_KEY: &str = "fire_lob";
pub const FLASK_KEY: &str = "flask";

/// PR5-53 pass 2: the neutral look of each role, drawn where the data has no preset row of that role for a key (the
/// content check warns of such a key, `fx_warnings`): a blow a few Linen and Steel sparks (no trail), a shot or strike
/// a small Linen orb at 480 px/s with a few sparks, a support a soft Linen flash.
pub const NEUTRAL_BLOW: Style = Style { delivery: Delivery::Melee, hit: Hit { ring: None, flash: None, sparks: Some(burst(4, [LINEN, STEEL], 90.0, 60.0)) }, ..NONE };
pub const NEUTRAL_SHOT: Style = Style {
    delivery: Delivery::Shot { speed: 480.0, arc: 0.0 },
    shot: Some(Look::Orb { r: 1.5, core: LINEN, glow: STEEL, tail: 2 }),
    hit: Hit { ring: None, flash: None, sparks: Some(burst(3, [LINEN, STEEL], 90.0, 50.0)) },
    ..NONE
};
pub const NEUTRAL_STRIKE: Style = NEUTRAL_SHOT;
pub const NEUTRAL_SUPPORT: Style = Style { delivery: Delivery::Cast, hit: Hit { ring: None, flash: bloom(6.0, 4.0, LINEN, 90, 250), sparks: None }, ..NONE };

/// The neutral look of role `role` (status looks: `NEUTRAL_STATUS`; here none).
pub fn neutral(role: FxRole) -> Style {
    match role {
        FxRole::Blow => NEUTRAL_BLOW,
        FxRole::Shot => NEUTRAL_SHOT,
        FxRole::Strike => NEUTRAL_STRIKE,
        FxRole::Support => NEUTRAL_SUPPORT,
        FxRole::Status => NONE,
    }
}

/// The look of key `key` in role `role`: its preset row's (`style_of`; None: no row, or a row of another role).
pub fn look_in(presets: Option<&Presets>, role: FxRole, key: &str) -> Option<Style> {
    presets.and_then(|p| p.get(key)).filter(|p| p.role == role).map(style_of)
}

/// The look of key `key` in role `role` ("" none: the code's `default` key), its role's neutral look without a row.
fn look_or(presets: Option<&Presets>, role: FxRole, key: &str, default: &str) -> Style {
    let key = if key.is_empty() { default } else { key };
    look_in(presets, role, key).unwrap_or(neutral(role))
}

/// 4.4.4, an item: a damage consumable the firebomb's impact on its target (look key `BOMB_KEY`'s strike), else the
/// mend motes (`DEFAULT_SUPPORT`'s support); thrown in a flask (`FLASK_KEY`'s shot: its delivery and projectile) when
/// used on another unit, cast at once on its user. PR5-53: each from effect presets `presets` (a missing row: its
/// role's neutral look).
pub fn item_style_in(presets: Option<&Presets>, on_self: bool, harms: bool) -> Style {
    let case = if harms { Style { delivery: Delivery::Cast, shot: None, ..look_or(presets, FxRole::Strike, BOMB_KEY, BOMB_KEY) } } else { look_or(presets, FxRole::Support, "", DEFAULT_SUPPORT) };
    if on_self {
        case
    } else {
        let flask = look_or(presets, FxRole::Shot, FLASK_KEY, FLASK_KEY);
        Style { delivery: flask.delivery, shot: flask.shot, ..case }
    }
}

/// The action look of preset row `p` (any role but status): its delivery (a shot at its speed and arc), the trail as
/// the swing (the swing's length stays the tuning's `trail_ms`), the projectile, the ring, flash and sparks on each unit
/// it lands on, the beam, the wave, the volley, the drop, the aim's ring and flash and whether it plays on the actor.
pub fn style_of(p: &FxPreset) -> Style {
    let ring = |r: &emberwake_data::looks::FxRing| Bloom { r0: r.r0, r1: r.r1, col: r.color, ms: r.ms };
    let flash = |f: &emberwake_data::looks::FxFlash| Bloom { r0: f.rx, r1: f.ry, col: f.color, ms: f.ms };
    Style {
        delivery: match p.delivery {
            FxDelivery::None => Delivery::None,
            FxDelivery::Melee => Delivery::Melee,
            FxDelivery::Shot => Delivery::Shot { speed: p.speed, arc: p.arc },
            FxDelivery::Beam => Delivery::Beam,
            FxDelivery::Cast => Delivery::Cast,
        },
        swing: p.trail.map(|t| Swing { radius: t.radius, from_deg: t.from, to_deg: t.to, width: t.width, col: t.color }),
        shot: p.shot.map(|s| match s.look {
            FxShotLook::Arrow => Look::Arrow { len: s.size, shaft: s.color, head: s.color2 },
            FxShotLook::Bolt => Look::Bolt { len: s.size, shaft: s.color, head: s.color2 },
            FxShotLook::Stone => Look::Stone { size: s.size, col: s.color, hi: s.color2 },
            FxShotLook::Orb => Look::Orb { r: s.size, core: s.color, glow: s.color2, tail: s.tail },
        }),
        hit: Hit {
            ring: p.ring.as_ref().map(ring),
            flash: p.flash.as_ref().map(flash),
            sparks: p.sparks.map(|b| Burst { count: b.count, cols: b.colors, dir: b.dir, spread: b.spread, speed: b.speed, gravity: b.gravity, size: b.size, ms: b.ms, foot: b.foot }),
        },
        beam: p.beam.map(|b| Ray { width: b.width, core: b.core, glow: b.glow, ms: b.ms }),
        wave: p.wave.as_ref().map(ring),
        volley: p.volley,
        drop: p.drop,
        aim: p.aim_ring.as_ref().map(|r| Aim { ring: ring(r), flash: p.aim_flash.as_ref().map(flash) }),
        on_actor: p.on_actor,
    }
}

/// 4.3, first match: the skill's strike look (4.4.3), a strike at 2 or more cells with the family's look at range or
/// magic damage (the arcane bolt), a ranged weapon's shot, any other strike at 2 or more cells (the reach bolt), an
/// adjacent strike by the family's blow; support and items by 4.4.4; anything else has no effect.
/// PR5-53: each look is the `Act`'s effect presets' (`look_in`); a skill's or family's strike key without a strike row
/// goes on down the list (as a dash skill's, which takes its family's blow), any other key without a row of its role
/// draws that role's neutral look (`neutral`), and without presets every look is neutral.
pub fn style(a: Act) -> Style {
    let p = a.presets;
    let hits = a.kind == "attack" || a.kind == "area";
    if let Some(s) = look_in(p, FxRole::Strike, a.fx) {
        return s;
    }
    let fx = a.family.map_or("", |f| f.fx.as_str());
    if hits && a.dist >= 2 {
        if let Some(s) = a.family.and_then(|f| look_in(p, FxRole::Strike, &f.fx_far)) {
            return s;
        }
        if a.magic {
            return look_or(p, FxRole::Strike, MAGIC_KEY, MAGIC_KEY);
        }
    }
    if hits && a.ranged {
        return look_or(p, FxRole::Shot, fx, DEFAULT_SHOT);
    }
    if hits && a.dist >= 2 {
        return look_or(p, FxRole::Strike, REACH_KEY, REACH_KEY);
    }
    match a.kind {
        "attack" | "area" => look_or(p, FxRole::Blow, fx, DEFAULT_BLOW),
        "support" => look_or(p, FxRole::Support, a.fx, DEFAULT_SUPPORT),
        "item" => item_style_in(p, a.on_self, a.harms),
        _ => NONE,
    }
}

/// The impact modifiers of a step (4.3) from its resolver log lines' typed events (PR5-32: `event::EventKind`, never
/// the lines' words) and whether any HP fell: a crit (a hit with a critical), a miss (an attack that found nobody) and a
/// hit for 0 (a hit while no HP fell).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub crit: bool,
    pub zero: bool,
    pub miss: bool,
}

impl Mods {
    pub fn of(events: &[EventKind], hp_fell: bool) -> Mods {
        let miss = events.contains(&EventKind::Miss);
        let crit = events.iter().any(|e| matches!(e, EventKind::Hit { crit: true, .. }));
        let hit = events.iter().any(|e| matches!(e, EventKind::Hit { .. }));
        Mods { crit, zero: !miss && !hp_fell && hit, miss }
    }
}

/// 4.3's modifiers on a burst: a crit doubles the sparks (at most 24) and makes the second colour the crit hue; a hit
/// for 0 halves them (at least 1) in Steel; a miss has none.
pub fn modified(b: Burst, m: Mods) -> Option<Burst> {
    if m.miss {
        return None;
    }
    let mut b = b;
    if m.crit {
        b.count = b.count.saturating_mul(2).min(24);
        b.cols[1] = CRIT;
    }
    if m.zero {
        b.count = (b.count / 2).max(1);
        b.cols = [STEEL, STEEL];
    }
    Some(b)
}

fn toward(a: Pt, b: Pt, px: f32) -> Pt {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-4 {
        a
    } else {
        (a.0 + dx / len * px.min(len), a.1 + dy / len * px.min(len))
    }
}

fn deg(a: Pt, b: Pt) -> f32 {
    (b.1 - a.1).atan2(b.0 - a.0).to_degrees()
}

fn dist(a: Pt, b: Pt) -> f32 {
    ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()
}

/// Where the effects of one action go (4.1): the actor's anchor, the target's (an area's aim: the aim cell's foot
/// point), the view's squash (Stage 0.75, Flat 1) for rings and trails, and whether the actor faces up or down to it
/// (DIR4-G: the vertical distance is the larger; its swing turns toward the target).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub from: Pt,
    pub to: Pt,
    pub squash: f32,
    pub vertical: bool,
}

/// A unit's two anchors (4.1): the chest (rings, flashes, sparks) and the foot point (support motes, falls).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    pub chest: Pt,
    pub foot: Pt,
}

/// A single shot's flight (4.2 step 2): from 6 px out of the actor toward the target, or (`drop`) from straight above
/// the target, to the target.
pub fn flight(s: &Style, pl: Place) -> (Pt, Pt) {
    if s.drop > 0.0 {
        ((pl.to.0, pl.to.1 - s.drop), pl.to)
    } else {
        (toward(pl.from, pl.to, 6.0), pl.to)
    }
}

/// The px a shot flies (`impact_at`'s path).
pub fn flight_px(s: &Style, pl: Place) -> f32 {
    let (a, b) = flight(s, pl);
    dist(a, b)
}

/// A volley's targets (4.4.3 `volley`): one per area cell (foot points), the aim last, at most `s.volley`.
pub fn volley_targets(s: &Style, cells: &[Pt], aim: Pt) -> Vec<Pt> {
    let mut v: Vec<Pt> = cells.iter().copied().filter(|c| dist(*c, aim) > 0.5).collect();
    v.push(aim);
    let keep = (s.volley.max(1) as usize).min(v.len());
    v.split_off(v.len() - keep)
}

/// How much later than its single delivery an action lands (4.4.3): a volley's last arrow leaves 30 ms per earlier
/// arrow after the first; a shockwave reaches the line's last cell 40 ms per cell after the first.
pub fn spread_ms(s: &Style, cells: &[Pt], aim: Pt) -> u64 {
    if s.volley > 0 {
        VOLLEY_GAP_MS * (volley_targets(s, cells, aim).len() as u64 - 1)
    } else if s.wave.is_some() {
        WAVE_GAP_MS * cells.len().saturating_sub(1) as u64
    } else {
        0
    }
}

/// The effects of the delivery (4.2 step 2, pushed once the impact time `at` is known; `cells` the area's foot points):
/// - the swing trail around the actor's anchor (mirrored toward a target on its left; turned toward a target above or
///   below), its head reaching the end of its arc at the impact (60 % of `trail_ms` before it, never before `t0`);
/// - the projectile from 6 px out toward the target (or falling from above it), launched its travel before the impact;
///   on a miss it flies `OVERSHOOT_PX` past the target at the same speed;
/// - a volley: one arrow per area cell, launched `VOLLEY_GAP_MS` apart, the one to the aim landing at the impact;
/// - a beam from the actor to the area's farthest cell (else the target) at the impact;
/// - a shockwave: rings on the ground layer along the area's cells from the actor out, `WAVE_GAP_MS` apart, the last
///   at the impact.
#[allow(clippy::too_many_arguments)]
pub fn delivery_effects(s: &Style, pl: Place, cells: &[Pt], m: Mods, t0: u64, at: u64, seed: u64, t: &Tuning) -> Vec<Effect> {
    let Place { from, to, squash, vertical } = pl;
    let mut out = Vec::new();
    if let Some(w) = s.swing {
        let start = at.saturating_sub(t.trail_ms * 6 / 10).max(t0);
        let (rot, mirror) = if vertical { (deg(from, to), false) } else { (0.0, to.0 < from.0) };
        let trail = Trail { at: from, radius: w.radius, from_deg: w.from_deg + rot, to_deg: w.to_deg + rot, ms: t.trail_ms as u32, width: w.width, col: w.col, mirror, squash };
        out.push(Effect::new(trail, start).seeded(seed));
    }
    if let (Some(look), Delivery::Shot { speed, arc }) = (s.shot, s.delivery) {
        if s.volley > 0 {
            let targets = volley_targets(s, cells, to);
            let n = targets.len() as u64;
            let main = travel_ms(dist(toward(from, to, 6.0), to), speed, t);
            let first = at.saturating_sub(main + VOLLEY_GAP_MS * (n - 1)).max(t0);
            for (k, &c) in targets.iter().enumerate() {
                let a = toward(from, c, 6.0);
                let p = Projectile { from: a, to: c, travel_ms: travel_ms(dist(a, c), speed, t) as u32, arc_px: arc, look };
                out.push(Effect::new(p, first + VOLLEY_GAP_MS * k as u64).seeded(seed ^ k as u64));
            }
        } else {
            let (a, b) = flight(s, pl);
            let len = dist(a, b);
            let travel = travel_ms(len, speed, t);
            let launch = at.saturating_sub(travel).max(t0);
            let (b, travel) = if m.miss && len > 1e-3 {
                let d = unit_dir(a, b);
                ((b.0 + d.0 * OVERSHOOT_PX, b.1 + d.1 * OVERSHOOT_PX), (travel as f32 * (len + OVERSHOOT_PX) / len).round() as u64)
            } else {
                (b, travel)
            };
            let p = Projectile { from: a, to: b, travel_ms: travel as u32, arc_px: arc, look };
            out.push(Effect::new(p, launch).seeded(seed));
        }
    }
    if let Some(r) = s.beam {
        let end = cells.iter().copied().fold(to, |best, c| if dist(from, c) > dist(from, best) { c } else { best });
        let b = Beam { from: toward(from, end, 6.0), to: end, ms: r.ms, width: r.width, core: r.core, glow: r.glow };
        out.push(Effect::new(b, at).seeded(seed));
    }
    if let Some(w) = s.wave {
        let mut cs = cells.to_vec();
        cs.sort_by(|a, b| dist(from, *a).total_cmp(&dist(from, *b)));
        let first = at.saturating_sub(WAVE_GAP_MS * cs.len().saturating_sub(1) as u64).max(t0);
        for (k, &c) in cs.iter().enumerate() {
            let ring = Ring { at: c, r0: w.r0, r1: w.r1, ms: w.ms, col: w.col, squash };
            out.push(Effect::new(ring, first + WAVE_GAP_MS * k as u64).on(Layer::Ground).seeded(seed ^ k as u64));
        }
    }
    out
}

/// The effects of the impact at `at` (4.2 step 3) on each spot of `hits` (the struck units', the target's, or the
/// actor's for `on_actor` rows): the row's ring and flash at the chest and its sparks (at the chest, or rising from the
/// foot point for support motes; along the attack from the actor unless the row gives a direction; the modifiers `m`
/// applied; `spark_ms` long unless the row gives a life), each hit seeded apart.
pub fn impact_effects(s: &Style, m: Mods, pl: Place, hits: &[Spot], at: u64, seed: u64, t: &Tuning) -> Vec<Effect> {
    let mut out = Vec::new();
    for (k, h) in hits.iter().enumerate() {
        let (p, seed) = (h.chest, seed ^ (k as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        if let Some(r) = s.hit.ring {
            out.push(Effect::new(Ring { at: p, r0: r.r0, r1: r.r1, ms: r.ms, col: r.col, squash: pl.squash }, at).seeded(seed));
        }
        if let Some(f) = s.hit.flash {
            out.push(Effect::new(Flash { at: p, rx: f.r0, ry: f.r1, ms: f.ms, col: f.col }, at).seeded(seed));
        }
        if let Some(b) = s.hit.sparks.and_then(|b| modified(b, m)) {
            let at_pt = if b.foot { h.foot } else { p };
            let dir_deg = b.dir.unwrap_or_else(|| deg(pl.from, p));
            let ms = if b.ms > 0 { b.ms } else { t.spark_ms as u32 };
            let sparks = Sparks { at: at_pt, ms, count: b.count, dir_deg, spread_deg: b.spread, speed: b.speed, gravity: b.gravity, size: b.size, cols: b.cols };
            out.push(Effect::new(sparks, at).seeded(seed));
        }
    }
    out
}

/// The aim's effects at the impact (4.3, 4.4.3): a BURST row's ring (its radius `r1` per cell of the area's `radius`,
/// at least one, on the ground layer) and flash at the aim cell's foot point; any other area plays its row's ring
/// there, unless a struck unit stands on the aim (its own ring shows).
#[allow(clippy::too_many_arguments)]
pub fn aim_effects(s: &Style, area: bool, aim: Pt, radius: i32, on_aim: bool, squash: f32, at: u64, seed: u64) -> Vec<Effect> {
    let seed = seed ^ 0xA1A1;
    let ring = |r: Bloom, r1: f32| Effect::new(Ring { at: aim, r0: r.r0, r1, ms: r.ms, col: r.col, squash }, at).on(Layer::Ground).seeded(seed);
    match (s.aim, s.hit.ring) {
        (Some(a), _) => {
            let mut out = vec![ring(a.ring, (a.ring.r1 * radius.max(1) as f32).max(a.ring.r0))];
            if let Some(f) = a.flash {
                out.push(Effect::new(Flash { at: aim, rx: f.r0, ry: f.r1, ms: f.ms, col: f.col }, at).seeded(seed));
            }
            out
        }
        (None, Some(r)) if area && !on_aim => vec![ring(r, r.r1)],
        _ => Vec::new(),
    }
}

/// 4.4.4, a unit falls: at its foot point on the ground layer, an Ash dust ring and heavy Ash and Linen dust.
pub fn fall_effects(foot: Pt, squash: f32, at: u64, seed: u64, t: &Tuning) -> Vec<Effect> {
    let seed = seed ^ 0xFA11;
    let ring = Ring { at: foot, r0: 3.0, r1: 10.0, ms: 300, col: alpha(ASH, 200), squash };
    let dust = Sparks { at: foot, ms: t.spark_ms as u32, count: 6, dir_deg: -90.0, spread_deg: 160.0, speed: 30.0, gravity: 120.0, size: 2, cols: [ASH, LINEN] };
    vec![Effect::new(ring, at).on(Layer::Ground).seeded(seed), Effect::new(dust, at).on(Layer::Ground).seeded(seed)]
}

/// The most effects one impact puts on the live list (`MAX_LIVE` less room for the deliveries in flight).
pub const IMPACT_BUDGET: usize = MAX_LIVE - 8;

/// FX1-L2 (an area hit on many units would pass the live list's cap and evict its own effects): keeps at most `max`
/// of an impact's effects by priority, sparks first (they carry the crit and mitigated reads), then rings (the aim's
/// first, as it is pushed first), then flashes; the kept ones keep their order.
pub fn budget(es: Vec<Effect>, max: usize) -> Vec<Effect> {
    if es.len() <= max {
        return es;
    }
    let rank = |e: &Effect| match e.kind() {
        "sparks" => 0,
        "flash" => 2,
        _ => 1,
    };
    let mut idx: Vec<usize> = (0..es.len()).collect();
    idx.sort_by_key(|&i| (rank(&es[i]), i));
    idx.truncate(max);
    idx.sort_unstable();
    idx.into_iter().map(|i| es[i]).collect()
}

/// The seed of a shake that no action carries (4.2 step 8): a break with no action to land, a fired phase (`key`: its
/// index among the fired phases); from the round and block, never the FX clock.
pub fn shake_seed(round: i32, block: i32, key: u64) -> u64 {
    seed_of(round, block, 0, 0) ^ key.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5348_414b
}

/// The `key` of a break's shake (`shake_seed`).
pub const BREAK_KEY: u64 = 0xB4EA;

/// An action's effect seed (4.2 step 8): from its round, block, index in the schedule and unit; effects never touch the
/// battle's RNG.
pub fn seed_of(round: i32, block: i32, idx: usize, unit: usize) -> u64 {
    ((round as u64 & 0xffff) << 48) ^ ((block as u64 & 0xffff) << 32) ^ ((idx as u64 & 0xffff) << 16) ^ (unit as u64 & 0xffff)
}

// ---- Shakes in battle (FX1 4.5) ------------------------------------------------------------------------------------

/// The preset of a Heavy hit and a break.
pub const HEAVY: &str = "heavy";

/// 4.5 rows 1-2: an impact shakes `heavy` when its skill takes 3 or more blocks and it lowered HP, or the step broke a
/// unit (a break event); crits do not shake (FQ5).
pub fn heavy_shake(blocks: i32, hit: bool, broke: bool) -> bool {
    (blocks >= 3 && hit) || broke
}

/// A break among the step's typed events (RULESET1 P9; PR5-32: `EventKind::Break`, never the line's words).
pub fn broke(events: &[EventKind]) -> bool {
    events.iter().any(|e| matches!(e, EventKind::Break { .. }))
}

/// 4.5 row 3: of the presets the newly fired phases' `shake` effects name, the strongest (by `px`, then `ms`) in the
/// game's table; unknown names are skipped.
pub fn strongest<'a>(presets: impl IntoIterator<Item = &'a str>, table: &ShakeTable) -> Option<Shake> {
    presets.into_iter().filter_map(|p| table.get(p)).fold(None, |best: Option<Shake>, s| match best {
        Some(b) if (b.px, b.ms) >= (s.px, s.ms) => Some(b),
        _ => Some(s),
    })
}

// ---- Status looks (STATUSFX1-L, spec STATUSFX1.md sections 3-4) ---------------------------------------------------

/// Where a status look sits on a token (S2: one look per slot and stealth's alpha).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Head,
    Body,
    Feet,
    Tint,
    Alpha,
}

/// The slots that cycle, in the agent link's order (S9; `Alpha` after them).
pub const SLOTS: [Slot; 4] = [Slot::Head, Slot::Body, Slot::Feet, Slot::Tint];

/// A status look's shape (section 3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// A looped primitive at its slot's anchor (`at` (0, 0), Stage px), lowered `dy` px, repeating every `period` ms.
    Loop { prim: Prim, dy: f32, period: u64 },
    /// The body silhouette in `col`, its alpha `lo` to `hi` and back (a sine) every `period` ms.
    Tint { col: Rgba, lo: u8, hi: u8, period: u64 },
    /// The token (sprite and outline) at `STEALTH_ALPHA`.
    Fade,
}

/// One row of the look table: its look key (PR5-33: a status row's `fx` names it), its slot and its shape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatusLook {
    pub key: &'static str,
    pub slot: Slot,
    pub shape: Shape,
}

/// Stealth's token alpha (55 %).
pub const STEALTH_ALPHA: u8 = 140;
/// S4: the apply burst (a Ring r0 3 to r1 10 at alpha 200 for 220 ms) and the gap between several on one unit.
pub const BURST_MS: u32 = 220;
pub const BURST_GAP_MS: u64 = 40;

const O: Pt = (0.0, 0.0);

/// PR5-53 pass 2: the neutral status look, drawn for a status whose look key (its status row's `fx`, not "") has no
/// status preset row (the content check warns of such a key, `fx_warnings`): a faint Linen ring at the body, the key
/// "" (no row's).
pub const NEUTRAL_STATUS: StatusLook =
    StatusLook { key: "", slot: Slot::Body, shape: Shape::Loop { prim: Prim::Ring(Ring { at: O, r0: 3.0, r1: 8.0, ms: 900, col: alpha(LINEN, 160), squash: 1.0 }), dy: 0.0, period: 1200 } };

/// PR5-53 (VFX-DATA1): the status look table the tokens draw (section 3's looks, in the order a slot cycles in, S2): the
/// data's (`status_table`) once `install_status_looks` set it, empty before. Kept global (not threaded through the
/// token and board calls): every status look reader (`status_look`, `marks_of`, `status_seed`) is a free function the
/// board, the tokens and the playback call without the catalog at hand.
static STATUS_TABLE: std::sync::RwLock<&'static [StatusLook]> = std::sync::RwLock::new(&[]);

/// The status look table in use (its order is the order a slot cycles in and `marks_of` lists).
pub fn status_looks() -> &'static [StatusLook] {
    *STATUS_TABLE.read().unwrap_or_else(|e| e.into_inner())
}

/// PR5-53: the status look table of effect presets `presets`: their status rows in file order (`status_shape`; a row
/// that draws nothing is left out).
pub fn status_table(presets: &Presets) -> Vec<(String, Slot, Shape)> {
    presets.values().filter(|p| p.role == FxRole::Status).filter_map(|p| status_shape(p).map(|(slot, shape)| (p.id.clone(), slot, shape))).collect()
}

/// Sets the status look table to effect presets `presets`' (`status_table`; the battle screen calls it with its game's
/// catalog). The same table again changes nothing (a key the table in use holds keeps its string).
pub fn install_status_looks(presets: &Presets) {
    let rows = status_table(presets);
    let same = |cur: &[StatusLook]| cur.len() == rows.len() && cur.iter().zip(&rows).all(|(l, (k, slot, shape))| l.key == k && l.slot == *slot && l.shape == *shape);
    let mut table = STATUS_TABLE.write().unwrap_or_else(|e| e.into_inner());
    if same(*table) {
        return;
    }
    let cur: &'static [StatusLook] = *table;
    let key = |k: String| -> &'static str { cur.iter().find(|l| l.key == k).map_or_else(|| &*Box::leak(k.into_boxed_str()), |l| l.key) };
    let looks: Vec<StatusLook> = rows.into_iter().map(|(k, slot, shape)| StatusLook { key: key(k), slot, shape }).collect();
    *table = Box::leak(looks.into_boxed_slice());
}

/// The slot and shape of status preset `p` (None: no slot, or a loop or tint slot without its shape): a head, body or
/// feet loop of its orbit, ring, flash, sparks or trail (the first it has, in that order) lowered `dy` every `period`;
/// a tint; the alpha slot's fade.
pub fn status_shape(p: &FxPreset) -> Option<(Slot, Shape)> {
    let slot = match p.slot {
        FxSlot::None => return None,
        FxSlot::Head => Slot::Head,
        FxSlot::Body => Slot::Body,
        FxSlot::Feet => Slot::Feet,
        FxSlot::Tint => Slot::Tint,
        FxSlot::Alpha => Slot::Alpha,
    };
    let period = p.period as u64;
    let shape = match slot {
        Slot::Tint => p.tint.map(|t| Shape::Tint { col: t.color, lo: t.lo, hi: t.hi, period })?,
        Slot::Alpha => Shape::Fade,
        _ => Shape::Loop { prim: loop_prim(p)?, dy: p.dy, period },
    };
    Some((slot, shape))
}

/// The looped primitive of status preset `p` at (0, 0) (`status_loop` places it): rings and trails unsquashed, a trail
/// unmirrored, sparks without a direction straight right (the check asks status sparks for one).
fn loop_prim(p: &FxPreset) -> Option<Prim> {
    if let Some(o) = p.orbit {
        return Some(Prim::Orbit(Orbit { at: O, rx: o.rx, ry: o.ry, ms: o.ms, count: o.count, size: o.size, cols: o.colors, phase_deg: o.phase, star: o.star }));
    }
    if let Some(r) = p.ring {
        return Some(Prim::Ring(Ring { at: O, r0: r.r0, r1: r.r1, ms: r.ms, col: r.color, squash: 1.0 }));
    }
    if let Some(f) = p.flash {
        return Some(Prim::Flash(Flash { at: O, rx: f.rx, ry: f.ry, ms: f.ms, col: f.color }));
    }
    if let Some(b) = p.sparks {
        return Some(Prim::Sparks(Sparks { at: O, ms: b.ms, count: b.count, dir_deg: b.dir.unwrap_or(0.0), spread_deg: b.spread, speed: b.speed, gravity: b.gravity, size: b.size, cols: b.colors }));
    }
    p.trail.map(|t| Prim::Trail(Trail { at: O, radius: t.radius, from_deg: t.from, to_deg: t.to, ms: t.ms, width: t.width, col: t.color, mirror: false, squash: 1.0 }))
}

/// The look of status `id`: the row its status row's `fx` names (PR5-33; None: no status row, or no look, as
/// `stagger`), the neutral look (`NEUTRAL_STATUS`) for a key without a row.
pub fn status_look(id: &str) -> Option<&'static StatusLook> {
    status_look_in(status_looks(), id)
}

/// `status_look` over look table `table`.
pub fn status_look_in(table: &'static [StatusLook], id: &str) -> Option<&'static StatusLook> {
    emberwake_rules::status::row_of(id).filter(|r| !r.fx.is_empty()).map(|r| table.iter().find(|l| l.key == r.fx).unwrap_or(&NEUTRAL_STATUS))
}

/// A status a unit shows: its id and whether it is only pending (it acts next round, S3).
pub type Mark = (&'static str, bool);

/// S1: a unit's statuses with a look, active or pending, in look table order (statuses sharing a look in status table
/// order; pending only: `true`); PR5-53: then the statuses drawing the neutral look (a key without a row), in status
/// table order.
pub fn marks_of(st: &emberwake_rules::unit::StatusState) -> Vec<Mark> {
    marks_in(status_looks(), st)
}

/// `marks_of` over look table `table`.
pub fn marks_in(table: &[StatusLook], st: &emberwake_rules::unit::StatusState) -> Vec<Mark> {
    let rows = &*emberwake_rules::status::ROWS;
    table
        .iter()
        .flat_map(|l| rows.iter().filter(move |r| r.fx == l.key))
        .chain(rows.iter().filter(|r| !r.fx.is_empty() && !table.iter().any(|l| l.key == r.fx)))
        .filter_map(|r| {
            if st.active.contains(r.id) {
                Some((r.id, false))
            } else {
                st.pending.contains(r.id).then_some((r.id, true))
            }
        })
        .collect()
}

/// The head anchor's height above the foot point in token sizes (Stage) and above the Flat token's centre (user
/// 2026-10-29: just above the helmet of the 40 px bodies; the spec's 0.75 and 0.45 sat at the shoulders).
pub const HEAD_UP_STAGE: f32 = 0.95;
pub const HEAD_UP_FLAT: f32 = 0.5;

/// Section 3's anchors from a token's drawn foot point (Flat: the token's centre): the head raised `HEAD_UP_STAGE` x
/// `token_px` (Flat: `HEAD_UP_FLAT` x its size), the body at STAGE1's chest (Flat: the centre), the feet at the foot point (Flat: the centre
/// lowered 0.4 x its size).
pub fn slot_anchor(geo: &Geom, foot: Pt, slot: Slot) -> Pt {
    let tp = geo.token_px as f32;
    let up = match (geo.view, slot) {
        (View::Stage, Slot::Head) => HEAD_UP_STAGE * tp,
        (View::Stage, Slot::Body) => (geo.token_px / 3) as f32,
        (View::Flat, Slot::Head) => HEAD_UP_FLAT * tp,
        (View::Flat, Slot::Feet) => -0.4 * tp,
        _ => 0.0,
    };
    (foot.0, foot.1 - up)
}

/// Section 3: the px scale of the looks (Stage 1; Flat `flat_token_px / token_px`) and the squash of rings and orbits
/// (Stage 0.75, Flat 1).
pub fn status_scale(geo: &Geom, t: &Tuning) -> (f32, f32) {
    match geo.view {
        View::Stage => (1.0, 0.75),
        View::Flat => (t.flat_token_px as f32 / t.token_px.max(1) as f32, 1.0),
    }
}

/// `p` placed at `at`: lengths times `k` (sizes and widths at least 1 px), rings and orbits squashed, a trail mirrored
/// when `left`, every colour's alpha times `fade` (S3).
fn placed(p: Prim, at: Pt, k: f32, squash: f32, left: bool, fade: f32) -> Prim {
    let n = |v: u8| ((v as f32 * k).round() as u8).max(1);
    let a = |c: Rgba| alpha(c, (c[3] as f32 * fade).round() as u8);
    match p {
        Prim::Sparks(s) => Prim::Sparks(Sparks { at, speed: s.speed * k, gravity: s.gravity * k, size: n(s.size), cols: [a(s.cols[0]), a(s.cols[1])], ..s }),
        Prim::Ring(r) => Prim::Ring(Ring { at, r0: r.r0 * k, r1: r.r1 * k, col: a(r.col), squash, ..r }),
        Prim::Orbit(o) => Prim::Orbit(Orbit { at, rx: o.rx * k, ry: o.ry * k * squash, size: n(o.size), cols: [a(o.cols[0]), a(o.cols[1])], ..o }),
        Prim::Flash(f) => Prim::Flash(Flash { at, rx: f.rx * k, ry: f.ry * k, col: a(f.col), ..f }),
        Prim::Trail(t) => Prim::Trail(Trail { at, radius: t.radius * k, width: n(t.width), col: a(t.col), mirror: left, ..t }),
        other => other,
    }
}

/// The seed of unit `unit`'s loop of status `id` (sparks vary per cycle from it, `Looped`).
pub fn status_seed(unit: usize, id: &str) -> u64 {
    let k = status_look(id).and_then(|look| status_looks().iter().position(|l| l.key == look.key)).unwrap_or(0) as u64;
    (unit as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (k << 8) ^ 0x57A7
}

/// The loop of a `Shape::Loop` look on a token whose drawn foot point is `foot` (S5: it follows the slide), facing left
/// when `left`, from clock `start`: feet looks on the ground layer, head and body looks in the air; a pending status at
/// `status_pending_alpha` times its alphas (S3). None for tints and stealth.
#[allow(clippy::too_many_arguments)]
pub fn status_loop(look: &StatusLook, geo: &Geom, t: &Tuning, foot: Pt, left: bool, start: u64, seed: u64, pending: bool) -> Option<Looped> {
    let Shape::Loop { prim, dy, period } = look.shape else { return None };
    let (k, squash) = status_scale(geo, t);
    let (x, y) = slot_anchor(geo, foot, look.slot);
    let fade = if pending { t.status_pending_alpha } else { 1.0 };
    let layer = if look.slot == Slot::Feet { Layer::Ground } else { Layer::Air };
    Some(Looped::new(Effect::new(placed(prim, (x, y + dy * k), k, squash, left, fade), start).on(layer).seeded(seed), period))
}

/// S7: a tint's alpha `t_ms` after its start: `lo` to `hi` and back (a sine over its period; under reduce motion the
/// middle one, still), at most `status_tint_max`, times `status_pending_alpha` while pending. 0 for other looks.
pub fn tint_alpha(look: &StatusLook, t_ms: u64, still: bool, pending: bool, t: &Tuning) -> u8 {
    let Shape::Tint { lo, hi, period, .. } = look.shape else { return 0 };
    let w = if still { 0.5 } else { (1.0 - (std::f32::consts::TAU * (t_ms % period.max(1)) as f32 / period.max(1) as f32).cos()) / 2.0 };
    let a = (lo as f32 + (hi as f32 - lo as f32) * w).min(t.status_tint_max as f32);
    let fade = if pending { t.status_pending_alpha } else { 1.0 };
    (a * fade).round() as u8
}

/// The token's alpha: `STEALTH_ALPHA` while stealthed (pending: that much of the way, S3), else 255.
pub fn token_alpha(drawn: &[Drawn], t: &Tuning) -> u8 {
    match drawn.iter().find(|d| d.look.shape == Shape::Fade) {
        Some(d) => {
            let k = if d.pending { t.status_pending_alpha } else { 1.0 };
            (255.0 - (255 - STEALTH_ALPHA) as f32 * k).round() as u8
        }
        None => 255,
    }
}

/// The tint a token draws at clock `now` (its colour at full alpha and the alpha to draw it at), if any.
pub fn tint_of(drawn: &[Drawn], now: u64, still: bool, t: &Tuning) -> Option<(Rgba, u8)> {
    drawn.iter().find_map(|d| match d.look.shape {
        Shape::Tint { col, .. } => Some((col, tint_alpha(d.look, now.saturating_sub(d.start), still, d.pending, t))),
        _ => None,
    })
}

/// S2: which of a slot's `n` statuses shows `elapsed` wall ms after its list was set: each for `cycle_ms`, in table
/// order, round and round.
pub fn cycle_pick(n: usize, elapsed: u64, cycle_ms: u64) -> usize {
    if n == 0 {
        0
    } else {
        (elapsed / cycle_ms.max(1)) as usize % n
    }
}

/// S2, one slot of a token: the ids it cycles, the wall ms that list was set, the id it draws and the clock ms its loop
/// restarted (0: since the list changed, the status's own start).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SlotShow {
    pub ids: Vec<&'static str>,
    pub since_wall: u64,
    pub drawn: Option<&'static str>,
    pub from: u64,
}

impl SlotShow {
    /// The id this slot draws among `ids` (table order) at wall ms `wall` and clock ms `now`, and the clock ms its loop
    /// restarted: a new list starts the cycle again; a switch by the cycle restarts the loop (SQ4).
    pub fn pick(&mut self, ids: &[&'static str], wall: u64, now: u64, cycle_ms: u64) -> Option<(&'static str, u64)> {
        if self.ids != ids {
            self.ids = ids.to_vec();
            self.since_wall = wall;
            if self.drawn != ids.first().copied() {
                self.drawn = ids.first().copied();
                self.from = 0;
            }
        }
        let id = *ids.get(cycle_pick(ids.len(), wall.saturating_sub(self.since_wall), cycle_ms))?;
        if self.drawn != Some(id) {
            self.drawn = Some(id);
            self.from = now;
        }
        Some((id, self.from))
    }
}

/// A status a token shows (`UnitAnim::marks`): its id, pending only, and the clock ms its look starts (S5: its burst's).
pub type MarkOn = (&'static str, bool, u64);

/// One look a token draws this frame: the status id, its look row, pending only, the clock ms its loop starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drawn {
    pub id: &'static str,
    pub look: &'static StatusLook,
    pub pending: bool,
    pub start: u64,
}

/// S1-S2: the looks a token showing `marks` (table order) draws at wall ms `wall` and clock ms `now`, in slot order
/// head, body, feet, tint, then stealth's alpha (S9's order): one per slot, cycling every `cycle_ms`.
pub fn status_frame(marks: &[MarkOn], slots: &mut [SlotShow; 4], wall: u64, now: u64, cycle_ms: u64) -> Vec<Drawn> {
    let mut out = Vec::new();
    for (slot, show) in SLOTS.iter().zip(slots.iter_mut()) {
        let ids: Vec<&'static str> = marks.iter().filter(|m| status_look(m.0).is_some_and(|l| l.slot == *slot)).map(|m| m.0).collect();
        if let Some((id, from)) = show.pick(&ids, wall, now, cycle_ms) {
            if let (Some(m), Some(look)) = (marks.iter().find(|m| m.0 == id), status_look(id)) {
                out.push(Drawn { id, look, pending: m.1, start: m.2.max(from) });
            }
        }
    }
    if let Some(m) = marks.iter().find(|m| status_look(m.0).is_some_and(|l| l.slot == Slot::Alpha)) {
        out.extend(status_look(m.0).map(|look| Drawn { id: m.0, look, pending: m.1, start: m.2 }));
    }
    out
}

/// A look's first colour (the burst's; S4). None for stealth.
pub fn first_col(look: &StatusLook) -> Option<Rgba> {
    match look.shape {
        Shape::Loop { prim, .. } => match prim {
            Prim::Sparks(s) => Some(s.cols[0]),
            Prim::Orbit(o) => Some(o.cols[0]),
            Prim::Ring(r) => Some(r.col),
            Prim::Flash(f) => Some(f.col),
            Prim::Trail(t) => Some(t.col),
            Prim::Beam(b) => Some(b.core),
            Prim::Projectile(_) => None,
        },
        Shape::Tint { col, .. } => Some(col),
        Shape::Fade => None,
    }
}

/// S4: the apply burst of `look` on a token at `foot`, at clock `at`: a Ring r0 3 to r1 10 at alpha 200 for 220 ms at
/// the chest in its first colour, in the air (scaled and squashed as the looks). None for stealth (no colour).
pub fn apply_burst(look: &StatusLook, geo: &Geom, t: &Tuning, foot: Pt, at: u64) -> Option<Effect> {
    let col = first_col(look)?;
    let (k, squash) = status_scale(geo, t);
    let ring = Ring { at: slot_anchor(geo, foot, Slot::Body), r0: 3.0 * k, r1: 10.0 * k, ms: BURST_MS, col: alpha(col, 200), squash };
    Some(Effect::new(ring, at))
}

/// PR5-53 pass 2: the frozen effect library, the FX tests' looks (test fixture `tests/fixtures/fx_library.json`): the
/// preset rows the seed `vfxdata1` wrote (`entries`) and the looks the code's tables drew before pass 2 removed them
/// (`looks`, `status`: their `Debug` text, recorded from those tables), so the tests read the old looks and the parity
/// test pins the game data to them.
#[cfg(test)]
pub(crate) mod library {
    use super::*;
    use std::sync::OnceLock;

    pub fn doc() -> &'static serde_json::Value {
        static DOC: OnceLock<serde_json::Value> = OnceLock::new();
        DOC.get_or_init(|| {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fx_library.json");
            serde_json::from_str(&std::fs::read_to_string(&path).expect("the frozen library fixture")).expect("valid JSON")
        })
    }

    /// The fixture's preset rows (in file order).
    pub fn presets() -> &'static Presets {
        static P: OnceLock<Presets> = OnceLock::new();
        P.get_or_init(|| emberwake_data::Catalog::from_value(&serde_json::json!({ "fx_presets": doc()["entries"] })).fx_presets)
    }

    /// The look of the fixture's row `key` (any role but status).
    pub fn look(key: &str) -> Style {
        style_of(presets().get(key).unwrap_or_else(|| panic!("the frozen library has {key}")))
    }

    /// Sets the status look table to the fixture's (the battle screens set the shipped data's, the same rows).
    pub fn install() {
        install_status_looks(presets());
    }

    fn role(r: &str) -> FxRole {
        match r {
            "blow" => FxRole::Blow,
            "shot" => FxRole::Shot,
            "strike" => FxRole::Strike,
            "support" => FxRole::Support,
            _ => panic!("no action role {r}"),
        }
    }

    /// The frozen action looks in the old tables' order (blows, shots, the flask, strikes, the reach bolt, supports):
    /// role, key and the look's `Debug` text.
    pub fn looks() -> Vec<(FxRole, &'static str, &'static str)> {
        doc()["looks"].as_array().expect("looks").iter().map(|l| (role(l["role"].as_str().unwrap()), l["key"].as_str().unwrap(), l["look"].as_str().unwrap())).collect()
    }

    /// The frozen status looks in the old table's order: key and the `Debug` text of its slot and shape.
    pub fn status() -> Vec<(&'static str, &'static str)> {
        doc()["status"].as_array().expect("status").iter().map(|l| (l["key"].as_str().unwrap(), l["look"].as_str().unwrap())).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegis_ui::tuning::Tuned;
    use serde_json::json;

    // PR5-53 pass 2: the hues the old tables named (the frozen library's colours) and two of their sizes
    const GOLD: Rgba = [0xfb, 0xbf, 0x24, 255];
    const ORCHID: Rgba = [0xc0, 0x84, 0xfc, 255];
    const CYAN: Rgba = [0x06, 0xb6, 0xd4, 255];
    const VIOLET: Rgba = [0x93, 0x33, 0xea, 255];
    const AIM_RING_PX_PER_CELL: f32 = 32.0 * 0.6;
    const SMITE_DROP_PX: f32 = 48.0;

    /// The frozen library's look of key `key` (`library::look`).
    fn lk(key: &str) -> Style {
        library::look(key)
    }

    /// `super::status_look` over the frozen library's status table.
    fn status_look(id: &str) -> Option<&'static StatusLook> {
        library::install();
        super::status_look(id)
    }

    /// An `Act` over the frozen library's presets.
    fn act<'a>(kind: &'a str, fx: &'a str, family: Option<&'a FamilyLook>, ranged: bool, dist: i32) -> Act<'a> {
        Act { presets: Some(library::presets()), ..Act::new(kind, fx, family, ranged, dist) }
    }

    /// A weapon family's look (PR5-33: the item family row's `fx` and `fx_far`).
    fn fam(fx: &str, far: &str) -> Option<&'static FamilyLook> {
        Some(Box::leak(Box::new(FamilyLook { fx: fx.into(), fx_far: far.into(), ..FamilyLook::default() })))
    }

    fn delivery(a: Act) -> Delivery {
        style(a).delivery
    }

    /// L1 (4.3, 4.4.1-4.4.2; PR5-33: the looks by the data's keys): a slash family's strike on an adjacent foe swings
    /// the sword trail; an arrow family's shot 4 cells away flies an arrow; a strike 3 cells away by a family with the
    /// arcane look at range the arcane bolt; the fists ring (no trail); a bludgeon at 3 cells with no skill look the
    /// generic reach bolt, adjacent its blunt blow; a skill's own look first; no family row the slash.
    #[test]
    fn an_action_gets_the_look_of_its_kind_weapon_and_range() {
        use aegis_ui::fx::Look;
        let sword = style(act("attack", "", fam("slash", ""), false, 1));
        assert_eq!(sword.swing, Some(Swing { radius: 13.0, from_deg: -60.0, to_deg: 50.0, width: 2, col: STEEL }));
        assert_eq!(sword.hit.sparks.map(|b| (b.count, b.cols)), Some((6, [STEEL, LINEN])));
        assert_eq!(style(act("attack", "", None, false, 1)), sword, "no family row: the slash");
        assert_eq!(style(act("attack", "", fam("no_such_look", ""), false, 1)), NEUTRAL_BLOW, "an unknown key: the neutral blow (PR5-53 pass 2)");
        let bow = style(act("attack", "", fam("arrow", ""), true, 4));
        assert_eq!(bow.shot, Some(Look::Arrow { len: 7.0, shaft: LINEN, head: STEEL }));
        assert!(bow.swing.is_none());
        assert_eq!(style(act("attack", "", None, true, 4)), bow, "a ranged weapon without a row: the arrow");
        assert_eq!(style(act("attack", "", fam("bolt", ""), true, 4)).shot, Some(Look::Bolt { len: 5.0, shaft: STEEL, head: LINEN }));
        assert_eq!(style(act("attack", "", fam("stone", ""), true, 4)).shot, Some(Look::Stone { size: 2.0, col: ASH, hi: LINEN }));
        assert_eq!(style(act("attack", "", fam("slash", "arcane_orb"), false, 3)), lk("arcane_orb"));
        assert_eq!(style(act("attack", "arcane_orb", fam("slash", ""), false, 1)), lk("arcane_orb"), "the skill row first");
        let fist = style(act("attack", "", fam("fists", ""), false, 1));
        assert_eq!((fist.delivery, fist.swing, fist.hit.ring.map(|r| (r.r0, r.r1))), (Delivery::Melee, None, Some((2.0, 7.0))));
        assert_eq!(style(act("attack", "", fam("bludgeon", ""), false, 3)), lk("reach_bolt"));
        assert_eq!(style(act("attack", "", fam("bludgeon", "arcane_orb"), false, 1)), lk("bludgeon"), "an adjacent staff is a blunt blow");
        assert_eq!(style(act("attack", "bash_ring", fam("slash", ""), false, 1)), lk("bash_ring"));
        assert_eq!(style(act("support", "", None, false, 1)).delivery, Delivery::Cast);
        assert_eq!(style(act("", "", fam("slash", ""), false, 0)), NONE);
        assert_eq!(style(act("support", "bash_ring", None, false, 1)), lk("bash_ring"), "a strike look wins on any kind");
        assert_eq!(style(act("attack", "ward_ring", fam("stab", ""), false, 1)), lk("stab"), "a support look only on a support");
    }

    /// PR5-33: a weapon's family look is its item family row's (the catalog's `family_looks`); no weapon ("" or the
    /// kit's `unarmed` token) is the kit's fist family; a family without a row has none; `popped` reads the skill row's
    /// `fx` and the main weapon's family.
    #[test]
    fn the_family_look_is_the_family_rows_and_no_weapon_is_the_fist_family() {
        let cat = emberwake_data::Catalog::from_value(&json!({
            "item_families": [
                {"id": emberwake_rules::damage::FIST, "item_type": "WEAPON", "fx": "fists", "attack_clips": ["jab"]},
                {"id": "pike", "item_type": "WEAPON", "fx": "stab", "fx_far": "arcane_orb"},
            ],
            "skills": [{"id": "lob", "name": "Lob", "kind": "ATTACK", "fx": "fire_lob", "clip": "throw"}],
            "fx_presets": library::doc()["entries"].clone(),
        }));
        let fist = cat.family_looks.get(emberwake_rules::damage::FIST);
        assert!(fist.is_some());
        assert_eq!((family_look(&cat, ""), family_look(&cat, "unarmed")), (fist, fist));
        assert_eq!(family_look(&cat, "pike").map(|f| (f.fx.as_str(), f.fx_far.as_str())), Some(("stab", "arcane_orb")));
        assert_eq!(family_look(&cat, "no_such_family"), None);
        let lob = cat.skills.iter().find(|s| s.id == "lob");
        assert_eq!(lob.map(|s| (s.fx.as_str(), s.clip.as_str())), Some(("fire_lob", "throw")));
        let cmd = emberwake_battle::command::CmdKind::Support { target: 1, skill: 0, last_heal: 0, last_status: String::new(), last_cleansed: Vec::new() };
        let a = Act::popped(&cmd, 0, lob, None, 1, &cat);
        assert_eq!((a.kind, a.fx, a.family), ("support", "fire_lob", fist), "no weapon: the fist family");
        assert_eq!(style(a), lk("fire_lob"), "the skill's strike look first");
        assert_eq!(style(Act::popped(&cmd, 0, None, None, 1, &cat)), lk("heal_motes"), "no skill: the support's mend motes");
    }

    fn sparks_of(es: &[Effect]) -> Vec<Sparks> {
        es.iter().filter_map(|e| if let aegis_ui::fx::Prim::Sparks(s) = e.prim { Some(s) } else { None }).collect()
    }

    /// L8 (4.3): a crit (a hit event with a critical) doubles the sparks and makes the second colour the crit hue; a
    /// hit for 0 halves them in Steel; a miss has none; the ring stays.
    #[test]
    fn a_crit_doubles_the_sparks_in_the_crit_hue_and_a_hit_for_0_halves_them() {
        let t = tuning();
        let crit = Mods::of(&[EventKind::Hit { crit: true, zero: false }], true);
        let zero = Mods::of(&[EventKind::Hit { crit: false, zero: true }], false);
        let miss = Mods::of(&[EventKind::Miss], false);
        let plain = Mods::of(&[EventKind::Hit { crit: false, zero: false }], true);
        assert_eq!((crit.crit, zero.zero, miss.miss, plain), (true, true, true, Mods::default()));
        let mace = lk("bludgeon");
        let base = mace.hit.sparks.unwrap();
        let pl = Place { from: (100.0, 100.0), to: (132.0, 100.0), squash: 1.0, vertical: false };
        let spot = |p: Pt| Spot { chest: p, foot: (p.0, p.1 + 10.0) };
        let at = |m: Mods| impact_effects(&mace, m, pl, &[spot(pl.to)], 500, 7, &t);
        let s = sparks_of(&at(plain));
        assert_eq!((s.len(), s[0].count, s[0].cols, s[0].ms), (1, base.count, base.cols, t.spark_ms as u32));
        let c = sparks_of(&at(crit));
        assert_eq!((c[0].count, c[0].cols), (base.count * 2, [base.cols[0], CRIT]));
        let z = sparks_of(&at(zero));
        assert_eq!((z[0].count, z[0].cols), (base.count / 2, [STEEL, STEEL]));
        assert!(sparks_of(&at(miss)).is_empty(), "a miss has no sparks");
        assert_eq!(at(miss).len(), 1, "the ring stays");
        assert_eq!(s[0].dir_deg, 0.0, "sparks fly along the attack (to the right)");
        assert_eq!(impact_effects(&mace, plain, pl, &[spot(pl.to), spot((164.0, 100.0))], 500, 7, &t).len(), 4, "each struck unit gets the row");
    }

    /// 4.2 step 2 with slice 2's effects: a swing's trail ends its sweep (60 % of `trail_ms`) at the impact, never
    /// starting before `t0`; a projectile leaves 6 px out from the actor and lands on the target at the impact.
    #[test]
    fn the_delivery_reaches_the_target_at_the_impact() {
        let t = tuning();
        let pl = Place { from: (100.0, 100.0), to: (60.0, 100.0), squash: 0.75, vertical: false };
        let none = Mods::default();
        let sword = lk("slash");
        let e = delivery_effects(&sword, pl, &[], none, 1000, 1000 + 270, 3, &t);
        let aegis_ui::fx::Prim::Trail(tr) = e[0].prim else { panic!("a trail") };
        assert_eq!((e.len(), e[0].start, tr.ms as u64, tr.mirror, tr.squash), (1, 1270 - t.trail_ms * 6 / 10, t.trail_ms, true, 0.75), "a target on the left mirrors it");
        assert_eq!(delivery_effects(&sword, pl, &[], none, 1000, 1000 + 20, 3, &t)[0].start, 1000, "never before t0");
        let bow = lk("arrow");
        let e = delivery_effects(&bow, pl, &[], none, 1000, 1500, 3, &t);
        let aegis_ui::fx::Prim::Projectile(p) = e[0].prim else { panic!("a projectile") };
        assert_eq!((p.from, p.to, e[0].end()), ((94.0, 100.0), pl.to, 1500));
        assert_eq!(p.travel_ms as u64, travel_ms(34.0, 560.0, &t));
        assert!(delivery_effects(&lk("fists"), pl, &[], none, 1000, 1100, 3, &t).is_empty(), "a fist has no trail");
    }

    /// L9's rules (4.5): a skill of 3 or more blocks that lowered HP shakes `heavy`, a 2-block one does not, nor a
    /// 3-block miss; a break does; of several phase presets the strongest wins; an unknown name starts none.
    #[test]
    fn heavy_hits_and_breaks_shake_and_phases_take_the_strongest() {
        assert!(heavy_shake(3, true, false) && !heavy_shake(2, true, false) && !heavy_shake(3, false, false));
        assert!(heavy_shake(1, false, true), "a break");
        assert!(broke(&[EventKind::Break { unit: 1 }]) && !broke(&[EventKind::Hit { crit: false, zero: false }]));
        let table = ShakeTable::default();
        assert_eq!(strongest(["toll", "tremor"], &table), table.get("tremor"), "the same px, the longer one");
        assert_eq!(strongest(["quake", "jolt"], &table), table.get("quake"));
        assert_eq!(strongest(["boom"], &table), None);
    }

    /// L1 (the delivery part of 4.3): a slash adjacent swings; an arrow family at 4 cells shoots; a family with the
    /// arcane look at range flies the arcane bolt at 3 cells; fists strike; a bludgeon at 3 cells with no skill look
    /// flies the reach bolt.
    #[test]
    fn an_action_gets_the_delivery_of_its_kind_weapon_and_range() {
        assert_eq!(delivery(act("attack", "", fam("slash", ""), false, 1)), Delivery::Melee);
        assert_eq!(delivery(act("attack", "", fam("arrow", ""), true, 4)), Delivery::Shot { speed: 560.0, arc: 6.0 });
        assert_eq!(delivery(act("attack", "", fam("bolt", ""), true, 4)), Delivery::Shot { speed: 720.0, arc: 2.0 });
        assert_eq!(delivery(act("attack", "", fam("stone", ""), true, 2)), Delivery::Shot { speed: 480.0, arc: 8.0 });
        assert_eq!(delivery(act("attack", "", fam("slash", "arcane_orb"), false, 3)), Delivery::Shot { speed: 420.0, arc: 0.0 }, "the arcane bolt");
        assert_eq!(delivery(Act { magic: true, ..act("area", "", fam("slash", ""), false, 2) }), Delivery::Shot { speed: 420.0, arc: 0.0 }, "magic damage");
        assert_eq!(delivery(act("attack", "", fam("fists", ""), false, 1)), Delivery::Melee, "a brawler without a weapon");
        assert_eq!(delivery(act("attack", "", fam("bludgeon", ""), false, 3)), Delivery::Shot { speed: 480.0, arc: 0.0 }, "the reach bolt");
        assert_eq!(delivery(act("attack", "arcane_orb", fam("fists", ""), false, 1)), Delivery::Shot { speed: 420.0, arc: 0.0 }, "the skill row first");
        assert_eq!(delivery(act("attack", "bash_ring", fam("slash", ""), false, 1)), Delivery::Melee);
        assert_eq!(delivery(act("support", "", fam("bludgeon", ""), false, 2)), Delivery::Cast);
        assert_eq!(delivery(Act { on_self: true, ..act("item", "", None, false, 0) }), Delivery::Cast);
        assert_eq!(delivery(act("item", "", None, false, 2)), Delivery::Shot { speed: 420.0, arc: 10.0 }, "FX1-L2: a flask thrown to another unit");
        assert_eq!(delivery(act("", "", fam("slash", ""), false, 0)), Delivery::None);
    }

    fn tuning() -> Tuning {
        Tuning::from_json(&json!({}))
    }

    /// L2: a blow lands at `t0 + melee_hit_ms` (no clip impact) or at the clip's impact frame; an arrow over 160 px at
    /// 560 px/s flies 286 ms, clamped to `travel_max_ms`, and lands at `t0 + launch_ms + 260`; a 20 px shot lands at
    /// `t0 + launch_ms + travel_min_ms`.
    #[test]
    fn the_impact_comes_at_the_clip_frame_the_flight_or_the_tuned_times() {
        let t = tuning();
        let t0 = 1000;
        assert_eq!(impact_at(Delivery::Melee, t0, None, 0.0, &t), Some(t0 + t.melee_hit_ms));
        assert_eq!(impact_at(Delivery::Melee, t0, Some(270), 0.0, &t), Some(t0 + 270), "the clip's impact frame wins");
        let bow = Delivery::Shot { speed: 560.0, arc: 6.0 };
        assert_eq!((160.0f32 / 560.0 * 1000.0).round() as u64, 286);
        assert_eq!(travel_ms(160.0, 560.0, &t), t.travel_max_ms);
        assert_eq!(impact_at(bow, t0, None, 160.0, &t), Some(t0 + t.launch_ms + t.travel_max_ms));
        assert_eq!((t.launch_ms, t.travel_max_ms, t.travel_min_ms), (70, 260, 60), "the spec's defaults (L2: t0 + 330, t0 + 70 + 60)");
        assert_eq!(impact_at(bow, t0, None, 20.0, &t), Some(t0 + t.launch_ms + t.travel_min_ms));
        assert_eq!(impact_at(bow, t0, Some(560), 20.0, &t), Some(t0 + 560 + t.travel_min_ms), "the shot leaves at the clip's release");
        let mut off = tuning();
        off.shot_from_clip = false;
        assert_eq!(impact_at(bow, t0, Some(560), 20.0, &off), Some(t0 + off.launch_ms + off.travel_min_ms), "shot_from_clip off: launch_ms");
        assert_eq!(impact_at(Delivery::Cast, t0, Some(999), 50.0, &t), Some(t0 + t.launch_ms));
        assert_eq!(impact_at(Delivery::None, t0, None, 50.0, &t), None);
    }

    /// L10: the struck token sits +px and -px on alternate 30 ms windows during `hit_flash_ms`, 0 after it and never
    /// under reduce motion.
    #[test]
    fn the_struck_token_shakes_both_ways_then_rests() {
        let flash = 180;
        let xs: Vec<i32> = (0..flash).step_by(30).map(|t| token_shake(1, t, flash, false)).collect();
        assert_eq!(xs, [1, -1, 1, -1, 1, -1]);
        assert_eq!((token_shake(1, 29, flash, false), token_shake(1, 30, flash, false)), (1, -1), "the switch at 30 ms");
        assert_eq!(token_shake(1, flash, flash, false), 0);
        assert!((0..flash).all(|t| token_shake(1, t, flash, true) == 0), "reduce motion");
    }

    /// L17 (FX1 5.1, from FX1-S): the kit check's own copy of the shake preset names equals the engine's.
    #[test]
    fn the_kit_shake_presets_are_the_engines() {
        assert_eq!(emberwake_data::SHAKE_PRESETS, aegis_ui::fx::SHAKE_PRESETS);
    }

    /// L13: both views' anchors: the Stage's chest point (STAGE1 3), the Flat token's centre raised 2 px; a shot's path
    /// starts 6 px out from the actor.
    #[test]
    fn effects_anchor_at_the_chest_on_the_stage_and_the_raised_centre_flat() {
        let t = tuning();
        let c = V2::new(3, 4);
        let stage = Geom::new(View::Stage, &t);
        let (fx, fy) = stage.foot(c);
        assert_eq!(anchor(&stage, c), (fx as f32, (fy - t.token_px / 3) as f32));
        let flat = Geom::new(View::Flat, &t);
        let r = flat.token_rect(c, 0, 0);
        assert_eq!(anchor(&flat, c), ((r.x + r.w / 2) as f32, (r.y + r.h / 2) as f32 - 2.0));
        let (a, b) = (anchor(&flat, c), anchor(&flat, V2::new(7, 4)));
        assert_eq!(flight_px(&lk("arrow"), Place { from: a, to: b, squash: 1.0, vertical: false }), (b.0 - a.0) - 6.0);
    }

    // ---- FX1-L2 (M1-M7 and the FX1-L1 follow-ups) -----------------------------------------------------------------

    use aegis_ui::fx::Prim;

    const NO_MODS: Mods = Mods { crit: false, zero: false, miss: false };

    fn kinds(es: &[Effect]) -> Vec<&'static str> {
        es.iter().map(|e| e.kind()).collect()
    }

    fn spot(p: Pt) -> Spot {
        Spot { chest: p, foot: (p.0, p.1 + 13.0) }
    }

    fn place(from: Pt, to: Pt) -> Place {
        Place { from, to, squash: 0.75, vertical: false }
    }

    /// A skill with look key `s`, by a staff (the bludgeon, arcane at range) 3 cells away.
    fn skill(s: &str) -> Style {
        style(act("attack", s, fam("bludgeon", "arcane_orb"), false, 3))
    }

    fn projectiles(es: &[Effect]) -> Vec<(Projectile, u64)> {
        es.iter().filter_map(|e| if let Prim::Projectile(p) = e.prim { Some((p, e.start)) } else { None }).collect()
    }

    /// M1 `hex` (4.4.3): an Orchid orb on a 4 px arc at 360 px/s; an Orchid ring at the impact.
    #[test]
    fn hex_flies_an_orchid_orb_and_rings_the_target() {
        let (t, pl) = (tuning(), place((100.0, 100.0), (196.0, 100.0)));
        let s = skill("curse_orb");
        assert_eq!((s.delivery, s.shot), (Delivery::Shot { speed: 360.0, arc: 4.0 }, Some(Look::Orb { r: 2.0, core: ORCHID, glow: ORCHID, tail: 2 })));
        let d = delivery_effects(&s, pl, &[], NO_MODS, 0, 400, 1, &t);
        assert_eq!((kinds(&d), d[0].end()), (vec!["projectile"], 400));
        let i = impact_effects(&s, NO_MODS, pl, &[spot(pl.to)], 400, 1, &t);
        let Prim::Ring(r) = i[0].prim else { panic!("a ring") };
        assert_eq!((kinds(&i), r.r0, r.r1, r.col), (vec!["ring"], 2.0, 8.0, alpha(ORCHID, 220)));
    }

    /// M1 `arc_lance` (LINE, 4.4.3): a beam from the actor to the line's farthest cell at the impact (as a shot's
    /// release), 4 Orchid sparks on each struck unit.
    #[test]
    fn arc_lance_beams_to_the_last_line_cell_and_sparks_each_struck_unit() {
        let t = tuning();
        let s = skill("beam");
        let line = [(132.0, 100.0), (164.0, 100.0), (196.0, 100.0)];
        let pl = place((100.0, 100.0), line[0]);
        assert_eq!(impact_at(s.delivery, 1000, Some(250), 0.0, &t), Some(1250), "it lands at the clip's release");
        assert_eq!(impact_at(s.delivery, 1000, None, 0.0, &t), Some(1000 + t.launch_ms));
        let d = delivery_effects(&s, pl, &line, NO_MODS, 1000, 1250, 1, &t);
        let Prim::Beam(b) = d[0].prim else { panic!("a beam") };
        assert_eq!((d.len(), b.to, b.from, b.width, b.ms, d[0].start), (1, line[2], (106.0, 100.0), 2, 160, 1250));
        let i = impact_effects(&s, NO_MODS, pl, &[spot(line[0]), spot(line[2])], 1250, 1, &t);
        let counts: Vec<u8> = i.iter().filter_map(|e| if let Prim::Sparks(s) = e.prim { Some(s.count) } else { None }).collect();
        assert_eq!((kinds(&i), counts), (vec!["sparks", "sparks"], vec![4, 4]));
    }

    /// M2 (4.3, 4.4.3): `firebomb` on a BURST that struck 3 units: one orb lobbed to the aim cell, one ring on the aim
    /// (radius 1: 4 to 32 x 0.6 px) and its flash, sparks on the 3 units, all at the orb's impact; `inferno` is the same.
    #[test]
    fn firebomb_lobs_one_orb_to_the_aim_and_bursts_on_each_struck_unit() {
        let t = tuning();
        let s = skill("fire_lob");
        let aim = (196.0, 113.0);
        let pl = place((100.0, 100.0), aim);
        let burst: Vec<Pt> = (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (aim.0 + 32.0 * dx as f32, aim.1 + 24.0 * dy as f32))).collect();
        let at = impact_at(s.delivery, 0, None, flight_px(&s, pl), &t).unwrap() + spread_ms(&s, &burst, aim);
        let d = delivery_effects(&s, pl, &burst, NO_MODS, 0, at, 1, &t);
        let p = projectiles(&d);
        assert_eq!((d.len(), p[0].0.to, p[0].0.arc_px, d[0].end()), (1, aim, 16.0, at), "one orb to the aim, landing at the impact");
        let a = aim_effects(&s, true, aim, 1, false, pl.squash, at, 1);
        let Prim::Ring(r) = a[0].prim else { panic!("the aim ring") };
        assert_eq!((kinds(&a), r.at, r.r0, r.r1, a[0].layer), (vec!["ring", "flash"], aim, 4.0, AIM_RING_PX_PER_CELL, Layer::Ground));
        let Prim::Ring(r2) = aim_effects(&s, true, aim, 2, false, pl.squash, at, 1)[0].prim else { panic!() };
        assert_eq!(r2.r1, 2.0 * AIM_RING_PX_PER_CELL, "the ring grows with the area's radius");
        let units = [spot(burst[0]), spot(burst[4]), spot(burst[8])];
        let i = impact_effects(&s, NO_MODS, pl, &units, at, 1, &t);
        assert_eq!(kinds(&i), vec!["sparks"; 3], "sparks on the 3 struck units and no ring on them");
        assert!(a.iter().chain(&i).all(|e| e.start == at), "all at the orb's impact");
    }

    /// M1 `glacial_burst` (4.4.3): the firebomb's lob in Cyan; a Cyan aim ring without a flash; 8 sparks, gravity 80.
    #[test]
    fn glacial_burst_is_the_firebomb_in_cyan() {
        let s = skill("frost_lob");
        assert_eq!((s.delivery, s.shot), (lk("fire_lob").delivery, Some(Look::Orb { r: 3.0, core: LINEN, glow: CYAN, tail: 3 })));
        let a = aim_effects(&s, true, (0.0, 0.0), 1, false, 0.75, 10, 1);
        let Prim::Ring(r) = a[0].prim else { panic!() };
        assert_eq!((kinds(&a), r.col), (vec!["ring"], alpha(CYAN, 230)));
        let b = s.hit.sparks.unwrap();
        assert_eq!((b.count, b.cols, b.gravity), (8, [CYAN, LINEN], 80.0));
    }

    /// M1 `smite`, `judgement` (4.4.3): a gold orb falls 48 px onto the target's chest at 600 px/s (80 ms); a gold flash
    /// and sparks upward.
    #[test]
    fn smite_drops_a_gold_orb_onto_the_target() {
        let t = tuning();
        let s = skill("falling_orb");
        let pl = place((100.0, 100.0), (196.0, 140.0));
        assert_eq!(flight(&s, pl), ((196.0, 140.0 - SMITE_DROP_PX), (196.0, 140.0)));
        let travel = travel_ms(SMITE_DROP_PX, 600.0, &t);
        assert_eq!(travel, 80);
        let at = impact_at(s.delivery, 0, None, flight_px(&s, pl), &t).unwrap();
        assert_eq!(at, t.launch_ms + travel);
        let p = projectiles(&delivery_effects(&s, pl, &[], NO_MODS, 0, at, 1, &t));
        assert_eq!((p[0].0.from, p[0].0.to, p[0].1 + travel), ((196.0, 92.0), (196.0, 140.0), at));
        let i = impact_effects(&s, NO_MODS, pl, &[spot(pl.to)], at, 1, &t);
        let Prim::Sparks(sp) = i[1].prim else { panic!() };
        assert_eq!((kinds(&i), sp.dir_deg, sp.cols), (vec!["flash", "sparks"], -90.0, [GOLD, LINEN]));
    }

    /// M3 (4.4.3 `volley`, PLUS): one bow arrow per area cell, at most 5, launched 30 ms apart; the arrow to the aim
    /// leaves last and lands at the impact; bow sparks per struck unit.
    #[test]
    fn volley_looses_one_arrow_per_cell_30_ms_apart_at_most_5() {
        let t = tuning();
        let s = skill("arrow_volley");
        let aim = (260.0, 113.0);
        let pl = place((100.0, 100.0), aim);
        let plus = [aim, (228.0, 113.0), (292.0, 113.0), (260.0, 89.0), (260.0, 137.0)];
        assert_eq!(spread_ms(&s, &plus, aim), 4 * VOLLEY_GAP_MS);
        let at = impact_at(s.delivery, 0, None, flight_px(&s, pl), &t).unwrap() + spread_ms(&s, &plus, aim);
        let p = projectiles(&delivery_effects(&s, pl, &plus, NO_MODS, 0, at, 1, &t));
        assert_eq!(p.len(), 5);
        assert!(p.windows(2).all(|w| w[1].1 == w[0].1 + VOLLEY_GAP_MS), "30 ms apart: {:?}", p.iter().map(|x| x.1).collect::<Vec<_>>());
        assert!(p.iter().all(|x| x.0.look == Look::Arrow { len: 7.0, shaft: LINEN, head: STEEL }));
        let mut ends: Vec<Pt> = p.iter().map(|x| x.0.to).collect();
        assert_eq!(ends.pop(), Some(aim), "the aim's arrow last");
        assert!(plus[1..].iter().all(|c| ends.contains(c)), "one arrow per cell");
        assert_eq!(p[4].1 + p[4].0.travel_ms as u64, at, "it lands at the impact");
        let seven: Vec<Pt> = (0..7).map(|k| (200.0 + 32.0 * k as f32, 113.0)).collect();
        assert_eq!(volley_targets(&s, &seven, seven[3]).len(), 5, "at most 5");
        assert_eq!(s.hit.sparks, lk("arrow").hit.sparks);
    }

    /// M1 `shockwave` (LINE, 4.4.3): Ash rings on each line cell on the ground layer, 40 ms apart from the actor out,
    /// the last at the impact; 5 Ash sparks per struck unit, gravity 160.
    #[test]
    fn shockwave_rings_each_line_cell_from_the_actor_out() {
        let t = tuning();
        let s = skill("ground_wave");
        let line = [(196.0, 100.0), (132.0, 100.0), (164.0, 100.0)];
        let pl = place((100.0, 100.0), line[1]);
        let at = impact_at(s.delivery, 0, None, 0.0, &t).unwrap() + spread_ms(&s, &line, pl.to);
        assert_eq!(at, t.melee_hit_ms + 2 * WAVE_GAP_MS);
        let d = delivery_effects(&s, pl, &line, NO_MODS, 0, at, 1, &t);
        let rings: Vec<(Pt, u64, Layer)> = d.iter().filter_map(|e| if let Prim::Ring(r) = e.prim { Some((r.at, e.start, e.layer)) } else { None }).collect();
        let want = [(line[1], t.melee_hit_ms), (line[2], t.melee_hit_ms + WAVE_GAP_MS), (line[0], at)];
        assert_eq!(rings, want.map(|(p, s)| (p, s, Layer::Ground)).to_vec());
        let b = s.hit.sparks.unwrap();
        assert_eq!((b.count, b.cols, b.gravity), (5, [ASH, ASH], 160.0));
    }

    /// M1 `sweep_kick`, `cyclone_kick` (RING since W2-4; look `sweep`) and `haymaker`, `crushing_blow` (4.4.3; look
    /// `heavy_blow`): the sweep's wide Linen trail at the actor with the fist's impact; the haymaker's short trail, ring
    /// and sparks; the dash rows (no look of their own) take the family's.
    #[test]
    fn sweeps_haymakers_and_dashes_take_their_rows() {
        let sweep = skill("sweep");
        assert_eq!((sweep.delivery, sweep.swing, sweep.hit), (Delivery::Melee, Some(Swing { radius: 14.0, from_deg: -150.0, to_deg: 150.0, width: 2, col: LINEN }), lk("fists").hit));
        let hay = skill("heavy_blow");
        assert_eq!(hay.swing, Some(Swing { radius: 10.0, from_deg: -40.0, to_deg: 60.0, width: 2, col: LINEN }));
        assert_eq!((hay.hit.ring.map(|r| (r.r0, r.r1, r.col)), hay.hit.sparks.map(|b| (b.count, b.cols))), (Some((2.0, 9.0, alpha(LINEN, 220))), Some((7, [LINEN, ASH]))));
        for dash in ["", "no_such_look"] {
            assert_eq!(style(act("attack", dash, fam("stab", ""), false, 1)), lk("stab"), "{dash:?}");
        }
    }

    /// M4 (4.4.4): `mend` (and any support without a key) rises gold motes from the target's foot point for 500 ms with a
    /// soft flash at its chest; `purify` in Cyan; `aegis` a Cyan ring at the chest; `rally` a ring at the actor's chest.
    #[test]
    fn support_shows_motes_rings_or_a_ring_on_the_actor() {
        let t = tuning();
        let mend = style(act("support", "", None, false, 2));
        assert_eq!(mend.delivery, Delivery::Cast);
        assert_eq!(style(act("support", "no_such_look", None, false, 2)), NEUTRAL_SUPPORT, "a key without a row: the neutral support (PR5-53 pass 2)");
        let target = spot((196.0, 100.0));
        let i = impact_effects(&mend, NO_MODS, place((100.0, 100.0), target.chest), &[target], 70, 1, &t);
        let Prim::Sparks(m) = i[1].prim else { panic!("motes") };
        assert_eq!((kinds(&i), m.at, m.ms, m.cols, m.dir_deg, m.gravity), (vec!["flash", "sparks"], target.foot, 500, [GOLD, LINEN], -90.0, -30.0));
        let Prim::Flash(f) = i[0].prim else { panic!() };
        assert_eq!(f.at, target.chest);
        assert_eq!(style(act("support", "cleanse_motes", None, false, 1)).hit.sparks.map(|b| b.cols), Some([CYAN, LINEN]));
        let aegis = style(act("support", "ward_ring", None, false, 1));
        assert_eq!(aegis.hit.ring.map(|r| (r.r0, r.r1, r.col, r.ms)), Some((4.0, 12.0, alpha(CYAN, 220), 260)));
        let rally = style(act("support", "rally_ring", None, false, 1));
        assert!(rally.on_actor);
        assert_eq!(rally.hit.ring.map(|r| (r.r0, r.r1)), Some((4.0, 20.0)));
    }

    /// M5 (4.4.4): an item on another unit flies a flask (420 px/s, arc 10) before its case; on its user it does not; a
    /// damage consumable shows the firebomb's impact on its target, a heal the mend motes.
    #[test]
    fn an_item_on_another_unit_throws_a_flask_first() {
        let t = tuning();
        let other = style(act("item", "", None, false, 2));
        assert_eq!((other.delivery, other.shot), (Delivery::Shot { speed: 420.0, arc: 10.0 }, Some(lk("flask").shot.unwrap())));
        assert_eq!(other.hit, lk("heal_motes").hit, "a heal: the motes");
        let pl = place((100.0, 100.0), (164.0, 100.0));
        let d = delivery_effects(&other, pl, &[], NO_MODS, 0, 300, 1, &t);
        assert_eq!(projectiles(&d)[0].0.look, lk("flask").shot.unwrap());
        let own = style(Act { on_self: true, ..act("item", "", None, false, 0) });
        assert_eq!((own.delivery, own.shot, own.hit), (Delivery::Cast, None, lk("heal_motes").hit));
        assert!(delivery_effects(&own, pl, &[], NO_MODS, 0, 70, 1, &t).is_empty(), "on self: no flask");
        let bomb = style(Act { harms: true, ..act("item", "", None, false, 2) });
        assert_eq!((bomb.shot, bomb.hit, bomb.aim), (Some(lk("flask").shot.unwrap()), lk("fire_lob").hit, lk("fire_lob").aim), "a damage consumable");
    }

    /// M6 (4.4.4): a fall puts an Ash dust ring (3 to 10 px, 300 ms) and dust at the unit's foot point, both on the
    /// ground layer.
    #[test]
    fn a_fall_raises_dust_on_the_ground_layer() {
        let t = tuning();
        let e = fall_effects((50.0, 60.0), 0.75, 900, 1, &t);
        assert_eq!(kinds(&e), vec!["ring", "sparks"]);
        assert!(e.iter().all(|e| e.layer == Layer::Ground && e.start == 900));
        let Prim::Ring(r) = e[0].prim else { panic!() };
        assert_eq!((r.at, r.r0, r.r1, r.ms, r.col), ((50.0, 60.0), 3.0, 10.0, 300, alpha(ASH, 200)));
        let Prim::Sparks(s) = e[1].prim else { panic!() };
        assert_eq!((s.count, s.size, s.cols, s.gravity), (6, 2, [ASH, LINEN], 120.0));
    }

    /// M7 (4.3): a missed shot flies 8 px past its target at the same speed (it still passes the target at the impact);
    /// the target steps 3 px away over 80 ms and back over 140 ms, along the attack.
    #[test]
    fn a_miss_overshoots_and_the_target_steps_aside_and_back() {
        let t = tuning();
        let bow = lk("arrow");
        let pl = place((100.0, 100.0), (200.0, 100.0));
        let miss = Mods { miss: true, ..NO_MODS };
        let hit = projectiles(&delivery_effects(&bow, pl, &[], NO_MODS, 0, 500, 1, &t))[0];
        let over = projectiles(&delivery_effects(&bow, pl, &[], miss, 0, 500, 1, &t))[0];
        assert_eq!((over.0.to, over.1), ((208.0, 100.0), hit.1), "8 px past, launched as the hit");
        assert!(over.0.travel_ms > hit.0.travel_ms, "the longer flight at the same speed");
        assert_eq!((sidestep_px(0), sidestep_px(SIDESTEP_OUT_MS), sidestep_px(SIDESTEP_OUT_MS + SIDESTEP_BACK_MS)), (0.0, SIDESTEP_PX, 0.0));
        assert!((0..400).all(|a| sidestep_px(a) <= SIDESTEP_PX));
        let steps = [(4, 1000, unit_dir(pl.from, pl.to))];
        assert_eq!(sidestep_of(&steps, 4, 1000 + SIDESTEP_OUT_MS), (3, 0), "away from the attacker");
        assert_eq!(sidestep_of(&steps, 4, 1000 + 400), (0, 0));
        assert_eq!(sidestep_of(&steps, 5, 1000 + SIDESTEP_OUT_MS), (0, 0), "only the target");
    }

    /// FX1-L1 follow-up (4.4.1, DIR4-G): a swing at a target straight below or above turns its trail toward it (by the
    /// attack's angle, unmirrored); a side swing keeps its table angles.
    #[test]
    fn a_swing_up_or_down_turns_toward_its_target() {
        let t = tuning();
        let sword = lk("slash");
        let trail = |pl: Place| match delivery_effects(&sword, pl, &[], NO_MODS, 0, 200, 1, &t)[0].prim {
            Prim::Trail(tr) => (tr.from_deg, tr.to_deg, tr.mirror),
            _ => panic!("a trail"),
        };
        assert_eq!(trail(place((100.0, 100.0), (132.0, 100.0))), (-60.0, 50.0, false));
        let down = Place { vertical: true, ..place((100.0, 100.0), (100.0, 124.0)) };
        assert_eq!(trail(down), (30.0, 140.0, false), "down: turned 90 deg");
        let up = Place { vertical: true, ..place((100.0, 100.0), (100.0, 76.0)) };
        assert_eq!(trail(up), (-150.0, -40.0, false), "up: turned -90 deg");
    }

    /// FX1-L1 follow-up: an area that struck 12 units keeps its impact within `IMPACT_BUDGET` (under the live list's
    /// cap), every unit's sparks and the aim's ring first, dropping flashes before rings.
    #[test]
    fn a_wide_area_hit_keeps_within_the_budget_sparks_first() {
        let t = tuning();
        let s = Style { hit: Hit { flash: bloom(4.0, 3.0, LINEN, 120, 100), ..lk("bludgeon").hit }, ..NONE };
        let pl = place((100.0, 100.0), (200.0, 100.0));
        let units: Vec<Spot> = (0..12).map(|k| spot((150.0 + 10.0 * k as f32, 120.0))).collect();
        let mut all = aim_effects(&s, true, pl.to, 1, false, pl.squash, 500, 1);
        all.extend(impact_effects(&s, NO_MODS, pl, &units, 500, 1, &t));
        assert!(all.len() > MAX_LIVE, "{} effects", all.len());
        let kept = budget(all.clone(), IMPACT_BUDGET);
        let count = |es: &[Effect], k: &str| es.iter().filter(|e| e.kind() == k).count();
        assert_eq!(kept.len(), IMPACT_BUDGET);
        assert_eq!((count(&kept, "sparks"), count(&kept, "flash")), (12, 0), "every unit's sparks; flashes go first");
        assert_eq!(kept[0], all[0], "the aim ring stays, in its place");
        assert_eq!(budget(all[..5].to_vec(), IMPACT_BUDGET), all[..5].to_vec(), "under the budget: unchanged");
    }

    /// FX1-L1 follow-up (4.2 step 8): a break's or a phase's shake seed comes from the round, the block and its key,
    /// not the clock.
    #[test]
    fn shake_seeds_come_from_the_round_block_and_key() {
        assert_eq!(shake_seed(2, 3, BREAK_KEY), shake_seed(2, 3, BREAK_KEY));
        assert_ne!(shake_seed(2, 3, 0), shake_seed(2, 3, 1), "another phase");
        assert_ne!(shake_seed(2, 3, 0), shake_seed(2, 4, 0), "another block");
        assert_ne!(shake_seed(2, 3, 0), shake_seed(3, 3, 0), "another round");
    }

    // ---- STATUSFX1-L (spec section 4 acceptance) ---------------------------------------------------------------------

    fn marks(ids: &[&'static str]) -> Vec<MarkOn> {
        library::install();
        ids.iter().map(|&id| (id, false, 0)).collect()
    }

    fn ids(d: &[Drawn]) -> Vec<&'static str> {
        d.iter().map(|x| x.id).collect()
    }

    fn prim_at(p: Prim) -> Pt {
        match p {
            Prim::Sparks(s) => s.at,
            Prim::Ring(r) => r.at,
            Prim::Orbit(o) => o.at,
            Prim::Flash(f) => f.at,
            Prim::Trail(t) => t.at,
            Prim::Beam(b) => b.from,
            Prim::Projectile(p) => p.from,
        }
    }

    /// 1 (PR5-33: by the kit status table's `fx`): every status row but `stagger` (WINDUP1's `dazed`) names a look, so a
    /// new row without one fails here; every `fx` is a look key, every look is some row's and the table holds each key
    /// once.
    #[test]
    fn every_status_row_but_stagger_has_a_look() {
        let rows = &*emberwake_rules::status::ROWS;
        for r in rows.iter() {
            assert_eq!(status_look(r.id).is_some(), r.id != "stagger", "{}: a look unless it is stagger", r.id);
            assert_eq!(r.fx.is_empty(), status_look(r.id).is_none(), "{}: its fx `{}` is a look key", r.id, r.fx);
        }
        let table = status_looks();
        assert!(table.iter().all(|l| rows.iter().any(|r| r.fx == l.key)), "no look without a status row");
        assert!(table.iter().enumerate().all(|(i, l)| table.iter().position(|m| m.key == l.key) == Some(i)), "each key once");
        assert_eq!(table.len(), rows.len() - 1, "one look per row");
        assert!(rows.iter().all(|r| super::status_look(r.id) != Some(&NEUTRAL_STATUS)), "no status draws the neutral look");
        assert_eq!(status_look("stealth").map(|l| (l.slot, l.shape)), Some((Slot::Alpha, Shape::Fade)));
        assert!(status_looks().iter().all(|l| !l.key.is_empty()), "no look has an empty key");
    }

    /// 2 (S2): stun and burn draw both (head and body); burn, poison and bleed share the body: burn, poison at 1500 ms,
    /// bleed at 3000, burn again at 4500 (wall ms); a switch restarts that look's loop. Every slot draws at once, in the
    /// order head, body, feet, tint, then stealth's alpha (S9).
    #[test]
    fn a_slot_cycles_its_statuses_in_table_order_and_the_slots_draw_together() {
        let t = tuning();
        assert_eq!(t.status_cycle_ms, 1500);
        let mut slots: [SlotShow; 4] = Default::default();
        assert_eq!(ids(&status_frame(&marks(&["stun", "burn"]), &mut slots, 0, 0, t.status_cycle_ms)), ["stun", "burn"]);
        let mut slots: [SlotShow; 4] = Default::default();
        let m = marks(&["burn", "poison", "bleed"]);
        for (wall, want) in [(0, "burn"), (1499, "burn"), (1500, "poison"), (2999, "poison"), (3000, "bleed"), (4500, "burn")] {
            assert_eq!(ids(&status_frame(&m, &mut slots, wall, wall, t.status_cycle_ms)), [want], "at {wall} ms");
        }
        let d = status_frame(&m, &mut slots, 6000, 7777, t.status_cycle_ms);
        assert_eq!((d[0].id, d[0].start), ("poison", 7777), "the switch restarts the loop on the clock");
        assert_eq!(status_frame(&m, &mut slots, 6100, 7877, t.status_cycle_ms)[0].start, 7777, "and it runs on");
        let mut slots: [SlotShow; 4] = Default::default();
        let all = marks(&["stun", "bleed", "root", "fortify", "stealth"]);
        assert_eq!(ids(&status_frame(&all, &mut slots, 0, 0, t.status_cycle_ms)), ["stun", "bleed", "root", "fortify", "stealth"]);
        // S5: a look starts at its status's start (its burst), not before
        let mut slots: [SlotShow; 4] = Default::default();
        assert_eq!(status_frame(&[("burn", false, 900)], &mut slots, 0, 500, t.status_cycle_ms)[0].start, 900);
        assert_eq!((cycle_pick(0, 99, 1500), cycle_pick(3, 99_000, 1500)), (0, 66 % 3));
    }

    /// 3 (S3): a status only pending draws at `status_pending_alpha` times its alphas (its loop's colours, a tint's alpha,
    /// stealth half way); active, at full alpha.
    #[test]
    fn a_pending_status_draws_at_the_pending_alpha() {
        let t = tuning();
        let geo = Geom::new(View::Stage, &t);
        let poison = status_look("poison").unwrap();
        let cols = |pending: bool| match status_loop(poison, &geo, &t, (100.0, 100.0), false, 0, 1, pending).unwrap().effect.prim {
            Prim::Sparks(s) => s.cols,
            _ => panic!("poison drifts sparks"),
        };
        assert_eq!(cols(false), [VIOLET, ORCHID], "active: full alpha");
        let half = (255.0 * t.status_pending_alpha).round() as u8;
        assert_eq!(t.status_pending_alpha, 0.5);
        assert_eq!(cols(true).map(|c| c[3]), [half, half], "pending: half");
        let weaken = status_look("weaken").unwrap();
        let mid = tint_alpha(weaken, 0, true, false, &t);
        assert_eq!(tint_alpha(weaken, 0, true, true, &t), (mid as f32 * t.status_pending_alpha).round() as u8);
        let stealth = Drawn { id: "stealth", look: status_look("stealth").unwrap(), pending: false, start: 0 };
        assert_eq!(token_alpha(&[stealth], &t), STEALTH_ALPHA);
        assert_eq!(STEALTH_ALPHA, (0.55f32 * 255.0).round() as u8, "55 %");
        assert_eq!(token_alpha(&[Drawn { pending: true, ..stealth }], &t), (255.0 - (255 - STEALTH_ALPHA) as f32 * 0.5).round() as u8);
        assert_eq!(token_alpha(&[], &t), 255);
    }

    /// 5 (S7): a tint pulses `lo` to `hi` and back over its period (capped at `status_tint_max`); under reduce motion it
    /// holds its middle alpha.
    #[test]
    fn tints_pulse_and_hold_their_middle_alpha_under_reduce_motion() {
        let t = tuning();
        for id in ["weaken", "empower", "fortify"] {
            let l = status_look(id).unwrap();
            let Shape::Tint { lo, hi, period, .. } = l.shape else { panic!("{id} is a tint") };
            assert_eq!((tint_alpha(l, 0, false, false, &t), tint_alpha(l, period / 2, false, false, &t), tint_alpha(l, period, false, false, &t)), (lo, hi, lo), "{id} pulses");
            let mid = ((lo as f32 + hi as f32) / 2.0).round() as u8;
            assert!((0..period).step_by(97).all(|ms| tint_alpha(l, ms, true, false, &t) == mid), "{id}: still at the middle alpha");
        }
        let capped = Tuning { status_tint_max: 45, ..tuning() };
        assert_eq!(tint_alpha(status_look("weaken").unwrap(), 800, false, false, &capped), 45, "the ceiling");
    }

    /// 7: the anchors (Stage: head 0.95 x `token_px` up, the chest, the foot; Flat: 0.5 x the token up, the centre, 0.4
    /// down) with burn lowered 4 px; feet looks on the ground layer, head and body looks in the air; Flat lengths scale by
    /// `flat_token_px / token_px` (at least 1 px) and rings and orbits squash 0.75 on the Stage only.
    #[test]
    fn looks_sit_at_their_slot_anchors_on_their_layers_in_both_views() {
        library::install();
        let t = tuning();
        let foot = (200.0, 150.0);
        let stage = Geom::new(View::Stage, &t);
        let flat = Geom::new(View::Flat, &t);
        let tp = t.token_px as f32;
        let ft = t.flat_token_px as f32;
        let c = V2::new(3, 4);
        let (cx_, cy_) = stage.chest(c);
        let (fx_, fy_) = stage.foot(c);
        assert_eq!(slot_anchor(&stage, (fx_ as f32, fy_ as f32), Slot::Body), (cx_ as f32, cy_ as f32), "the Stage chest is STAGE1's");
        assert_eq!((HEAD_UP_STAGE, HEAD_UP_FLAT), (0.95, 0.5), "just above the helmet (user 2026-10-29)");
        assert_eq!(slot_anchor(&stage, foot, Slot::Head), (200.0, 150.0 - 0.95 * tp));
        assert_eq!(slot_anchor(&stage, foot, Slot::Feet), foot);
        assert_eq!(slot_anchor(&flat, foot, Slot::Head), (200.0, 150.0 - 0.5 * ft));
        assert_eq!(slot_anchor(&flat, foot, Slot::Body), foot);
        assert_eq!(slot_anchor(&flat, foot, Slot::Feet), (200.0, 150.0 + 0.4 * ft));
        for geo in [stage, flat] {
            let (k, squash) = status_scale(&geo, &t);
            for l in status_looks().iter() {
                let Some(lp) = status_loop(l, &geo, &t, foot, false, 0, 1, false) else { continue };
                assert_eq!(lp.layer(), if l.slot == Slot::Feet { Layer::Ground } else { Layer::Air }, "{}", l.key);
                let dy = if Some(l.key) == status_look("burn").map(|b| b.key) { 4.0 * k } else { 0.0 };
                let a = slot_anchor(&geo, foot, l.slot);
                assert_eq!(prim_at(lp.effect.prim), (a.0, a.1 + dy), "{} at its anchor", l.key);
            }
            let stun = status_loop(status_look("stun").unwrap(), &geo, &t, foot, false, 0, 1, false).unwrap();
            let Prim::Orbit(o) = stun.effect.prim else { panic!("stun orbits") };
            assert_eq!((o.rx, o.ry, o.size), (7.0 * k, 2.5 * k * squash, ((2.0 * k).round() as u8).max(1)));
            let slow = status_loop(status_look("slow").unwrap(), &geo, &t, foot, false, 0, 1, false).unwrap();
            assert!(matches!(slow.effect.prim, Prim::Ring(r) if r.squash == squash && r.r1 == 9.0 * k));
        }
        assert_eq!((status_scale(&stage, &t), status_scale(&flat, &t)), ((1.0, 0.75), (ft / tp, 1.0)));
        let riposte = |left: bool| match status_loop(status_look("riposte").unwrap(), &stage, &t, foot, left, 0, 1, false).unwrap().effect.prim {
            Prim::Trail(tr) => tr.mirror,
            _ => panic!("riposte is a trail"),
        };
        assert_eq!((riposte(false), riposte(true)), (false, true), "mirrored when facing left");
    }

    /// S4: the apply burst is a Ring r0 3 to r1 10 at alpha 200 for 220 ms at the chest in the look's first colour, in
    /// the air; stealth (no colour) has none.
    #[test]
    fn the_apply_burst_rings_the_chest_in_the_first_colour() {
        let t = tuning();
        let geo = Geom::new(View::Stage, &t);
        let foot = (200.0, 150.0);
        let e = apply_burst(status_look("poison").unwrap(), &geo, &t, foot, 1234).unwrap();
        assert_eq!((e.start, e.layer, e.ms()), (1234, Layer::Air, 220));
        assert_eq!(e.prim, Prim::Ring(Ring { at: slot_anchor(&geo, foot, Slot::Body), r0: 3.0, r1: 10.0, ms: 220, col: [VIOLET[0], VIOLET[1], VIOLET[2], 200], squash: 0.75 }));
        assert!(matches!(apply_burst(status_look("weaken").unwrap(), &geo, &t, foot, 0).unwrap().prim, Prim::Ring(r) if r.col == alpha(ASH, 200)));
        assert!(apply_burst(status_look("stealth").unwrap(), &geo, &t, foot, 0).is_none());
    }

    /// R4-2 (3), C28 (battle -> X4): over a whole timeline fight of the frozen catalog (the class-unit fight of the
    /// timeline golden, `emberwake_battle/tests/fixtures/timeline_kit.json`), every action a step pops gets its look as
    /// `BattleScreen::popped_impact` reads it (`act_kind`, the skill row, the actor's main weapon, the distance): an
    /// attack, area, support or item has a delivery, any other command none. The step stream itself (a pop per step,
    /// its log cell, no effect skipped) is `emberwake_battle/tests/step_events.rs`.
    #[test]
    fn every_popped_effect_of_a_timeline_fight_has_a_delivery() {
        use emberwake_battle::session::{EncounterDef, Phase, Session};
        use emberwake_rules::ruleset::{Ruleset, TIMELINE};
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../emberwake_battle/tests/fixtures/timeline_kit.json");
        let raw: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).expect("the frozen timeline catalog")).unwrap();
        let cat = std::sync::Arc::new(emberwake_data::Catalog::from_value(&raw));
        let entry = raw["encounters"].as_array().unwrap().iter().filter_map(serde_json::Value::as_object).find(|e| e["id"] == "goblin_skirmish").expect("the class-unit fight").clone();
        let def = EncounterDef::from_obj_with(&entry, Ruleset::of(&cat, TIMELINE).expect("the timeline row"));
        let mut s = Session::start(cat, def, &indexmap::IndexMap::<String, emberwake_data::UnitDef>::new());
        let (mut effects, mut others) = (0, 0);
        for _ in 0..s.def.max_rounds.max(1) {
            if s.combat_over {
                break;
            }
            s.auto_draft("balanced");
            assert!(s.confirm_plan());
            while s.phase != Phase::Replay && !s.combat_over {
                let before = s.last_popped;
                s.step_next();
                let Some((_, _, idx)) = s.last_popped.filter(|p| Some(*p) != before) else { continue };
                let a = &s.resolver.scheduled[idx];
                let u = &s.w.units[a.unit];
                let kind = act_kind(&a.command.kind);
                let skill = s.w.cat.skills.iter().find(|k| k.name == a.command.name);
                let to = match &a.command.kind {
                    emberwake_battle::command::CmdKind::Attack { target: Some(t), .. } => s.w.grid.pos(*t),
                    emberwake_battle::command::CmdKind::Area { aim, .. } => Some(*aim),
                    _ => None,
                };
                let dist = match (s.w.grid.pos(a.unit), to) {
                    (Some(f), Some(t)) => f.dist(t),
                    _ => 0,
                };
                let d = delivery(Act::popped(&a.command.kind, a.unit, skill, u.inventory.main_weapon(), dist, &s.w.cat));
                if kind.is_empty() {
                    others += 1;
                    assert_eq!(d, Delivery::None, "{} ({}): no effect", a.command.name, u.name);
                } else {
                    effects += 1;
                    assert_ne!(d, Delivery::None, "{} ({}, {kind}): an effect has a delivery", a.command.name, u.name);
                }
            }
            if s.combat_over || !s.can_advance_round() {
                break;
            }
            s.advance_round();
        }
        assert!(effects > 0 && others > 0, "the fight popped both kinds ({effects} effects, {others} others)");
    }

    // ---- PR5-53 (VFX-DATA1): the effect presets and their parity with the frozen library ---------------------------

    fn presets_of(rows: &[serde_json::Value]) -> Presets {
        emberwake_data::Catalog::from_value(&json!({ "fx_presets": rows })).fx_presets
    }

    /// The effect presets of the game data, by source: the shipped catalog file and the seed `vfxdata1` (until the
    /// cleanup takes it out of the seeds folder); at least one is there.
    fn data_presets() -> Vec<(String, Presets)> {
        let game = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let read = |p: &std::path::Path| std::fs::read_to_string(p).ok().map(|t| serde_json::from_str::<serde_json::Value>(&t).expect("valid JSON"));
        let mut out = Vec::new();
        let shipped = game.join("catalog/fx_presets.json");
        if let Some(doc) = read(&shipped) {
            out.push((shipped.display().to_string(), presets_of(doc["entries"].as_array().expect("entries"))));
        }
        let seed = game.join("seeds/vfxdata1.json");
        if let Some(doc) = read(&seed) {
            let rows: Vec<serde_json::Value> = doc["steps"].as_array().expect("steps").iter().filter(|s| s["kind"] == "fx_presets").map(|s| s["entry"].clone()).collect();
            out.push((seed.display().to_string(), presets_of(&rows)));
        }
        assert!(!out.is_empty(), "the shipped fx_presets.json or the seed vfxdata1.json");
        out
    }

    /// Every action an `Act` can describe over the frozen keys: each kind, skill key ("" and every key), family look
    /// (none, every blow and shot key, a reach look at range, an unknown key), range, distance, magic and item flags.
    fn every_act<'a>(keys: &'a [&'static str], fams: &'a [Option<&'static FamilyLook>]) -> Vec<Act<'a>> {
        let mut out = Vec::new();
        for kind in ["attack", "area", "support", "item", ""] {
            for fx in std::iter::once("").chain(keys.iter().copied()) {
                for family in fams {
                    for (ranged, dist) in [(false, 1), (false, 3), (true, 1), (true, 4)] {
                        for (magic, on_self, harms) in [(false, false, false), (true, false, false), (false, true, false), (false, false, true), (false, true, true)] {
                            out.push(Act { magic, on_self, harms, ..act(kind, fx, *family, ranged, dist) });
                        }
                    }
                }
            }
        }
        out
    }

    /// PR5-53 pass 2, the parity proof: the looks the code's tables drew before pass 2 removed them are frozen in the
    /// fixture (`library`: their `Debug` text, recorded from the tables), and the fixture's rows, the shipped
    /// `fx_presets.json` and the seed `vfxdata1` (while it ships) draw exactly them: one action row per old table key in
    /// the old order and role, each row's look (`style_of`: delivery, speed and arc, trail, projectile, ring, flash,
    /// sparks, beam, wave, volley, drop, aim, on the actor; every colour, count, life and size) equal to the frozen
    /// text, the same effects pushed at the delivery, impact and aim under every modifier, the same status table (key,
    /// slot and shape, in the old order) and every `Act` the same look over the data as over the fixture.
    #[test]
    fn the_data_draws_every_frozen_library_look_exactly() {
        let t = tuning();
        let frozen = library::looks();
        let status = library::status();
        assert_eq!((frozen.len(), status.len()), (25, 17), "the old tables: 5 blows, 3 shots and the flask, 11 strikes and the reach bolt, 4 supports; 17 status looks");
        let mut sources: Vec<(String, Presets)> = vec![("the frozen library's rows".into(), library::presets().clone())];
        sources.extend(data_presets());
        let keys: Vec<&'static str> = frozen.iter().map(|(_, k, _)| *k).collect();
        let fams: Vec<Option<&'static FamilyLook>> = std::iter::once(None)
            .chain(frozen.iter().filter(|(r, _, _)| matches!(r, FxRole::Blow | FxRole::Shot)).map(|(_, k, _)| fam(k, "")))
            .chain([fam("bludgeon", "arcane_orb"), fam("slash", "no_such_look"), fam("no_such_look", "")])
            .collect();
        let pl = place((100.0, 100.0), (164.0, 132.0));
        let cells = [(132.0, 100.0), (164.0, 132.0), (196.0, 132.0)];
        let hits = [spot((164.0, 132.0)), spot((196.0, 132.0))];
        for (source, p) in &sources {
            let actions: Vec<(FxRole, &str)> = p.values().filter(|r| r.role != FxRole::Status).map(|r| (r.role, r.id.as_str())).collect();
            let want_frozen: Vec<(FxRole, &str)> = frozen.iter().map(|(r, k, _)| (*r, *k)).collect();
            let present_frozen: Vec<(FxRole, &str)> = actions.iter().copied().filter(|a| want_frozen.contains(a)).collect();
            assert_eq!(present_frozen, want_frozen, "{source}: every frozen library action row preserved in order");
            for (_, key, want) in &frozen {
                let got = style_of(&p[*key]);
                assert_eq!(format!("{got:?}"), *want, "{source}: {key}");
                let base = lk(key);
                for m in [NO_MODS, Mods { crit: true, ..NO_MODS }, Mods { miss: true, ..NO_MODS }, Mods { zero: true, ..NO_MODS }] {
                    assert_eq!(delivery_effects(&got, pl, &cells, m, 0, 300, 7, &t), delivery_effects(&base, pl, &cells, m, 0, 300, 7, &t), "{source}: {key} delivery");
                    assert_eq!(impact_effects(&got, m, pl, &hits, 300, 7, &t), impact_effects(&base, m, pl, &hits, 300, 7, &t), "{source}: {key} impact");
                }
                assert_eq!(aim_effects(&got, true, (164.0, 132.0), 2, false, 0.75, 300, 7), aim_effects(&base, true, (164.0, 132.0), 2, false, 0.75, 300, 7), "{source}: {key} aim");
            }
            let table: Vec<(String, String)> = status_table(p).into_iter().map(|(k, slot, shape)| (k, format!("{:?}", (slot, shape)))).collect();
            assert_eq!(table, status.iter().map(|(k, l)| (k.to_string(), l.to_string())).collect::<Vec<_>>(), "{source}: the status looks, in the old order");
            let rows: Vec<&str> = p.values().filter(|r| r.role == FxRole::Status).map(|r| r.id.as_str()).collect();
            assert_eq!(rows, status.iter().map(|(k, _)| *k).collect::<Vec<_>>(), "{source}: one status row per old look, every row drawing");
            for a in every_act(&keys, &fams) {
                assert_eq!(style(Act { presets: Some(p), ..a }), style(a), "{source}: {a:?}");
            }
        }
    }

    /// PR5-53 pass 2: a key without a preset row of its role draws that role's neutral look (an unknown family or
    /// support key, a row of another role, the code's own keys without their rows); no key at all the role's default
    /// key's row (the sword's slash, the bow's arrow, the mend motes); a skill's strike key without a row goes on to the
    /// weapon's look; without presets every look is neutral. Each neutral look is one constant per role that draws.
    #[test]
    fn a_key_without_a_row_draws_its_roles_neutral_look() {
        assert_eq!(style(act("attack", "", fam("no_such_look", ""), false, 1)), NEUTRAL_BLOW, "an unknown blow key");
        assert_eq!(style(act("attack", "", fam("no_such_look", ""), true, 4)), NEUTRAL_SHOT, "an unknown shot key");
        assert_eq!(style(act("support", "no_such_look", None, false, 1)), NEUTRAL_SUPPORT, "an unknown support key");
        assert_eq!(style(act("attack", "", fam("arrow", ""), false, 1)), NEUTRAL_BLOW, "a shot row is no blow");
        assert_eq!(style(act("attack", "", fam("", ""), false, 1)), lk("slash"), "no key: the default key's row");
        assert_eq!(style(act("attack", "", None, false, 1)), lk("slash"));
        assert_eq!(style(act("attack", "", None, true, 4)), lk("arrow"));
        assert_eq!(style(act("support", "", None, false, 1)), lk("heal_motes"));
        assert_eq!(style(act("attack", "no_such_look", fam("stab", ""), false, 1)), lk("stab"), "a strike key without a row: the weapon's look");
        assert_eq!(style(act("attack", "", fam("stab", "no_such_look"), false, 3)), lk("reach_bolt"), "an fx_far without a row: on down the list");
        let bare = |a: Act| style(Act { presets: None, ..a });
        assert_eq!(bare(act("attack", "", fam("slash", ""), false, 1)), NEUTRAL_BLOW, "no presets");
        assert_eq!(bare(act("attack", "", fam("arrow", ""), true, 4)), NEUTRAL_SHOT);
        assert_eq!(bare(act("attack", "", fam("slash", ""), false, 3)), NEUTRAL_STRIKE, "the reach bolt's key without its row");
        assert_eq!(bare(Act { magic: true, ..act("attack", "", fam("slash", ""), false, 3) }), NEUTRAL_STRIKE, "the arcane bolt's key without its row");
        assert_eq!(bare(act("support", "heal_motes", None, false, 1)), NEUTRAL_SUPPORT);
        let bomb = bare(Act { harms: true, ..act("item", "", None, false, 2) });
        assert_eq!((bomb.delivery, bomb.shot, bomb.hit), (NEUTRAL_SHOT.delivery, NEUTRAL_SHOT.shot, NEUTRAL_STRIKE.hit), "an item: the neutral flask and strike");
        assert_eq!(bare(Act { on_self: true, ..act("item", "", None, false, 0) }), NEUTRAL_SUPPORT, "a heal on its user: the neutral support");
        assert_eq!(bare(act("", "", None, false, 1)).delivery, Delivery::None, "no effect stays none");
        for role in [FxRole::Blow, FxRole::Shot, FxRole::Strike, FxRole::Support] {
            let n = neutral(role);
            assert_ne!(n.delivery, Delivery::None, "{role:?} delivers");
            assert!(n.hit.sparks.is_some() || n.hit.flash.is_some(), "{role:?} shows on its target");
        }
    }

    /// PR5-53 pass 2: a status whose look key has no row in the table draws the neutral status look, listed after the
    /// table's looks; an empty key (`stagger`'s) none.
    #[test]
    fn a_status_key_without_a_row_draws_the_neutral_status_look() {
        let full: &'static [StatusLook] = Box::leak(status_table(library::presets()).into_iter().map(|(k, slot, shape)| StatusLook { key: Box::leak(k.into_boxed_str()), slot, shape }).collect::<Vec<_>>().into_boxed_slice());
        let burn_key = super::status_look_in(full, "burn").expect("burn has a look").key;
        let without: &'static [StatusLook] = Box::leak(full.iter().filter(|l| l.key != burn_key).copied().collect::<Vec<_>>().into_boxed_slice());
        assert_eq!(super::status_look_in(without, "burn"), Some(&NEUTRAL_STATUS));
        assert_eq!(super::status_look_in(&[], "burn"), Some(&NEUTRAL_STATUS), "an empty table: every look neutral");
        assert_eq!(super::status_look_in(full, "stagger"), None, "no key, no look");
        assert_eq!(super::status_look_in(full, "no_such_status"), None);
        let mut st = emberwake_rules::unit::StatusState::default();
        st.active.insert("burn".into());
        st.active.insert("stun".into());
        assert_eq!(marks_in(full, &st), [("stun", false), ("burn", false)], "the table's order");
        assert_eq!(marks_in(without, &st), [("stun", false), ("burn", false)], "burn after the table's looks");
        assert!(matches!(NEUTRAL_STATUS.shape, Shape::Loop { .. }) && first_col(&NEUTRAL_STATUS).is_some(), "it loops and bursts");
    }

    /// PR5-53: a preset row draws its own parameters (only its parts), a new key draws its row, and a row of another
    /// role does not count (the key's role draws its neutral look, or the strike goes on to the weapon's look).
    #[test]
    fn a_preset_row_draws_its_own_parameters_and_a_row_of_another_role_does_not() {
        let red = presets_of(&[json!({"id": "slash", "role": "blow", "delivery": "melee", "trail": {"radius": 20, "from": -10, "to": 10, "width": 3, "color": "#ff0000"}}),
            json!({"id": "heavy_blow", "role": "status", "slot": "alpha"}),
            json!({"id": "new_bolt", "role": "strike", "delivery": "shot", "speed": 300.0, "shot": {"look": "bolt", "size": 4, "color": "#00ff00"}})]);
        let blow = style(Act { presets: Some(&red), ..act("attack", "", fam("slash", ""), false, 1) });
        assert_eq!(blow.swing, Some(Swing { radius: 20.0, from_deg: -10.0, to_deg: 10.0, width: 3, col: [255, 0, 0, 255] }));
        assert_eq!(blow.hit.sparks, None, "the row's parts only");
        assert_eq!(style(Act { presets: Some(&red), ..act("attack", "", None, false, 1) }), blow, "no key: the default key's row");
        assert_eq!(style(Act { presets: Some(&red), ..act("attack", "", fam("no_such_look", ""), false, 1) }), NEUTRAL_BLOW, "an unknown key: the neutral blow");
        assert_eq!(style(Act { presets: Some(&red), ..act("attack", "heavy_blow", None, false, 1) }), blow, "a status row draws no strike: the weapon's blow");
        let new = style(Act { presets: Some(&red), ..act("attack", "new_bolt", None, false, 1) });
        assert_eq!((new.delivery, new.shot), (Delivery::Shot { speed: 300.0, arc: 0.0 }, Some(Look::Bolt { len: 4.0, shaft: [0, 255, 0, 255], head: [0, 255, 0, 255] })), "a new key");
        let empty = Presets::new();
        assert_eq!(style(Act { presets: Some(&empty), ..act("attack", "", fam("stab", ""), false, 1) }), NEUTRAL_BLOW, "an empty table: neutral");
    }

    /// PR5-53: the status table is the presets' status rows in file order (a new key included; a row that draws
    /// nothing and a row of another role left out). The table in use stays while the same rows come again (no new
    /// table): the frozen library's and the shipped data's are the same.
    #[test]
    fn the_status_table_is_the_status_rows_in_file_order() {
        let p = presets_of(&[json!({"id": "rising_embers", "role": "status", "slot": "body", "period": 700, "ring": {"r0": 1, "r1": 5, "color": "#112233", "ms": 400}}),
            json!({"id": "frost_rime", "role": "status", "slot": "tint", "period": 800, "tint": {"color": "#a0c0ff", "lo": 10, "hi": 60}}),
            json!({"id": "broken", "role": "status", "slot": "head"}),
            json!({"id": "ash_ring", "role": "blow", "delivery": "melee"}),
            json!({"id": "fade", "role": "status", "slot": "alpha"})]);
        let table = status_table(&p);
        let keys: Vec<&str> = table.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(keys, ["rising_embers", "frost_rime", "fade"], "the drawing status rows, in file order");
        assert_eq!(table[0].1, Slot::Body);
        assert_eq!(table[0].2, Shape::Loop { prim: Prim::Ring(Ring { at: (0.0, 0.0), r0: 1.0, r1: 5.0, ms: 400, col: [0x11, 0x22, 0x33, 255], squash: 1.0 }), dy: 0.0, period: 700 });
        assert_eq!((table[1].1, table[1].2), (Slot::Tint, Shape::Tint { col: [0xa0, 0xc0, 0xff, 255], lo: 10, hi: 60, period: 800 }));
        assert_eq!((table[2].1, table[2].2), (Slot::Alpha, Shape::Fade));
        library::install();
        let before = status_looks().as_ptr();
        assert_eq!(status_looks().iter().map(|l| l.key).collect::<Vec<_>>(), library::status().iter().map(|(k, _)| *k).collect::<Vec<_>>(), "the frozen order");
        library::install();
        for (_, data) in data_presets() {
            install_status_looks(&data);
        }
        assert!(std::ptr::eq(status_looks().as_ptr(), before), "the same rows again (the data's are the library's): unchanged, nothing new made");
    }
}
