//! The Character popup (party_model.gd with stats_model, level_up_model, loadout_model, gear_model): one member at a
//! time (Q / E cycle), tabs Stats, Level up, Skills and Gear. Drafts live here until Confirm writes them to the game
//! state (level-up points are permanent and asked about first); switching member or tab drops a draft after asking.
//! PR5-31: the edit rules (deck terms, classic slots and ranks, gear and pouch moves, the active squad) are the kit's
//! (`emberwake_world::party_ops`, `roster::toggle_active`); this screen holds the drafts and presents them.

use aegis_ui::pacing::{FrameNeed, SLOW_LIFE};
use aegis_ui::theme::th;
use aegis_ui::canvas::{rgba, Rect};
use crate::screens::{show_errors, Cx, GameCx, Key, Nav, Screen};
use aegis_ui::ui::{tip, Gfx, Ui, Widget, BODY, H, SMALL, W};
use aegis_ui::widget_plumbing;
use aegis_core::json::{self, s_or};
use emberwake_data::{Catalog, Deck, DerivedStatDef, NO_ITEM, STATS};
use emberwake_rules::damage;
use emberwake_rules::derived::{self, Breakdown, Cap, InputKind};
use emberwake_rules::gear::TIER_SOURCE;
use emberwake_rules::unit::GEAR_EFFECT_SOURCE;
use emberwake_rules::Unit;
use emberwake_world::party_ops::{self, draft_rank, drop_move, equip, pouch_put, pouch_take, take_off, title_case, DeckTerms, SkillSlots, Stash, DECK_KINDS};
use emberwake_world::state::{stack_limit, UnitState, LOADOUT_SLOTS, POUCH_MAX};
use emberwake_world::state::PartyState;
use emberwake_world::{progression, roster, weapons, Data, GameState};
use indexmap::IndexMap;
use serde_json::{json, Value};

/// PORTRAITFX1-R (6.2 row 2): the member's portrait side on the Character screen, at the frame's top-left (left of
/// the member picker, above every tab's content).
pub const PORTRAIT: i32 = 48;

pub(crate) const TABS: [(&str, &str); 4] = [("stats", "Stats"), ("level_up", "Level up"), ("skills", "Skills"), ("gear", "Gear")];

#[derive(Debug, Clone)]
pub enum PAct {
    Member(i64),
    Tab(&'static str),
    Close,
    ToggleActive,
    Add(&'static str),
    Remove(&'static str),
    Auto,
    Revert,
    ConfirmLevel,
    Slot(String),
    Unslot(bool, usize),
    /// SKILLUI1: step a filled slot (class?, index) to the previous (-1) or next (+1) selectable rank.
    RankStep(bool, usize, i32),
    ClearAll,
    UseDefault,
    ResetSkills,
    ConfirmSkills,
    Unequip(String),
    Equip(String),
    /// PK2-FOLLOWUP (PR5-36, FB-214 (f)): the hero reads a `MASTERY_BOOK` from the stash (`mastery::read_book`).
    ReadBook(String),
    PouchAdd(String),
    PouchRemove(usize),
    /// INTENT2-U (`pouch_stacks`): set pouch slot item's packed count (`UnitState::set_packed`, `1..min(5, max_stack)`).
    PouchPack(String, i64),
    ResetGear,
    ConfirmGear,
    /// RULESET1 9 D6 (deck rule): slot an owned (kind, id) in the first free slot of its bucket.
    DeckSlot(&'static str, String),
    /// Take slot (kind, index) out.
    DeckUnslot(&'static str, usize),
    /// The right column: "owned" or "order".
    DeckView(&'static str),
    /// Move entry (intent, index) one place earlier in that intent's order.
    OrderUp(String, usize),
    /// Every intent back to the auto order.
    OrderAuto,
    /// INPUT1 FL3: opens (or closes) the follow-up list of an opener family under its order entry.
    FollowOpen(String),
    /// Adds family `.1` at the end of opener `.0`'s follow-up list.
    FollowAdd(String, String),
    /// Takes place `.1` out of opener `.0`'s list (a right click).
    FollowRemove(String, usize),
    /// PR7-92 (INPUT-REACH2): a slot or a list pressed with no drag (widget id): picks a filled slot, or puts the pick
    /// there (`Character::slot_enter`).
    SlotPress(String),
    /// "Use the <Intent> order": empties opener `.0`'s list.
    FollowClear(String),
}

pub struct Character {
    member: String,
    tab: &'static str,
    draft: IndexMap<String, i64>,
    class_slots: Vec<String>,
    extra_slots: Vec<String>,
    /// SKILLUI1: the draft's chosen rank per slotted family (family -> rank).
    ranks: IndexMap<String, i64>,
    using_default: bool,
    /// The mouse at the last draw (a right click unslots the slot under it).
    mouse: (i32, i32),
    skills_loaded: bool,
    gear: Option<(UnitState, IndexMap<String, i64>)>,
    /// INTENT2-U: the gear draft's world plays `pouch_stacks` (the pouch holds stacks with packed counts; set with the
    /// draft).
    gear_stacks: bool,
    /// PR5-26 review F3: the played world the gear draft reads its class defaults in (set with the draft).
    gear_world: String,
    pending_switch: Option<(Option<String>, Option<&'static str>)>,
    /// First family row shown on the Skills tab (the wheel scrolls).
    scroll: usize,
    /// First stash row shown on the Gear tab (the wheel scrolls).
    gear_scroll: usize,
    detail: String,
    /// RULESET1 9 D6: under the deck rule, the member's deck terms (Some while the Skills tab is loaded under it) and
    /// the deck draft (empty = auto).
    terms: Option<DeckTerms>,
    deck: Deck,
    deck_view: &'static str,
    /// INPUT1 FL3: the opener family whose follow-up list is open in the order view.
    follow_open: Option<String>,
    /// PORTRAITFX1-R: the shown member's portrait (surface `roster`); cycling members drops the old one's.
    faces: crate::portraits::Faces,
    /// PR7-92 (INPUT-REACH2): the slot picked with Enter, waiting for where it goes.
    pick: Option<Pick>,
    w: Vec<Widget<PAct>>,
}

/// PR7-92: a picked slot: its widget, the payload a drag of it carries and the drop key it takes.
#[derive(Debug, Clone, PartialEq)]
struct Pick {
    id: String,
    from: String,
    to: String,
}

/// PR7-92: whether drop key `k` is a slot (a skill, gear or pouch slot) rather than a list, an order or a follow-up
/// place: the slots the keys pick, place and empty.
fn is_slot_key(k: &str) -> bool {
    (k.starts_with("deck.") && k != "deck.list" && !k.starts_with("deck.own.")) || k.starts_with("slot.") || k.starts_with("pouch.")
}

/// One derived row as a screen lists it: the header, the value, the value as shown (with the row's suffix) and the
/// detail-pane and tooltip text.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DRow {
    pub label: String,
    pub value: i64,
    pub shown: String,
    pub desc: String,
}

impl DRow {
    fn plain(label: &str, value: i64, desc: String) -> Self {
        Self { label: label.into(), value, shown: value.to_string(), desc }
    }
}

/// The ruleset the party screen reads derived rows by: the ruleset of the save's world (RULESET1 3.1.1).
pub(crate) fn party_ruleset(cx: &Cx) -> String {
    cx.data.ruleset_id(&cx.gs().world_id)
}

/// PartyPreview.derived: the derived rows of a member built without auto-spend, as it fights in `world` (its class path
/// and deck rule there; HOOKS1-UI slice 2).
pub(crate) fn derived(d: &Data, world: &str, ruleset: &str, m: &UnitState) -> Vec<DRow> {
    progression::build_with(d, m, world, false).map(|b| derived_of(&d.cat, ruleset, &b.unit)).unwrap_or_default()
}

/// The derived rows of a built unit: the built-in numbers, then the catalog's derived stats shown on the party screen
/// (DERIVE1 4.4; none in a ruleset without such rows, so the classic table is unchanged).
fn derived_of(cat: &Catalog, ruleset: &str, u: &Unit) -> Vec<DRow> {
    let mut rows: Vec<DRow> = builtin_of(u).into_iter().map(|(l, v)| DRow::plain(l, v, derived_desc(l))).collect();
    rows.extend(data_rows(cat, ruleset, u, "party"));
    rows
}

/// DERIVE1 4.4: the catalog derived-stat rows `screen` (`party`, `dojo`, `battle`) lists for `u` under `ruleset`, by
/// `order` (ties in catalog order); a row whose `rulesets` leave the ruleset out is absent.
pub(crate) fn data_rows(cat: &Catalog, ruleset: &str, u: &Unit, screen: &str) -> Vec<DRow> {
    let mut defs: Vec<&DerivedStatDef> = cat.derived_stats.values().filter(|d| d.shows_on(screen)).collect();
    defs.sort_by_key(|d| d.order);
    defs.into_iter()
        .filter_map(|d| {
            let b = derived::breakdown(cat, ruleset, u, &d.id)?;
            Some(DRow { label: d.header().to_string(), value: b.value as i64, shown: format!("{}{}", b.value, d.suffix), desc: data_desc(cat, d, &b) })
        })
        .collect()
}

/// A derived row's detail text: its description, its formula, then the breakdown, for example
/// `0 + KNOW 14 x 2 + CONS 12 x 1 = 40; Salt charm +3; = 43 (0-100)`.
fn data_desc(cat: &Catalog, d: &DerivedStatDef, b: &Breakdown) -> String {
    let cap = match b.cap {
        Some(Cap::Max) => "capped at the max; ",
        Some(Cap::Min) => "held at the min; ",
        None => "",
    };
    let end = format!("{}{} ({cap}{}-{})", b.value, d.suffix, b.min, b.max);
    let steps = if b.parts.is_empty() {
        format!("{} = {end}", worked(b))
    } else {
        let parts: Vec<String> = b.parts.iter().map(|p| format!("{} {}", source_name(cat, &p.source), part_text(p))).collect();
        format!("{} = {}; {}; = {end}", worked(b), num(b.raw), parts.join("; "))
    };
    let head = if d.description.is_empty() { String::new() } else { format!("{} ", d.description) };
    format!("{head}Formula: {}. {steps}.", b.formula)
}

/// The formula with its inputs filled in: a stat, `level` or another row as `NAME value`, a constant as its number,
/// `*` as `x` (function names and the rest as written).
fn worked(b: &Breakdown) -> String {
    let src: Vec<char> = b.formula.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < src.len() {
        let c = src[i];
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < src.len() && (src[i].is_ascii_alphanumeric() || src[i] == '_') {
                i += 1;
            }
            let name: String = src[start..i].iter().collect();
            let call = src[i..].iter().find(|c| !c.is_whitespace()) == Some(&'(');
            match b.inputs.iter().find(|x| x.name == name).filter(|_| !call) {
                Some(x) if matches!(x.kind, InputKind::Constant | InputKind::Unknown) => out.push_str(&num(x.value)),
                Some(x) => out.push_str(&format!("{name} {}", num(x.value))),
                None => out.push_str(&name),
            }
            continue;
        }
        out.push(if c == '*' { 'x' } else { c });
        i += 1;
    }
    out
}

/// A number as a breakdown shows it: whole numbers without decimals, others to at most two.
fn num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// A modifier part's change: `+3`, `-10%` or `+3, -10%`.
fn part_text(p: &derived::Part) -> String {
    let mut out: Vec<String> = Vec::new();
    if p.flat != 0 {
        out.push(format!("{:+}", p.flat));
    }
    if p.percent != 0.0 {
        let pct = p.percent * 100.0;
        out.push(format!("{}{}%", if pct > 0.0 { "+" } else { "-" }, num(pct.abs())));
    }
    out.join(", ")
}

/// The name of a modifier source (`derived::Part::source`): the item, passive or status it came from.
fn source_name(cat: &Catalog, src: &str) -> String {
    let item = |id: &str| cat.items.get(id).map(|i| i.name.clone()).unwrap_or_else(|| id.to_string());
    // a worn item's grant (`<item>`, `<item>:tier<n>`, `<item>:mastery`): the item, its tier or its family mastery
    let grant = |rest: &str| -> String {
        if let Some((id, n)) = rest.split_once(":tier") {
            return format!("{} {}", item(id), roman(n.parse().unwrap_or(0)));
        }
        match rest.strip_suffix(":mastery") {
            Some(id) => format!("{} mastery", item(id)),
            None => item(rest),
        }
    };
    if let Some(id) = src.strip_prefix(derived::STATUS_SOURCE).and_then(|s| s.strip_prefix(':')) {
        return emberwake_rules::status::display_name(id);
    }
    // AUDIT-05: a worn item's stat effect names its grant (`gear_effect:gear:<item>...`), never the raw kind
    if let Some(rest) = src.strip_prefix(GEAR_EFFECT_SOURCE).and_then(|s| s.strip_prefix(':')) {
        return grant(rest.strip_prefix("gear:").unwrap_or(rest));
    }
    if let Some(rest) = src.strip_prefix("passive:gear:") {
        return grant(rest);
    }
    if let Some(id) = src.strip_prefix("passive:") {
        return cat.passives.get(id).map(|p| p.name.clone()).unwrap_or_else(|| id.to_string());
    }
    if let Some(id) = src.strip_prefix(TIER_SOURCE).and_then(|s| s.strip_prefix(':')) {
        return format!("{} tier", item(id));
    }
    if let Some(id) = src.strip_prefix("gear:") {
        return item(id);
    }
    match src {
        "gear" => "Gear".into(),
        GEAR_EFFECT_SOURCE => "Worn item effects".into(),
        TIER_SOURCE => "Gear tiers".into(),
        _ => src.to_string(),
    }
}

/// The built-in derived values of a built unit (rules code; the catalog's rows follow them).
fn builtin_of(u: &Unit) -> Vec<(&'static str, i64)> {
    vec![
        ("Max HP", u.max_hp as i64),
        ("Initiative", u.initiative as i64),
        ("Tiles per move", u.move_per_block() as i64),
        ("Crit %", damage::crit_chance(u).round() as i64),
        ("Melee power", damage::attack_power(u, false, false).attack_power as i64),
        ("Ranged power", damage::attack_power(u, true, false).attack_power as i64),
        ("Armor", damage::armor_rating(u) as i64),
        ("Debuff resist %", u.debuff_resistance().round() as i64),
        ("AP", u.max_ap as i64),
    ]
}

/// Table columns at the current text size: each header keeps its position at normal size unless the previous header
/// would run into it (then it moves right by `gap`); (x, right edge), numbers are right-aligned to the right edge.
fn columns(ui: &mut Ui<PAct>, cols: &[(f32, &str)], gap: f32) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = Vec::new();
    for &(x, h) in cols {
        let x = out.last().map_or(x, |p| x.max(p.1 + gap));
        out.push((x, x + ui.p.text_w(h, BODY + 1.0)));
    }
    out
}

/// PR7-37 (PT-06): a skill row's bracketed tag ("  [Assault]"), or nothing for an empty one (never "[]").
pub(crate) fn tagged(tag: &str) -> String {
    if tag.is_empty() {
        String::new()
    } else {
        format!("  [{tag}]")
    }
}

/// What a core stat does, for the detail pane (numbers from the rules: StatRules, DamageCalculator).
pub(crate) fn stat_desc(st: &str) -> String {
    use emberwake_rules::damage::{CRIT_PER_PERC, CRIT_PERC_FLOOR};
    use emberwake_rules::stats::{HP_PER_CONS, KNOW_UNLOCK_BASE, KNOW_UNLOCK_STEP, MAX_UNLOCK_REDUCTION, RANGE_PERC_THRESHOLD};
    match st {
        "STR" => "Strength: power with STR weapons, +2 max HP per point, +1 armor per 4 points; unarmed hits use STR + DEX.".into(),
        "DEX" => "Dexterity: initiative (8 + DEX - gear burden) and move rate, power with DEX weapons and of shots without a ranged weapon.".into(),
        "INT" => "Intelligence: debuff resistance (2.5% per point) and power with INT weapons.".into(),
        "CONS" => format!("Constitution: +{HP_PER_CONS} max HP per point."),
        "PERC" => format!("Perception: crit chance +{CRIT_PER_PERC}% per point above {CRIT_PERC_FLOOR}; at {RANGE_PERC_THRESHOLD} or more, ranged weapons reach 1 tile further."),
        "KNOW" => format!("Knowledge: from {KNOW_UNLOCK_BASE}, every {KNOW_UNLOCK_STEP} points open skill families one level earlier (up to {MAX_UNLOCK_REDUCTION} levels)."),
        _ => String::new(),
    }
}

/// What a derived value (`derived` labels) means, for the detail pane.
fn derived_desc(label: &str) -> String {
    use emberwake_rules::damage::{ARMOR_K, CRIT_BASE, CRIT_PER_PERC, CRIT_PERC_FLOOR};
    use emberwake_rules::stats::HP_PER_CONS;
    match label {
        "Max HP" => format!("Health: 60 + {HP_PER_CONS} per CONS + 2 per STR."),
        "Initiative" => "Initiative: 8 + DEX - the burden of worn gear and carry overload (at least 1); units with more act earlier.".into(),
        "Tiles per move" => "Tiles one move covers (move rate): (8 + DEX + 2) / 5, from 1 to 4; burden and overload lower it only past initiative 1; haste adds 1, slow takes 1.".into(),
        "Crit %" => format!("Critical hit chance: {CRIT_BASE}% + {CRIT_PER_PERC}% per PERC above {CRIT_PERC_FLOOR}, plus the weapon proficiency bonus."),
        "Melee power" => "Melee hit power: the weapon's power (with tier and proficiency bonuses) + its scaling stat x your proficiency scaling.".into(),
        "Ranged power" => "Ranged hit power, the same way with a ranged weapon; without one, DEX alone.".into(),
        "Armor" => format!("Armor rating: gear mitigation + STR / 4; it cuts damage taken by rating / (rating + {ARMOR_K})."),
        "Debuff resist %" => "Chance to shake off a debuff: 2.5% per INT, plus the unit's own resistances.".into(),
        // PR5-31: AP is a pool a round refills only in part (`status::regen_ap`), priced by `skill::ap_cost_by`
        "AP" => "Action points: the most this unit holds; each round refills some or all of it (the battle's AP regen). A skill costs its level (1-5) in AP, Move 1 and Rest nothing, or the AP cost its row sets under the AP cost rule.".into(),
        _ => String::new(),
    }
}

impl Character {
    pub fn new(cx: &Cx, member: &str, tab: &str) -> Self {
        let gs = cx.gs();
        let first = gs.party.members.first().map(|m| m.id.clone()).unwrap_or_default();
        let member = if gs.party.member(member).is_some() { member.to_string() } else { first };
        let tab = TABS.iter().find(|t| t.0 == tab).map(|t| t.0).unwrap_or("stats");
        Self { member, tab, draft: IndexMap::new(), class_slots: Vec::new(), extra_slots: Vec::new(), ranks: IndexMap::new(), using_default: true, mouse: (0, 0), skills_loaded: false, gear: None, gear_stacks: false, gear_world: String::new(), pending_switch: None, scroll: 0, gear_scroll: 0, detail: String::new(), terms: None, deck: Deck::default(), deck_view: "owned", follow_open: None, faces: crate::portraits::Faces::default(), pick: None, w: Vec::new() }
    }

    /// ENGINE-23: the Gear tab's draft as the loadout view reads it: the open draft (the member and the stash), else
    /// the member and the party stash as saved, with whether the pouch holds stacks (`pouch_stacks`).
    pub(crate) fn gear_now(&self, cx: &Cx) -> (UnitState, Stash, bool) {
        match &self.gear {
            Some((w, st)) => (w.clone(), st.clone(), self.gear_stacks),
            None => (self.m(cx).clone(), cx.gs().party.stash.clone(), cx.data.ruleset(&cx.gs().world_id).numbers.pouch_stacks),
        }
    }

    /// ENGINE-23: the member shown and whether the Gear tab's draft differs from the saved state (Reset and Confirm on).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn gear_member(&self) -> &str {
        &self.member
    }

    pub(crate) fn gear_dirty(&self, cx: &Cx) -> bool {
        self.gear.as_ref().is_some_and(|(w, st)| w != self.m(cx) || *st != cx.gs().party.stash)
    }

    fn m<'a>(&self, cx: &'a Cx) -> &'a UnitState {
        cx.gs().party.member(&self.member).expect("member")
    }

    /// ENGINE-21 (UISPLIT1-H Stage A): the member shown, the open tab, the level-up draft and the deck tab's right
    /// column ("owned" or "order"), as the character views read them.
    pub(crate) fn member(&self) -> &str {
        &self.member
    }

    pub(crate) fn tab(&self) -> &'static str {
        self.tab
    }

    pub(crate) fn level_draft(&self) -> &IndexMap<String, i64> {
        &self.draft
    }

    pub(crate) fn deck_view(&self) -> &'static str {
        self.deck_view
    }

    /// ENGINE-21: the Skills tab's draft as the skills views read it: the open draft, else the member's saved skills as
    /// the tab loads them (the deck terms under the deck rule, the deck, the classic slots, whether they are the
    /// default).
    pub(crate) fn skills_now(&self, cx: &Cx) -> (Option<DeckTerms>, Deck, SkillSlots, bool) {
        if self.skills_loaded {
            return (self.terms.clone(), self.deck.clone(), self.slots(), self.using_default);
        }
        let m = self.m(cx);
        // RULESET1 9 D6: under the deck rule the tab edits the deck (classic: today's slots)
        let terms = DeckTerms::for_member(&cx.data, m, &cx.gs().world_id, &cx.data.ruleset(&cx.gs().world_id));
        let using_default = m.loadout_class.is_empty() && m.loadout_extra.is_empty();
        let (class, extra) = if using_default {
            SkillSlots::default_of(&cx.data, m, &cx.gs().world_id).unwrap_or_else(|| (self.class_slots.clone(), self.extra_slots.clone()))
        } else {
            (m.loadout_class.clone(), m.loadout_extra.clone())
        };
        (terms, m.deck.clone(), SkillSlots { class, extra, ranks: m.loadout_ranks.clone() }, using_default)
    }

    pub(crate) fn has_draft(&self, cx: &Cx) -> bool {
        match self.tab {
            "level_up" => self.draft.values().sum::<i64>() > 0,
            "skills" if self.terms.is_some() => self.skills_loaded && self.deck != self.m(cx).deck,
            "skills" => {
                let m = self.m(cx);
                let (c, e) = if self.using_default { (Vec::new(), Vec::new()) } else { (self.class_slots.clone(), self.extra_slots.clone()) };
                self.skills_loaded && (c != m.loadout_class || e != m.loadout_extra || self.ranks != m.loadout_ranks)
            }
            "gear" => self.gear.as_ref().is_some_and(|(w, st)| w != self.m(cx) || *st != cx.gs().party.stash),
            _ => false,
        }
    }

    fn drop_drafts(&mut self) {
        self.pick = None;
        self.draft.clear();
        self.skills_loaded = false;
        self.gear = None;
    }

    fn load_skills(&mut self, cx: &Cx) {
        if self.skills_loaded {
            return;
        }
        let (terms, deck, slots, using_default) = self.skills_now(cx);
        (self.terms, self.deck, self.using_default) = (terms, deck, using_default);
        self.set_slots(slots);
        self.skills_loaded = true;
    }

    /// The member's class path families in the played world (`party_ops::path_families`).
    pub(crate) fn path_families(&self, cx: &Cx) -> Vec<String> {
        party_ops::path_families(&cx.data, self.m(cx), &cx.gs().world_id)
    }

    /// The highest unlocked rank of `family` (`party_ops::top_rank`): what a newly slotted skill stores.
    fn top_rank(&self, cx: &Cx, family: &str) -> Option<i64> {
        party_ops::top_rank(&cx.data, self.m(cx), &cx.gs().world_id, family)
    }

    /// The classic draft as the kit edits it.
    fn slots(&self) -> SkillSlots {
        SkillSlots { class: self.class_slots.clone(), extra: self.extra_slots.clone(), ranks: self.ranks.clone() }
    }

    fn set_slots(&mut self, s: SkillSlots) {
        (self.class_slots, self.extra_slots, self.ranks) = (s.class, s.extra, s.ranks);
    }

    /// The draft after dropping payload `from` on target `to` (`SkillSlots::after_drop`), or why it can't be done.
    fn skills_after_drop(&self, cx: &Cx, from: &str, to: &str) -> Result<SkillSlots, String> {
        self.slots().after_drop(&self.path_families(cx), from, to, &|f| self.top_rank(cx, f))
    }

    fn fill_default(&mut self, cx: &Cx) {
        if let Some((class, extra)) = SkillSlots::default_of(&cx.data, self.m(cx), &cx.gs().world_id) {
            self.class_slots = class;
            self.extra_slots = extra;
        }
    }

    fn load_gear(&mut self, cx: &Cx) {
        if self.gear.is_none() {
            self.gear = Some((self.m(cx).clone(), cx.gs().party.stash.clone()));
            self.gear_stacks = cx.data.ruleset(&cx.gs().world_id).numbers.pouch_stacks;
            self.gear_world = cx.gs().world_id.clone();
        }
    }

    /// A member or tab switch; with a draft open it asks first (router.ask(DISCARD_QUESTION), No the default: ASKNO1) and applies on Yes.
    fn switch(&mut self, cx: &mut Cx, member: Option<String>, tab: Option<&'static str>) {
        if self.has_draft(cx) {
            self.pending_switch = Some((member, tab));
            cx.ask_tag_no("Discard the changes on this tab?", "character.discard");
        } else {
            self.apply_switch(member, tab);
        }
    }

    fn apply_switch(&mut self, member: Option<String>, tab: Option<&'static str>) {
        self.drop_drafts();
        if let Some(m) = member {
            self.member = m;
        }
        if let Some(t) = tab {
            self.tab = t;
        }
    }

    /// Answers to this screen's questions (taken on the frame after the question closes).
    fn take_answers(&mut self, cx: &mut Cx) {
        if cx.take_answer("character.discard") {
            if let Some((m, t)) = self.pending_switch.take() {
                self.apply_switch(m, t);
            }
        }
        if cx.take_answer("character.close") {
            cx.nav.push(Nav::Pop);
        }
        if cx.take_answer("character.spend") {
            let d = cx.data.clone();
            let draft: serde_json::Map<String, Value> = self.draft.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
            let id = self.member.clone();
            if let Some(m) = cx.gs_mut().party.member_mut(&id) {
                let errors = progression::confirm(&d, m, &draft);
                if errors.is_empty() {
                    self.draft.clear();
                } else {
                    show_errors(cx, errors);
                }
            }
        }
    }

    pub(crate) fn act(&mut self, cx: &mut Cx, a: PAct) {
        let d = cx.data.clone();
        match a {
            PAct::SlotPress(id) => {
                self.slot_enter(cx, &id);
            }
            PAct::Member(step) => {
                let ids: Vec<String> = cx.gs().party.members.iter().map(|m| m.id.clone()).collect();
                if ids.len() < 2 {
                    return;
                }
                let at = ids.iter().position(|i| *i == self.member).unwrap_or(0) as i64;
                let next = ids[(at + step).rem_euclid(ids.len() as i64) as usize].clone();
                self.switch(cx, Some(next), None);
            }
            PAct::Tab(t) => {
                if t != self.tab {
                    self.switch(cx, None, Some(t));
                }
            }
            PAct::Close => {
                if self.has_draft(cx) {
                    cx.ask_tag_no("Discard the changes on this tab?", "character.close");
                } else {
                    cx.nav.push(Nav::Pop);
                }
            }
            PAct::ToggleActive => {
                let id = self.member.clone();
                if let Err(e) = roster::toggle_active(&mut cx.gs_mut().party, &id) {
                    show_errors(cx, vec![e]);
                }
            }
            PAct::Add(stat) => {
                let left = self.m(cx).unspent(&d) - self.draft.values().sum::<i64>();
                if left > 0 {
                    *self.draft.entry(stat.into()).or_insert(0) += 1;
                }
            }
            PAct::Remove(stat) => {
                if let Some(v) = self.draft.get_mut(stat) {
                    *v -= 1;
                    if *v <= 0 {
                        self.draft.shift_remove(stat);
                    }
                }
            }
            PAct::Auto => {
                let m = self.m(cx);
                let left = m.unspent(&d) - self.draft.values().sum::<i64>();
                if let (Some(arch), true) = (d.cat.classes.get(&m.class_id(&d)), left > 0) {
                    for (k, v) in emberwake_rules::stats::auto_spend(&arch.unit_shares().growth, left as i32) {
                        if v > 0 {
                            *self.draft.entry(k).or_insert(0) += v as i64;
                        }
                    }
                }
            }
            PAct::Revert => self.draft.clear(),
            PAct::ConfirmLevel => {
                if self.draft.values().sum::<i64>() > 0 {
                    cx.ask_tag("Spend these points? This is permanent.", "character.spend");
                }
            }
            PAct::Slot(fam) => {
                // SKILLUI1 click path: the first free slot of the family's group (a class path family may use a free
                // extra slot when the class slots are full, Q3 A); a full group says how to make room.
                self.load_skills(cx);
                let path = self.path_families(cx);
                let slotted = self.slots().slot(&path, &fam, &|f| self.top_rank(cx, f));
                match slotted {
                    Ok(Some(s)) => {
                        self.using_default = false;
                        self.set_slots(s);
                    }
                    Ok(None) => {}
                    Err(e) => cx.notice.push(e),
                }
            }
            PAct::Unslot(class, i) => {
                self.load_skills(cx);
                self.using_default = false;
                let mut s = self.slots();
                s.unslot(class, i);
                self.set_slots(s);
            }
            PAct::RankStep(class, i, step) => {
                self.load_skills(cx);
                let Some(fam) = (if class { &self.class_slots } else { &self.extra_slots }).get(i).cloned() else { return };
                let Some(b) = progression::build_with(&d, self.m(cx), &cx.gs().world_id, false) else { return };
                let ranks = b.unit.selectable_ranks(&d.cat, &fam);
                if let Some(next) = party_ops::rank_step(&ranks, self.ranks.get(&fam).map(|&r| r as i32), step) {
                    self.ranks.insert(fam, next as i64);
                }
            }
            PAct::ClearAll => {
                self.load_skills(cx);
                self.using_default = false;
                self.class_slots.clear();
                self.extra_slots.clear();
                self.ranks.clear();
            }
            PAct::DeckSlot(kind, id) => self.deck_edit(cx, |t, deck| t.slot(deck, kind, &id)),
            PAct::DeckUnslot(kind, i) => self.deck_edit(cx, |t, deck| t.unslot(deck, kind, i)),
            PAct::DeckView(v) => {
                self.deck_view = v;
                self.scroll = 0;
            }
            PAct::OrderUp(intent, i) if i > 0 => self.deck_edit(cx, |t, deck| t.after_drop(deck, &format!("order.{intent}.{i}"), &format!("order.{intent}.{}", i - 1))),
            PAct::OrderUp(..) => {}
            PAct::FollowOpen(op) => self.follow_open = if self.follow_open.as_deref() == Some(op.as_str()) { None } else { Some(op) },
            PAct::FollowAdd(op, fam) => self.deck_edit(cx, |t, deck| t.follow_add(deck, &op, &fam, None)),
            PAct::FollowRemove(op, k) => self.deck_edit(cx, |t, deck| t.follow_remove(deck, &op, k)),
            PAct::FollowClear(op) => self.deck_edit(cx, |t, deck| t.follow_clear(deck, &op)),
            PAct::OrderAuto => self.deck_edit(cx, |t, deck| Ok(t.order_auto(deck))),
            PAct::UseDefault if self.terms.is_some() => self.deck = Deck::default(),
            PAct::ConfirmSkills if self.terms.is_some() => {
                let mut work = self.m(cx).clone();
                work.deck = self.deck.clone();
                let errors = work.deck_errors(&d, &format!("Unit '{}'", work.id));
                if errors.is_empty() {
                    let id = self.member.clone();
                    if let Some(m) = cx.gs_mut().party.member_mut(&id) {
                        m.deck = work.deck;
                    }
                    self.skills_loaded = false;
                } else {
                    show_errors(cx, errors);
                }
            }
            PAct::UseDefault => {
                self.using_default = true;
                self.fill_default(cx);
                let mut s = self.slots();
                s.keep_slotted_ranks();
                self.set_slots(s);
            }
            PAct::ResetSkills => self.skills_loaded = false,
            PAct::ConfirmSkills => match self.slots().confirmed(&d, self.m(cx), &cx.gs().world_id, self.using_default) {
                Ok(work) => {
                    let id = self.member.clone();
                    if let Some(m) = cx.gs_mut().party.member_mut(&id) {
                        m.loadout_class = work.loadout_class;
                        m.loadout_extra = work.loadout_extra;
                        m.loadout_ranks = work.loadout_ranks;
                    }
                    self.skills_loaded = false;
                }
                Err(errors) => show_errors(cx, errors),
            },
            PAct::Unequip(slot) => self.gear_move(cx, |d, world, work, stash| take_off(d, world, work, stash, &slot)),
            PAct::Equip(item) => self.gear_move(cx, |d, world, work, stash| equip(d, world, work, stash, &item, None)),
            PAct::ReadBook(item) => self.read_book(cx, &item),
            PAct::PouchAdd(item) => {
                let stacks = self.stacks_on(cx);
                self.gear_move(cx, |d, _, work, stash| pouch_put(d, work, stash, &item, None, stacks))
            }
            PAct::PouchRemove(i) => {
                let stacks = self.stacks_on(cx);
                self.gear_move(cx, |_, _, work, stash| pouch_take(work, stash, i, stacks))
            }
            PAct::PouchPack(item, n) => self.gear_move(cx, |d, _, work, stash| party_ops::pack(d, work, stash, &item, n)),
            PAct::ResetGear => self.gear = None,
            PAct::ConfirmGear => {
                let Some((work, stash)) = self.gear.clone() else { return };
                let errors = work.validate(&d);
                if !errors.is_empty() {
                    show_errors(cx, errors);
                    return;
                }
                let id = self.member.clone();
                let gs = cx.gs_mut();
                if let Some(m) = gs.party.member_mut(&id) {
                    m.equipment = work.equipment;
                    m.pouch = work.pouch;
                    m.pouch_packed = work.pouch_packed;
                }
                gs.party.stash = stash;
                // AUDIT-04 (PR5-40): the weapon instances follow the new gear at once (a stashed masterwork taken into
                // the main hand wields its instance, so its technique opens now, not at the next fight or load)
                emberwake_world::weapons::sync(&d, gs);
                self.gear = None;
            }
        }
    }
}

impl Character {
    /// RULESET1 9 D6: one deck edit on the draft (loaded first); a refused edit says why in a notice.
    fn deck_edit(&mut self, cx: &mut Cx, edit: impl FnOnce(&DeckTerms, &Deck) -> Result<Deck, String>) {
        self.load_skills(cx);
        let Some(t) = &self.terms else { return };
        match edit(t, &self.deck) {
            Ok(d) => self.deck = d,
            Err(e) => cx.notice.push(e),
        }
    }

    /// One gear move on the draft (loaded first); a refused move shows its reason. INTENT2-U: under `pouch_stacks` the
    /// pouch is not topped up here: only the kit's auto-fill at combat start and after a fight moves copies in.
    fn gear_move(&mut self, cx: &mut Cx, mv: impl FnOnce(&Data, &str, &mut UnitState, &mut Stash) -> Result<(), String>) {
        self.load_gear(cx);
        let d = cx.data.clone();
        let world = cx.gs().world_id.clone();
        let (work, stash) = self.gear.as_mut().unwrap();
        if let Err(e) = mv(&d, &world, work, stash) {
            show_errors(cx, vec![e]);
        }
    }

    /// PK2-FOLLOWUP (PR5-36, FB-214 (f)): the hero reads mastery book `item` from the party stash (the kit's
    /// `mastery::read_book`: its family's mastery XP at the proficiency rate; refused below proficiency 2, at mastery 3
    /// or before mastery opens). The read applies at once (no Confirm); an open gear draft follows it (one copy fewer in
    /// its stash, the hero's mastery), so the draft stays clean. A refusal shows its reason.
    fn read_book(&mut self, cx: &mut Cx, item: &str) {
        let d = cx.data.clone();
        let id = self.member.clone();
        let res = emberwake_world::mastery::read_book(&d, cx.gs_mut(), &id, item);
        if !json::b(&res, "ok", false) {
            show_errors(cx, json::sget(&res, "errors"));
            return;
        }
        let xp = cx.gs().party.member(&id).map(|m| m.mastery_xp.clone()).unwrap_or_default();
        if let Some((work, stash)) = self.gear.as_mut() {
            work.mastery_xp = xp;
            let left = stash.get(item).copied().unwrap_or(0) - 1;
            if left > 0 {
                stash.insert(item.to_string(), left);
            } else {
                stash.shift_remove(item);
            }
        }
        for n in json::sget(&res, "notes") {
            cx.log(n.clone());
            cx.notice.push(n);
        }
    }

    /// INTENT2-U: whether the gear draft (loaded first) plays `pouch_stacks`.
    fn stacks_on(&mut self, cx: &Cx) -> bool {
        self.load_gear(cx);
        self.gear_stacks
    }

    /// PR7-92: the drop key of the open tab's list (emptying a slot puts what it holds there).
    fn list_key(&self) -> &'static str {
        match self.tab {
            "gear" => "stash",
            _ if self.terms.is_some() => "deck.list",
            _ => "list",
        }
    }

    /// PR7-92 (INPUT-REACH2): Enter (or a press with no drag) on widget `id`. On a slot: with no pick a filled slot is
    /// picked; with one, the pick goes there (a move, or a swap when filled; the same move as a drag) and the same slot
    /// drops it. On a list row with a pick: that row goes into the picked slot. On the list itself with a pick: the
    /// picked slot is emptied. False: nothing for the keys to do here (the press stays a click).
    pub(crate) fn slot_enter(&mut self, cx: &mut Cx, id: &str) -> bool {
        let Some(w) = self.w.iter().find(|w| w.id == id) else { return false };
        let (drag, drop) = (w.drag.clone(), w.drop.clone());
        if let Some(to) = drop.clone().filter(|k| is_slot_key(k)) {
            match self.pick.take() {
                None => self.pick = drag.map(|from| Pick { id: id.to_string(), from, to }),
                Some(p) if p.id == id => {}
                Some(p) => self.accept_drop(cx, &p.from, &to),
            }
            return true;
        }
        let Some(p) = self.pick.clone() else { return false };
        if drop.as_deref() == Some(self.list_key()) {
            self.pick = None;
            self.accept_drop(cx, &p.from, self.list_key());
            return true;
        }
        if let Some(from) = drag {
            self.pick = None;
            self.accept_drop(cx, &from, &p.to);
            return true;
        }
        false
    }

    /// PR7-92: Space (pad X) on slot widget `id`: a filled slot is emptied (what a drag to the list does), the pick
    /// dropped. False when `id` is not a slot.
    pub(crate) fn slot_empty(&mut self, cx: &mut Cx, id: &str) -> bool {
        let Some(w) = self.w.iter().find(|w| w.id == id) else { return false };
        if !w.drop.as_deref().is_some_and(is_slot_key) {
            return false;
        }
        let drag = w.drag.clone();
        self.pick = None;
        if let Some(from) = drag {
            self.accept_drop(cx, &from, self.list_key());
        }
        true
    }

    /// The draft after the drop of payload `from` on target `to` (GEARUI1 drag and drop), or why it can't be done.
    fn after_drop(&self, d: &Data, from: &str, to: &str) -> Result<(UnitState, Stash), String> {
        let (mut work, mut stash) = self.gear.clone().ok_or("No gear draft.")?;
        drop_move(d, &self.gear_world, &mut work, &mut stash, from, to, self.gear_stacks)?;
        Ok((work, stash))
    }
}

/// INTENT2-U: one pip of a pouch stack on the Party Screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pip {
    /// A copy in the pouch.
    Filled,
    /// Packed but missing (spent, or the stash is short).
    Hollow,
    /// Above the packed count, up to the stack limit.
    Dim,
}

/// INTENT2-U ("Stacks & Auto-Fill"): a stack slot's pips, visual only: one per copy the stack can hold (`limit`, capped at
/// 5), filled for the `cur` copies in the pouch, hollow up to the `packed` count, dimmed above it.
pub(crate) fn pouch_pips(cur: i64, packed: i64, limit: i64) -> Vec<Pip> {
    (0..limit.min(5)).map(|k| if k < cur { Pip::Filled } else if k < packed { Pip::Hollow } else { Pip::Dim }).collect()
}

impl Screen<GameCx> for Character {
    /// At rest only the portrait moves, and slowly.
    fn frame_need(&self, _cx: &Cx) -> FrameNeed {
        FrameNeed::Within(SLOW_LIFE)
    }
    fn id(&self) -> &'static str {
        "character"
    }
    fn overlay(&self) -> bool {
        true
    }
    /// STYLE-PASS1B (`PR7-48` (2)): a panel-shell screen; a panel opened over it takes its place until it closes.
    fn panel(&self) -> bool {
        true
    }

    fn draw(&mut self, cx: &mut Cx, g: &mut Gfx, mouse: (i32, i32), live: bool) {
        self.take_answers(cx);
        let d = cx.data.clone();
        if cx.gs().party.member(&self.member).is_none() {
            self.member = cx.gs().party.members.first().map(|m| m.id.clone()).unwrap_or_default();
        }
        let m = self.m(cx).clone();
        let mut ui: Ui<PAct> = Ui::new(g, mouse, live);
        ui.p.fill(Rect::new(0, 0, W, H), th().game("popup_veil", rgba(0, 0, 0, 110)));
        let fr = Rect::new(16, 16, 608, 328);
        // PR7-37 (PT-07): an opaque backing, so a screen under the window (the game menu it was opened from) never
        // shows through its frame
        ui.p.fill(fr, th().bg);
        ui.frame_in("ornate", fr, "Character", true);
        ui.close_x("character.close", Rect::new(fr.x + fr.w - 26, fr.y + 8, 19, 18), PAct::Close);
        let unspent = m.unspent(&d);
        let pick = format!("{}  Lv {}{}", crate::hub::member_name(cx, &m), m.level(&d), if unspent > 0 { format!("  +{unspent}") } else { String::new() });
        let pw = ui.p.text_w(&pick, BODY + 1.0) as i32 + 12;
        // CONTROLS-UI1B: the keys beside the name are the bound ones
        let keys = crate::controls_view::hints(&cx.settings.v);
        let (q, e) = (keys.key_hint(Key::Char('q')), keys.key_hint(Key::Char('e')));
        let wider = (ui.p.text_w(&q, BODY + 1.0) - ui.p.text_w("Q", BODY + 1.0)).max(0.0);
        ui.p.text(320.0 - pw as f32 / 2.0 - 10.0 - wider, 57.0, &q, BODY + 1.0, th().dim);
        ui.button_full("character.member", Rect::new(320 - pw / 2, 53, pw, 17), &pick, PAct::Member(1), true, true, BODY + 1.0, tip(&format!("Next member ({e})"), &format!("{q} / {e} cycle the party.")));
        ui.p.text(320.0 + pw as f32 / 2.0 + 4.0, 57.0, &e, BODY + 1.0, th().dim);
        // PORTRAITFX1-R: the member's portrait (its carried HP and conditions hold the state rows; the initial without a
        // file)
        self.faces.begin();
        let pr = Rect::new(fr.x + 10, 44, PORTRAIT, PORTRAIT);
        let (who, look) = crate::hub::member_portrait(&d, cx.gs(), &m);
        self.faces.draw(&mut ui.p, cx, &who, &look, "roster", pr);
        ui.push("character.portrait", "portrait", crate::hub::member_name(cx, &m), pr, true, false, None, Vec::new());
        for (i, (id, label)) in TABS.iter().enumerate() {
            let label = if *id == "level_up" { format!("{label} ({unspent})") } else { label.to_string() };
            ui.tab(&format!("character.tab.{id}"), Rect::new(174 + i as i32 * 74, 78, 70, 18), &label, PAct::Tab(id), self.tab == *id);
        }
        self.detail.clear();
        self.mouse = mouse;
        match self.tab {
            "stats" => self.draw_stats(&mut ui, cx, &m),
            "level_up" => self.draw_level(&mut ui, cx, &m),
            "skills" => self.draw_skills(&mut ui, cx, &m),
            _ => self.draw_gear(&mut ui, cx, &m),
        }
        // PR7-92: the picked slot is outlined while it waits (dropped when what it held has gone)
        let picked = self.pick.as_ref().and_then(|p| ui.widgets.iter().find(|w| w.id == p.id && w.drag.as_deref() == Some(p.from.as_str()))).map(|w| (w.rect, w.text.clone()));
        if picked.is_none() {
            self.pick = None;
        }
        if let Some((r, _)) = picked {
            ui.p.panel(Rect::new(r.x - 1, r.y - 1, r.w + 2, r.h + 2), rgba(0, 0, 0, 0), th().gold, 2.0);
        }
        let dbox = Rect::new(25, 275, 590, 31);
        ui.p.panel(dbox, th().game("party_box", rgba(20, 28, 46, 255)), th().edge, 2.0);
        // while dragging on the Skills tab the pane says where the skill can go (SKILLUI1), not the hovered card
        let dragging_skill = self.tab == "skills" && ui.dragging().is_some() && !self.detail.is_empty();
        // PR7-92: the hint line names the keys of a pick, or of the slot the keyboard focus is on
        let (enter, space, esc) = (keys.key_hint(Key::Enter), keys.key_hint(Key::Space), keys.key_hint(Key::Esc));
        let on_slot = ui.focus_id().and_then(|f| ui.widgets.iter().find(|w| w.id == f)).is_some_and(|w| w.drop.as_deref().is_some_and(is_slot_key));
        let key_hint = match &picked {
            Some((_, label)) if ui.dragging().is_none() => Some(format!("Picked {label}: {enter} on a slot or a list row puts it there (a swap when the slot is filled); {esc} drops the pick.")),
            None if on_slot => Some(format!("{enter} picks this slot, then {enter} on a list row or another slot places or swaps it; {space} (pad X) empties it.")),
            _ => None,
        };
        let hovered = ui.widgets.iter().rev().find(|w| !dragging_skill && w.rect.contains(mouse.0, mouse.1) && w.tip.len() > 1).map(|w| w.tip[1].0.clone());
        let text = key_hint.or(hovered).unwrap_or_else(|| if self.detail.is_empty() { "Move to a row to read what it does.".into() } else { self.detail.clone() });
        ui.para(30, 279, 580, &text, BODY, th().text);
        self.w = ui.widgets;
    }

    /// PORTRAITFX1 4.5: the portrait's clock moves by the frame's wall time (at most 100 ms a frame).
    fn tick(&mut self, _cx: &mut Cx) {
        self.faces.tick();
    }

    fn key(&mut self, cx: &mut Cx, k: Key) {
        match k {
            Key::Char('q') => self.act(cx, PAct::Member(-1)),
            Key::Char('e') => self.act(cx, PAct::Member(1)),
            _ => {}
        }
    }

    /// Esc drops a pick (PR7-92), else closes (the right-click unslot of `back` is for the mouse only, SKILLUI1 Q4).
    fn escape(&mut self, cx: &mut Cx) {
        if self.pick.take().is_some() {
            return;
        }
        self.act(cx, PAct::Close);
    }

    /// PR7-92 (INPUT-REACH2): Enter picks and places slots (`slot_enter`), Space empties one (`slot_empty`); elsewhere
    /// both press as a click.
    fn press_focus(&mut self, cx: &mut Cx, id: &str, k: Key) -> bool {
        match k {
            Key::Enter => self.slot_enter(cx, id),
            Key::Space => self.slot_empty(cx, id),
            _ => false,
        }
    }

    /// A right click: on the Skills tab over a filled slot it takes the skill out (SKILLUI1 Q4); anywhere else it closes.
    fn back(&mut self, cx: &mut Cx) {
        if self.tab == "skills" && self.terms.is_some() {
            let (mx, my) = self.mouse;
            // INPUT1 FL3: a right click on a follow-up entry takes it out of the list
            let follow = self.w.iter().rev().find(|w| w.rect.contains(mx, my)).and_then(|w| {
                let (op, k) = w.id.strip_prefix("skills.follow.")?.rsplit_once('.')?;
                Some((op.to_string(), k.parse::<usize>().ok()?))
            });
            if let Some((op, k)) = follow.filter(|(op, _)| !op.starts_with("add.")) {
                if self.terms.as_ref().is_some_and(|t| k < t.follow_list(&t.shown(&self.deck), &op).len()) {
                    self.act(cx, PAct::FollowRemove(op, k));
                }
                return;
            }
            let over = self.w.iter().rev().find(|w| w.rect.contains(mx, my) && DECK_KINDS.iter().any(|k| w.id.starts_with(&format!("skills.{}.", k.0))));
            if let Some(w) = over {
                let kind = DECK_KINDS.iter().find(|k| w.id.starts_with(&format!("skills.{}.", k.0))).map(|k| k.0).unwrap_or("active");
                let i: usize = w.id.rsplit('.').next().and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
                if self.terms.as_ref().is_some_and(|t| i < DeckTerms::list(&t.shown(&self.deck), kind).len()) {
                    self.act(cx, PAct::DeckUnslot(kind, i));
                }
                return;
            }
        } else if self.tab == "skills" {
            let (mx, my) = self.mouse;
            let over = self.w.iter().rev().find(|w| w.rect.contains(mx, my) && (w.id.starts_with("skills.class.") || w.id.starts_with("skills.extra.")));
            if let Some(w) = over {
                let class = w.id.starts_with("skills.class.");
                let i: usize = w.id.rsplit('.').next().and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
                if i < (if class { self.class_slots.len() } else { self.extra_slots.len() }) {
                    self.act(cx, PAct::Unslot(class, i));
                }
                return;
            }
        }
        self.act(cx, PAct::Close);
    }

    fn wheel(&mut self, _cx: &mut Cx, lines: i32) {
        let at = if self.tab == "gear" { &mut self.gear_scroll } else { &mut self.scroll };
        *at = (*at as i64 - lines as i64).max(0) as usize;
    }

    /// GEARUI1 and SKILLUI1: a drop is valid when the move it makes is (the same rules as the clicks).
    fn can_drop(&self, cx: &Cx, from: &str, to: &str) -> bool {
        match self.tab {
            "gear" => self.after_drop(&cx.data, from, to).is_ok(),
            "skills" if self.terms.is_some() => self.terms.as_ref().is_some_and(|t| t.after_drop(&self.deck, from, to).is_ok()),
            "skills" => self.skills_after_drop(cx, from, to).is_ok(),
            _ => false,
        }
    }

    fn accept_drop(&mut self, cx: &mut Cx, from: &str, to: &str) {
        if self.tab == "skills" {
            self.load_skills(cx);
            if let Some(t) = &self.terms {
                match t.after_drop(&self.deck, from, to) {
                    Ok(d) => self.deck = d,
                    Err(e) => show_errors(cx, vec![e]),
                }
                return;
            }
            match self.skills_after_drop(cx, from, to) {
                Ok(s) => {
                    self.set_slots(s);
                    self.using_default = false;
                }
                Err(e) => show_errors(cx, vec![e]),
            }
            return;
        }
        self.load_gear(cx);
        match self.after_drop(&cx.data, from, to) {
            Ok(draft) => self.gear = Some(draft),
            Err(e) => show_errors(cx, vec![e]),
        }
    }

    fn state(&self, cx: &Cx) -> Value {
        let mut out = json!({"pick": self.pick.as_ref().map(|p| p.id.clone()), "member": self.member, "tab": self.tab, "draft": self.draft.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<serde_json::Map<String, Value>>(), "has_draft": self.has_draft(cx), "portraits": self.faces.state()});
        // ENGINE-21 (UISPLIT1-H Stage A): the window's view-model and the open tab's (ENGINE-23: the loadout's on the Gear
        // tab)
        out["shell"] = crate::character_view::character(cx, self).to_json();
        out["view"] = crate::character_view::tab_view(cx, self).to_json();
        if let (true, Some(t)) = (self.tab == "skills", &self.terms) {
            let shown = t.shown(&self.deck);
            out["deck"] = deck_json(&self.deck);
            out["deck_shown"] = deck_json(&shown);
            out["deck_auto"] = json!(self.deck.is_empty());
            out["deck_view"] = json!(self.deck_view);
            out["deck_order"] = Value::Object(t.intents.iter().map(|i| (i.clone(), json!(t.order(&shown, i)))).collect());
            out["basics"] = json!(t.basics);
        } else if self.tab == "skills" {
            out["class"] = json!(self.class_slots);
            out["extra"] = json!(self.extra_slots);
            out["ranks"] = Value::Object(self.ranks.iter().map(|(k, v)| (k.clone(), json!(v))).collect());
            out["using_default"] = json!(self.using_default);
        }
        out
    }

    /// PR7-37 (PT-07): a stat row's card opens past the row's right end, off the numbers the rows show (the detail
    /// pane holds the same text); any other card follows the mouse.
    fn draw_tip(&self, p: &mut aegis_ui::painter::Painter, mouse: (i32, i32)) {
        aegis_ui::ui::draw_tip_by(p, &self.w, mouse, |wd| tip_place(&wd.id, wd.rect, mouse));
    }

    widget_plumbing!(own_tip Cx);
}

/// PR7-37 (PT-07): where a Character row's hover card is placed (as for a mouse there), off the numbers: a derived
/// row's (`stats.derived.`, `level.derived.`) just past the row's right end, at the mouse's height; a core stat row's
/// (`stats.<STAT>`, left of the derived column) under the stat table; any other at the mouse.
fn tip_place(id: &str, r: Rect, mouse: (i32, i32)) -> (i32, i32) {
    if id.starts_with("stats.derived.") || id.starts_with("level.derived.") {
        (r.x + r.w, mouse.1)
    } else if id.strip_prefix("stats.").is_some_and(|st| STATS.contains(&st)) {
        (mouse.0, STATS_TABLE_END)
    } else {
        mouse
    }
}

/// PR7-37 (PT-07): the gap between the stat table's Total column and the derived list on the Stats tab.
const DERIVED_GAP: f32 = 18.0;

/// XL-FIX2 (PR7-85, FB-455 b): where a list of `n` stat rows goes, `room` units from its first row's top to its last
/// row's top: a step of `base`, grown to `need` (a line of the text size and a unit) when that is more, closed up to
/// fit the room; when one column cannot give the rows `need`, two columns (the first the longer). Answers (columns,
/// rows per column, step). At Normal text the shipped lists keep one column and their old step.
pub(crate) fn stat_rows_fit(n: usize, base: f32, room: f32, need: f32) -> (usize, usize, f32) {
    let step_in = |per: usize| base.max(need).min(room / (per.max(2) - 1) as f32);
    let one = step_in(n);
    if one + 1e-3 >= need || n < 2 {
        (1, n, one)
    } else {
        let per = n.div_ceil(2);
        (2, per, step_in(per))
    }
}

/// XL-FIX2 (PR7-85): the Stats tab's derived rows end left of this x (its "Bunks" line's right end and a margin).
const DERIVED_RIGHT: f32 = 604.0;

/// PR7-37 (PT-07): the y the Stats tab's stat table ends at (its six rows from 158, 15 apart).
const STATS_TABLE_END: i32 = 158 + 6 * 15;

impl Character {
    fn draw_stats(&mut self, ui: &mut Ui<PAct>, cx: &Cx, m: &UnitState) {
        let d = &cx.data;
        let gs = cx.gs();
        let lvl = m.level(d);
        let end = ui.p.text(68.0, 104.0, &format!("Level {lvl}  ·  XP {} ({} to next)  ·  {} {}", m.total_xp, progression::xp_to_next(d, m.total_xp), crate::hud::term_short(cx, emberwake_world::terms::CURRENCY), gs.party.gold), BODY + 1.0, th().text);
        // ROSTER1-U W2: a wounded member's mark and the HP it takes the field with (the act's cut max)
        let (hp, max, wounded) = crate::hub::field_hp(cx, m);
        if wounded {
            let mark = "Wounded";
            let x = end + 12.0;
            let after = ui.p.text(x, 104.0, mark, BODY + 1.0, th().foe);
            // PR7-41 (PT-34): the HP it takes the field with, named so beside the sheet's (rested) Max HP
            ui.p.text(after + 5.0, 104.0, &format!("field HP {hp} / {max}"), BODY + 1.0, th().dim);
            let w = ui.p.text_w(&format!("{mark} field HP {hp} / {max}"), BODY + 1.0) + 5.0;
            let lh = (ui.p.line_h(BODY + 1.0) + 2.0).ceil() as i32;
            ui.push("stats.wounded", "row", format!("{mark} field HP {hp} / {max}"), Rect::new(x as i32 - 2, 102, w as i32 + 4, lh), true, false, None, tip(mark, &crate::hub::wounded_tip(cx, m)));
        }
        let active = gs.party.active_members().iter().any(|a| a.id == m.id);
        let n = gs.party.active_members().len();
        ui.checkbox("character.active", 72, 122, &format!("In party ({n}/{})", gs.party.max_active), active, PAct::ToggleActive, true);
        let hint_end = ui.p.text(155.0, 122.0, "Keep at least one active member.", BODY + 1.0, th().dim);
        // ROSTER1-U BK1: the bunk chip in a world with a roster block
        if let Some(bunks) = crate::hub::bunks_text(gs) {
            let bw = ui.p.text_w(&bunks, BODY + 1.0);
            ui.p.text((600.0 - bw).max(hint_end + 12.0), 122.0, &bunks, BODY + 1.0, th().dim);
        }
        let Some(arch) = d.cat.classes.get(&m.class_id(d)) else { return };
        let mut spend: IndexMap<String, i32> = m.spend.iter().map(|(k, v)| (k.clone(), *v as i32)).collect();
        if spend.is_empty() {
            spend.insert(STATS[0].into(), 0);
        }
        let cs = emberwake_rules::stats::CharacterStats::new(arch, lvl as i32, &spend);
        let cols = columns(ui, &[(68.0, "Stat"), (112.0, "Base"), (148.0, "Growth"), (190.0, "Spent"), (226.0, "Total")], 10.0);
        for (&(x, _), h) in cols.iter().zip(["Stat", "Base", "Growth", "Spent", "Total"]) {
            ui.p.text(x, 143.0, h, BODY + 1.0, th().dim);
        }
        let table_right = cols[4].1;
        for (i, st) in STATS.iter().enumerate() {
            let y = 158.0 + i as f32 * 15.0;
            let base = arch.base_stats.get(*st).copied().unwrap_or(0);
            let sp = m.spend.get(*st).copied().unwrap_or(0) as i32;
            let total = cs.base(st);
            ui.p.text(68.0, y, st, BODY + 1.0, th().text);
            for (c, v) in cols[1..].iter().zip([base, total - base - sp, sp, total]) {
                ui.p.text_right(c.1, y, &v.to_string(), BODY + 1.0, th().text);
            }
            ui.push(format!("stats.{st}"), "row", format!("{st} {total}"), Rect::new(66, y as i32 - 2, (table_right - 62.0) as i32, 14), true, false, None, tip(st, &stat_desc(st)));
        }
        let rows = derived(d, &cx.gs().world_id, &party_ruleset(cx), m);
        // PR7-37 (PT-07): a clear gap after the table's Total column, so the derived list reads as its own column
        let label_x = 262f32.max(table_right + DERIVED_GAP);
        let value_x = 325f32.max(label_x + rows.iter().map(|r| ui.p.text_w(&r.label, BODY + 1.0)).fold(0.0, f32::max) + 8.0);
        // DERIVE1 4.4: the built-in rows keep their 15 px step; catalog rows past them close the step up to stay above
        // the detail pane (the last row starts at 263 at most). XL-FIX2 (PR7-85): the step grows with the text size,
        // and when one column has no room for it the list takes a second column beside the first
        let need = ui.p.line_h(BODY + 1.0) + 1.0;
        let (ncols, mut per, mut step) = stat_rows_fit(rows.len(), 15.0, 120.0, need);
        let mut xs = vec![(label_x, value_x)];
        if ncols == 2 {
            let widest = |ui: &mut Ui<PAct>, rs: &[DRow], label: bool| rs.iter().map(|r| ui.p.text_w(if label { &r.label } else { &r.shown }, BODY + 1.0)).fold(0.0, f32::max);
            let vx1 = 325f32.max(label_x + widest(ui, &rows[..per], true) + 8.0);
            let lx2 = vx1 + widest(ui, &rows[..per], false) + DERIVED_GAP;
            let vx2 = lx2 + widest(ui, &rows[per..], true) + 8.0;
            if vx2 + widest(ui, &rows[per..], false) <= DERIVED_RIGHT {
                xs = vec![(label_x, vx1), (lx2, vx2)];
            } else {
                // no room for a second column: one, closed up as before
                (per, step) = (rows.len(), 15f32.min(120.0 / (rows.len().max(2) - 1) as f32));
            }
        }
        for (i, r) in rows.iter().enumerate() {
            let c = (i / per.max(1)).min(xs.len() - 1);
            let ((lx, vx), y) = (xs[c], 143.0 + (i - c * per) as f32 * step);
            ui.p.text(lx, y, &r.label, BODY + 1.0, th().dim);
            ui.p.text(vx, y, &r.shown, BODY + 1.0, th().text);
            // a row of the first of two columns reaches to the second's labels
            let rw = xs.get(c + 1).map_or((vx - lx) as i32 + 26, |next| (next.0 - lx) as i32 - 1);
            ui.push(format!("stats.derived.{}", r.label), "row", format!("{} {}", r.label, r.shown), Rect::new(lx as i32 - 2, y as i32 - 2, rw, step.min(14f32.max(need)) as i32), true, false, None, tip(&r.label, &r.desc));
        }
        // AUDIT-04 (PR5-40): the PK2 numbers it has (mastery, techniques, keystone, weapon durability), read only, as one
        // compact line between the stat table (its last row ends at 245) and the passives (256): the derived rows keep
        // their step; the hover card and the detail pane hold every row in full
        let pk2 = pk2_rows(d, &cx.gs().world_id, m);
        if !pk2.is_empty() {
            let line = format!("Mastery: {}", pk2.iter().map(|(_, short)| short.as_str()).collect::<Vec<_>>().join(" · "));
            ui.p.text_fit(68.0, PK2_Y as f32, &line, BODY + 1.0, label_x - 78.0, th().text);
            let card: Vec<String> = pk2.iter().map(|(r, _)| format!("{}: {}. {}", r.label, r.shown, r.desc)).collect();
            ui.push("stats.pk2", "row", line, Rect::new(66, PK2_Y - 1, (label_x - 74.0) as i32, 256 - (PK2_Y - 1)), true, false, None, tip("Mastery and weapons", &card.join(" ")));
        }
        // the re-gathered list (FB-63 (2); a hero's temperament is not in the save)
        let owned: Vec<String> = progression::member_passives(d, m).into_iter().filter(|p| d.cat.passives.get(p).is_none_or(|x| x.slot.is_empty())).collect();
        let names: Vec<String> = owned.iter().map(|p| s_or(d.entry("passives", p), "name", p)).collect();
        // PR7-41 (PT-28): these apply with no slot; the slotted passives and the keystone sit on the Skills tab
        let line = format!("Innate passives (no slot): {}", if names.is_empty() { "none".into() } else { names.join(", ") });
        let cut = ui.p.fit(&line, BODY + 1.0, label_x - 78.0) != line;
        ui.p.text_fit(68.0, 258.0, &line, BODY + 1.0, label_x - 78.0, th().dim);
        let about: Vec<String> = owned.iter().map(|p| format!("{}: {}", s_or(d.entry("passives", p), "name", p), json::s(d.entry("passives", p), "description"))).collect();
        let line_h = (ui.p.line_h(BODY + 1.0) + 2.0).ceil().max(13.0) as i32;
        let mut card = tip("Innate passives", &format!("{} Slotted passives and the keystone are on the Skills tab.", if about.is_empty() { "None yet: innate passives come from the hero's background, faction, disciplines and named items.".to_string() } else { about.join(" ") }));
        // XL-FIX2 (PR7-85, FB-455 c): a cut line hovers to its full words
        if cut {
            card.insert(1, (line.clone(), th().text));
        }
        ui.push("stats.passives", "row", line, Rect::new(66, 256, (label_x - 74.0) as i32, line_h), true, false, None, card);
    }

    fn draw_level(&mut self, ui: &mut Ui<PAct>, cx: &Cx, m: &UnitState) {
        let d = &cx.data;
        let drafted: i64 = self.draft.values().sum();
        let left = m.unspent(d) - drafted;
        ui.p.text(70.0, 104.0, &format!("Points left: {left}   (confirmed points are permanent)"), BODY + 1.0, th().dim);
        let Some(arch) = d.cat.classes.get(&m.class_id(d)) else { return };
        let mut spend: IndexMap<String, i32> = m.spend.iter().map(|(k, v)| (k.clone(), *v as i32)).collect();
        spend.entry(STATS[0].into()).or_insert(0);
        let cs = emberwake_rules::stats::CharacterStats::new(arch, m.level(d) as i32, &spend);
        let cols = columns(ui, &[(70.0, "Stat"), (105.0, "Now"), (132.0, "Added"), (165.0, "New")], 8.0);
        for (&(x, _), h) in cols.iter().zip(["Stat", "Now", "Added", "New"]) {
            ui.p.text(x, 122.0, h, BODY + 1.0, th().dim);
        }
        let minus_x = 195.max(cols[3].1 as i32 + 8);
        let auto_x = 266.max(minus_x + 71);
        for (i, st) in STATS.iter().enumerate() {
            let y = 136 + i as i32 * 21;
            let now = cs.base(st) as i64;
            let add = self.draft.get(*st).copied().unwrap_or(0);
            ui.p.text(70.0, y as f32 + 4.0, st, BODY + 1.0, th().text);
            ui.p.text_right(cols[1].1, y as f32 + 4.0, &now.to_string(), BODY + 1.0, th().text);
            ui.p.text_right(cols[2].1, y as f32 + 4.0, &add.to_string(), BODY + 1.0, if add > 0 { th().gold } else { th().dim });
            ui.p.text_right(cols[3].1, y as f32 + 4.0, &(now + add).to_string(), BODY + 1.0, th().text);
            ui.push(format!("level.{st}"), "row", format!("{st} {now} + {add}"), Rect::new(68, y, minus_x - 73, 17), true, false, None, tip(st, &stat_desc(st)));
            ui.button_tip(&format!("level.{st}.minus"), Rect::new(minus_x, y, 23, 17), "-", PAct::Remove(st), add > 0, tip(&format!("-1 {st}"), "Take back a drafted point. Nothing is spent until you Confirm."));
            ui.button_tip(&format!("level.{st}.plus"), Rect::new(minus_x + 31, y, 23, 17), "+", PAct::Add(st), left > 0, tip(&format!("+1 {st}"), &stat_desc(st)));
        }
        ui.button_tip("level.auto", Rect::new(auto_x, 121, 69, 17), "Auto", PAct::Auto, left > 0, tip("Auto", "Spend the remaining points by the class growth weights."));
        ui.button_tip("level.revert", Rect::new(auto_x, 145, 69, 17), "Revert", PAct::Revert, drafted > 0, tip("Revert", "Clear the drafted points. Nothing is spent until you Confirm."));
        let mut work = m.clone();
        for (k, v) in &self.draft {
            *work.spend.entry(k.clone()).or_insert(0) += v;
        }
        let ruleset = party_ruleset(cx);
        let world = &cx.gs().world_id;
        let (before, after) = (derived(d, world, &ruleset, m), derived(d, world, &ruleset, &work));
        let label_x = 352f32.max((auto_x + 86) as f32);
        let value_x = 427f32.max(label_x + after.iter().map(|r| ui.p.text_w(&r.label, BODY + 1.0)).fold(0.0, f32::max) + 8.0);
        // DERIVE1 4.4: as on the Stats tab, more rows close the step up (the last row starts at 257 at most)
        let step = 15f32.min(135.0 / (after.len().max(2) - 1) as f32);
        for (i, r) in after.iter().enumerate() {
            let y = 122.0 + i as f32 * step;
            let old = before.get(i).filter(|b| b.value != r.value);
            let text = old.map_or_else(|| r.shown.clone(), |b| format!("{} -> {}", b.shown, r.shown));
            ui.p.text(label_x, y, &r.label, BODY + 1.0, th().dim);
            ui.p.text(value_x, y, &text, BODY + 1.0, if old.is_some() { th().gold } else { th().text });
            ui.push(format!("level.derived.{}", r.label), "row", format!("{} {}", r.label, r.shown), Rect::new(label_x as i32 - 2, y as i32 - 2, (value_x - label_x) as i32 + 55, step.min(14.0) as i32), true, false, None, tip(&r.label, &r.desc));
        }
        ui.button("level.confirm", Rect::new(500, 312, 70, 18), "Confirm", PAct::ConfirmLevel, drafted > 0);
    }

    fn draw_skills(&mut self, ui: &mut Ui<PAct>, cx: &mut Cx, m: &UnitState) {
        self.load_skills(cx);
        if let Some(t) = self.terms.clone() {
            return self.draw_deck(ui, cx, m, &t);
        }
        let d = &cx.data;
        let cat = &d.cat;
        let Some(b) = progression::build_with(d, m, &cx.gs().world_id, false) else { return };
        let u = &b.unit;
        // FB-107: skill text as the world's ruleset shows it (no stance tokens with stances off)
        let stances = d.ruleset(&cx.gs().world_id).stances();
        let fam_name = |f: &str| cat.tier_one(f).map(|s| s.name.clone()).unwrap_or_else(|| f.to_string());
        let row_of = |f: &str, rank: i32| cat.family_rows(f).into_iter().find(|s| s.tier == rank);
        let path = self.path_families(cx);
        let draft = self.slots();
        let (max_class, max_extra) = (party_ops::slot_cap(true), party_ops::slot_cap(false));
        // Left: the fixed slots, five class and three extra (SKILLUI1 section 4).
        ui.p.text(64.0, 104.0, &format!("Class slots {} / {max_class}", self.class_slots.len()), BODY + 1.0, th().info);
        ui.p.text(150.0, 104.0, if self.using_default { "Default loadout" } else { "Custom loadout" }, BODY, th().dim);
        ui.p.text(64.0, 205.0, &format!("Extra slots {} / {max_extra}", self.extra_slots.len()), BODY + 1.0, th().info);
        for (class, top_y, count) in [(true, 116, max_class), (false, 216, max_extra)] {
            let list = if class { self.class_slots.clone() } else { self.extra_slots.clone() };
            let g = if class { "class" } else { "extra" };
            for i in 0..count {
                let r = Rect::new(64, top_y + i as i32 * 17, 236, 15);
                let id = format!("skills.{g}.{i}");
                let Some(f) = list.get(i) else {
                    ui.p.panel(r, th().game("slot_empty", rgba(20, 28, 46, 120)), th().game("slot_empty_edge", rgba(58, 78, 116, 120)), 2.0);
                    ui.p.text(r.x as f32 + 4.0, r.y as f32 + 3.0, "Empty", BODY, th().dim);
                    let label = if class { "class" } else { "extra" };
                    ui.push(id.clone(), "row", "Empty", r, true, false, Some(PAct::SlotPress(id)), tip(&format!("Empty {label} slot"), "Drag a skill here, or click a skill in the list."));
                    ui.drop_target(format!("slot.{g}.{i}"));
                    continue;
                };
                let ranks = u.selectable_ranks(cat, f);
                let top = ranks.last().copied().unwrap_or(0);
                let chosen = self.ranks.get(f).map(|&r| r as i32);
                let rank = draft_rank(&ranks, chosen);
                let at = ranks.iter().position(|&x| x == rank).unwrap_or(0);
                let row = row_of(f, rank);
                let ap = row.map(|s| emberwake_battle::skill::ap_cost(s, Some(u))).unwrap_or(0);
                let desc = row.map(|s| emberwake_content::source::skill_description(&s.raw, stances)).unwrap_or_default();
                ui.p.panel(r, th().game("slot_filled", rgba(26, 34, 54, 255)), th().edge, 2.0);
                ui.p.text_fit(r.x as f32 + 4.0, r.y as f32 + 3.0, &fam_name(f), BODY, 112.0, th().text);
                let card = vec![(fam_name(f), th().gold), (desc.clone(), th().text), ("Drag to another slot or back to the list. Right click takes it out.".into(), th().dim)];
                ui.push(id.clone(), "row", fam_name(f), r, true, false, Some(PAct::SlotPress(id)), card);
                ui.draggable(format!("slot.{g}.{i}"));
                ui.drop_target(format!("slot.{g}.{i}"));
                // < Rank >: step over the unlocked ranks; GOLD when kept below the highest unlocked rank
                let lines = emberwake_world::skill_text::rank_lines(cat, u, f);
                let step_tip = |to: Option<i32>| -> aegis_ui::ui::Tip {
                    let Some(t) = to else { return Vec::new() };
                    let line = lines.iter().find(|l| l.tier == t).map(|l| l.text.clone()).unwrap_or_default();
                    let to_ap = lines.iter().find(|l| l.tier == t).map(|l| l.ap).unwrap_or(ap);
                    let cost = match to_ap.cmp(&ap) {
                        std::cmp::Ordering::Less => format!("Cheaper: {to_ap} AP (now {ap})"),
                        std::cmp::Ordering::Greater => format!("Stronger: {to_ap} AP (now {ap})"),
                        std::cmp::Ordering::Equal => format!("Same cost: {ap} AP"),
                    };
                    vec![(format!("Rank {}", roman(t)), th().gold), (line, th().text), (cost, th().dim)]
                };
                let down = at.checked_sub(1).and_then(|k| ranks.get(k).copied());
                let up = ranks.get(at + 1).copied();
                ui.button_full(&format!("skills.rank.{g}.{i}.down"), Rect::new(r.x + 120, r.y + 1, 13, 13), "<", PAct::RankStep(class, i, -1), down.is_some(), false, BODY, step_tip(down));
                let mut num_tip = vec![(format!("{}: Rank {} of {}", fam_name(f), roman(rank), roman(top)), th().gold)];
                num_tip.extend(lines.iter().map(|l| (format!("{}: {}{}", roman(l.tier), l.text, if l.tier == rank { " (chosen)" } else { "" }), if l.unlocked { th().text } else { th().dim })));
                num_tip.push((if chosen.is_some() { "Stays at this rank when new ranks unlock; change it with < and >." } else { "Follows the top rank until you confirm; from then on it stays put." }.into(), th().dim));
                ui.p.text(r.x as f32 + 136.0, r.y as f32 + 3.0, roman(rank), BODY, if rank < top { th().gold } else { th().text });
                ui.push(format!("skills.rank.{g}.{i}"), "row", roman(rank), Rect::new(r.x + 134, r.y, 22, 15), true, false, None, num_tip);
                ui.button_full(&format!("skills.rank.{g}.{i}.up"), Rect::new(r.x + 157, r.y + 1, 13, 13), ">", PAct::RankStep(class, i, 1), up.is_some(), false, BODY, step_tip(up));
                ui.p.text(r.x as f32 + 176.0, r.y as f32 + 3.0, &format!("{ap} AP"), BODY, th().dim);
            }
        }
        // Right: the owned skills; the whole column takes slots dropped back (recorded under the rows).
        let list_area = Rect::new(310, 114, 294, 156);
        ui.p.text(310.0, 104.0, "Owned skills (drag onto a slot or click)", BODY + 1.0, th().info);
        ui.push("skills.list", "panel", "Owned skills", list_area, true, false, Some(PAct::SlotPress("skills.list".into())), tip("Owned skills", "Drop a slot here to take the skill out."));
        ui.drop_target("list");
        let owned: Vec<String> = u.owned_families(cat).into_iter().filter(|f| !cat.is_basic_family(f)).collect();
        // AUDIT-05 (OFFHAND1): the worn items' skills close the list, read-only: open while worn, no slot
        let worn: Vec<String> = u.gear_skills.clone();
        let total = owned.len() + worn.len();
        const ROWS: usize = 6;
        self.scroll = self.scroll.min(total.saturating_sub(ROWS));
        if self.scroll > 0 || total > ROWS {
            ui.p.text_right(604.0, 104.0, &format!("{}-{} of {}", self.scroll + 1, (self.scroll + ROWS).min(total), total), SMALL, th().dim);
        }
        for (k, id) in worn.iter().enumerate().map(|(j, id)| (owned.len() + j, id)).filter(|(k, _)| (self.scroll..self.scroll + ROWS).contains(k)) {
            let y = 118 + (k - self.scroll) as i32 * 22;
            let f = cat.family_of(id).to_string();
            let top = u.selectable_ranks(cat, &f).last().copied().unwrap_or(1);
            let row = row_of(&f, top).or_else(|| cat.tier_one(&f));
            let ap = row.map(|s| emberwake_battle::skill::ap_cost(s, Some(u))).unwrap_or(0);
            let desc = row.map(|s| emberwake_content::source::skill_description(&s.raw, stances)).unwrap_or_default();
            ui.button(&format!("skills.slot.worn.{id}"), Rect::new(310, y, 50, 16), "Worn", PAct::Slot(f.clone()), false);
            ui.p.text_fit(366.0, y as f32 + 1.0, &format!("{}  {ap} AP  from worn gear", fam_name(&f)), BODY, 238.0, th().gold);
            ui.p.text_fit(366.0, y as f32 + 10.0, &desc, SMALL, 238.0, th().dim);
            let card = vec![(fam_name(&f), th().gold), (format!("Skill from worn gear, {ap} AP"), th().info), (desc, th().text), ("Open while the item is worn: it takes no slot, and taking the item off removes it.".into(), th().dim)];
            ui.push(format!("skills.worn.{id}"), "row", fam_name(&f), Rect::new(366, y, 238, 20), true, false, None, card);
        }
        for (k, f) in owned.iter().skip(self.scroll).take(ROWS).enumerate() {
            let y = 118 + k as i32 * 22;
            let top = u.selectable_ranks(cat, f).last().copied().unwrap_or(0);
            let row = row_of(f, top);
            // the click path's rule (`SkillSlots::click_group`): no free slot in the family's group
            let slotted = draft.has(f);
            let full = !slotted && draft.click_group(&path, f).is_err();
            ui.button(&format!("skills.slot.{f}"), Rect::new(310, y, 50, 16), if slotted { "Slotted" } else if full { "Full" } else { "Slot" }, PAct::Slot(f.clone()), !slotted && !full);
            let grade: String = cat.family_rows(f).first().map(|s| { let mut c = s.grade.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }).unwrap_or_default();
            let desc = row.map(|s| emberwake_content::source::skill_description(&s.raw, stances)).unwrap_or_default();
            ui.p.text_fit(366.0, y as f32 + 1.0, &format!("{}{}  Rank {}", fam_name(f), tagged(&grade), roman(top)), BODY, 238.0, th().text);
            ui.p.text_fit(366.0, y as f32 + 10.0, &desc, SMALL, 238.0, th().dim);
            ui.push(format!("skills.family.{f}"), "row", fam_name(f), Rect::new(366, y, 238, 20), true, slotted, Some(PAct::Slot(f.clone())), tip(&fam_name(f), &desc));
            ui.draggable(format!("skill.{f}"));
        }
        // While a skill is dragged the pane says where it can go.
        if let Some(from) = ui.dragging().map(String::from) {
            let (mx, my) = ui.mouse;
            let target = ui.widgets.iter().rev().find(|x| x.drop.is_some() && x.rect.contains(mx, my)).and_then(|x| x.drop.clone());
            self.detail = match target.as_deref().and_then(|t| t.strip_prefix("slot.")).and_then(|t| t.split_once('.')) {
                Some((g, i)) if self.skills_after_drop(cx, &from, &format!("slot.{g}.{i}")).is_ok() => {
                    let list = if g == "class" { &self.class_slots } else { &self.extra_slots };
                    match list.get(i.parse::<usize>().unwrap_or(usize::MAX)) {
                        Some(old) if from.strip_prefix("skill.").is_some_and(|f| !self.class_slots.iter().chain(&self.extra_slots).any(|x| x == f)) => format!("Replaces {}.", fam_name(old)),
                        Some(old) => format!("Swaps with {}.", fam_name(old)),
                        None => "Drop to slot it here.".into(),
                    }
                }
                _ => "Drop on a class slot (class path skills) or an extra slot; drop on the list to take it out.".into(),
            };
        }
        ui.button("skills.reset", Rect::new(68, 312, 70, 18), "Reset", PAct::ResetSkills, true);
        ui.button("skills.default", Rect::new(144, 312, 70, 18), "Use default", PAct::UseDefault, !self.using_default);
        ui.button_tip("skills.clear", Rect::new(220, 312, 70, 18), "Clear all", PAct::ClearAll, !self.class_slots.is_empty() || !self.extra_slots.is_empty(), tip("Clear all", "Empties every class and extra slot in the draft (an empty loadout means the class default)."));
        ui.button("skills.confirm", Rect::new(498, 312, 70, 18), "Confirm", PAct::ConfirmSkills, self.has_draft(cx));
    }

    /// RULESET1 9 D6: the Skills tab under the deck rule. Left: three buckets (Actives, Passives, Keystone; filled by
    /// click or drag like today's slots, a right click takes one out) and the read-only Basics row. Right: the owned
    /// list or the order editor (one short list per intent of its actives and basics; drag to reorder, a click moves an
    /// entry one place up).
    fn draw_deck(&mut self, ui: &mut Ui<PAct>, cx: &mut Cx, m: &UnitState, t: &DeckTerms) {
        let data = cx.data.clone();
        let d = &*data;
        let cat = &d.cat;
        let rs = d.ruleset(&cx.gs().world_id);
        let built = progression::build_with(d, m, &cx.gs().world_id, false).map(|b| b.unit);
        let shown = t.shown(&self.deck);
        let intent_name = |i: &str| intent_label(d, i);
        let skill_of = |f: &str| deck_skill(d, built.as_ref(), t, &rs, f);
        let passive_of = |p: &str| passive_text(d, p);
        let name_of = |kind: &str, id: &str| if kind == "active" { skill_of(id).0 } else { passive_of(id).0 };
        let (level, key_level) = (m.level(d) as i32, progression::keystone_level(d, m));
        // Left: the buckets.
        let mut y = 104;
        for (kind, label, takes) in DECK_KINDS {
            let list = DeckTerms::list(&shown, kind);
            let cap = t.cap(kind);
            ui.p.text(64.0, y as f32, &format!("{label} {} / {cap}", list.len()), BODY + 1.0, th().info);
            if kind == "active" {
                ui.p.text(150.0, y as f32, if self.deck.is_empty() { "Automatic deck" } else { "Custom deck" }, BODY, th().dim);
            } else {
                // PR7-41 (PT-28): where this kind comes from, on the header
                // HITCALC1 (PR7-45): the keystone's header names where the slotted one comes from (class, deck or graft)
                let source = if kind == "keystone" { list.first().and_then(|k| progression::keystone_source(d, m, k)) } else { None };
                let hint = deck_source_hint(kind, level, key_level, source);
                ui.p.text_fit(150.0, y as f32, &hint, BODY, 150.0, th().dim);
                // XL-FIX2 (PR7-85, FB-455 c): a cut hint hovers to its full words
                if ui.p.fit(&hint, BODY, 150.0) != hint {
                    ui.push(format!("skills.{kind}.source"), "label", hint.clone(), Rect::new(150, y, 150, ui.p.line_h(BODY).ceil() as i32), true, false, None, vec![(hint, th().text)]);
                }
            }
            y += 11;
            for i in 0..cap {
                let r = Rect::new(64, y, 236, 13);
                let (id, key) = (format!("skills.{kind}.{i}"), format!("deck.{kind}.{i}"));
                match list.get(i) {
                    None => {
                        ui.p.panel(r, th().game("slot_empty", rgba(20, 28, 46, 120)), th().game("slot_empty_edge", rgba(58, 78, 116, 120)), 2.0);
                        ui.p.text(r.x as f32 + 4.0, r.y as f32 + 2.0, "Empty", BODY, th().dim);
                        let help = if kind == "keystone" && level < key_level {
                            format!("Holds one of the hero's {takes}. The class keystone opens at level {key_level} (the hero is level {level}); a Tier III graft or a mastery 3 masterwork can take the slot instead.")
                        } else if t.owned(kind).is_empty() && kind != "active" {
                            format!("Holds one of the hero's {takes}; none owned yet: they come from the hero's own deck, background, faction, disciplines and named items.")
                        } else {
                            format!("Holds one of the hero's {takes}: drag one here, or click it in the owned list.")
                        };
                        ui.push(id.clone(), "row", "Empty", r, true, false, Some(PAct::SlotPress(id)), tip(&format!("Empty {kind} slot"), &help));
                    }
                    Some(f) => {
                        ui.p.panel(r, th().game("slot_filled", rgba(26, 34, 54, 255)), th().edge, 2.0);
                        let card = if kind == "active" {
                            let (name, intent, ap, rank, desc) = skill_of(f);
                            ui.p.text_fit(r.x as f32 + 4.0, r.y as f32 + 2.0, &name, BODY, 140.0, th().text);
                            ui.p.text_fit(r.x as f32 + 148.0, r.y as f32 + 3.0, &format!("{intent} {}", roman(rank)), SMALL, 56.0, th().dim);
                            ui.p.text_right(r.x as f32 + 232.0, r.y as f32 + 2.0, &format!("{ap} AP"), BODY, th().dim);
                            vec![(name, th().gold), (format!("{intent} skill, Rank {}, {ap} AP", roman(rank)), th().info), (desc, th().text), ("Drag to another slot or back to the list. Right click takes it out.".into(), th().dim)]
                        } else {
                            let (name, desc) = passive_of(f);
                            ui.p.text_fit(r.x as f32 + 4.0, r.y as f32 + 2.0, &name, BODY, 228.0, th().text);
                            vec![(name, th().gold), (desc, th().text), ("Applies only while slotted. Drag to another slot or back to the list. Right click takes it out.".into(), th().dim)]
                        };
                        if ui.hover(r) {
                            ui.p.panel(r, rgba(0, 0, 0, 0), th().edge_hot, 2.0);
                        }
                        ui.push(id.clone(), "row", name_of(kind, f), r, true, false, Some(PAct::SlotPress(id)), card);
                        ui.draggable(key.clone());
                    }
                }
                ui.drop_target(key);
                y += 15;
            }
            y += 3;
        }
        // The basics: open to every unit, no slot, never removed (D1).
        ui.p.text(64.0, y as f32, "Basics", BODY + 1.0, th().info);
        ui.p.text(100.0, y as f32 + 1.0, "open to every unit, no slot", BODY, th().dim);
        for (k, f) in t.basics.iter().enumerate() {
            let r = Rect::new(64 + (k % 3) as i32 * 79, y + 11 + (k / 3) as i32 * 12, 76, 11);
            let (name, intent, ap, _, desc) = skill_of(f);
            ui.p.panel(r, th().game("slot_open", rgba(22, 30, 48, 255)), th().game("slot_open_edge", rgba(58, 78, 116, 200)), 2.0);
            ui.p.text_fit(r.x as f32 + 3.0, r.y as f32 + 2.0, &name, SMALL, 70.0, th().text);
            let line = if t.intent_of.get(f).is_some_and(|i| t.intents.contains(i)) { format!("{intent} basic, {ap} AP") } else { format!("Basic for any intent, {ap} AP") };
            ui.push(format!("skills.basic.{f}"), "row", name.clone(), r, true, false, None, vec![(name, th().gold), (line, th().info), (desc, th().text), ("Open to every unit: takes no slot and cannot be taken out.".into(), th().dim)]);
        }
        // Right: the owned list or the order editor.
        ui.tab("skills.view.owned", Rect::new(310, 100, 70, 14), "Owned", PAct::DeckView("owned"), self.deck_view == "owned");
        ui.tab("skills.view.order", Rect::new(384, 100, 100, 14), "Order by intent", PAct::DeckView("order"), self.deck_view == "order");
        if self.deck_view == "order" {
            let n = t.intents.len().max(1) as i32;
            let col_w = 294 / n;
            // INPUT1 FL3: the open follow-up list sits under its opener's entry across the pane; the places after that
            // row move down by its height (nothing is drawn below the pane's end, y 272)
            let open: Option<(String, String, usize)> = self.follow_open.clone().and_then(|op| t.intents.iter().find_map(|i| t.order(&shown, i).iter().position(|f| *f == op).map(|k| (op.clone(), i.clone(), k))));
            let (follow, adds) = open.as_ref().map(|(op, _, _)| (t.follow_list(&shown, op), t.follow_candidates(&shown, op))).unwrap_or_default();
            let lines = |n: usize| n.div_ceil(FOLLOW_PER) as i32;
            let ed_h = if open.is_some() { 16 + 15 * (lines(follow.len() + 1) + lines(adds.len())) + 2 } else { 0 };
            let after = open.as_ref().map(|o| o.2);
            let y_of = |k: usize| 132 + k as i32 * 15 + if after.is_some_and(|a| k > a) { ed_h } else { 0 };
            let mut bottom = 132;
            for (c, intent) in t.intents.iter().enumerate() {
                let x = 310 + c as i32 * col_w;
                let name = intent_name(intent);
                ui.p.text_fit(x as f32 + 2.0, 118.0, &name, BODY + 1.0, (col_w - 6) as f32, th().info);
                ui.push(format!("skills.order.{intent}"), "row", name.clone(), Rect::new(x, 116, col_w - 4, 15), true, false, None, tip(&name, &format!("In {name} the planner fills each round from the top of this list down (its actives and basics). Drag to reorder; a click moves a skill one place up.")));
                let list = t.order(&shown, intent);
                if list.is_empty() {
                    ui.p.text(x as f32 + 2.0, 134.0, "None", BODY, th().dim);
                }
                for (k, f) in list.iter().enumerate() {
                    let r = Rect::new(x, y_of(k), col_w - 4 - FOLLOW_TOGGLE - 1, 13);
                    if r.y + r.h > 272 {
                        break;
                    }
                    bottom = bottom.max(r.y + r.h);
                    let basic = t.basics.contains(f);
                    let set = !t.follow_list(&shown, f).is_empty();
                    let (fname, _, ap, _, desc) = skill_of(f);
                    ui.p.panel(r, if basic { th().game("slot_open", rgba(22, 30, 48, 255)) } else { th().game("slot_filled", rgba(26, 34, 54, 255)) }, th().edge, 2.0);
                    let mark = if set { 7 } else { 0 };
                    ui.p.text_fit(r.x as f32 + 3.0, r.y as f32 + 2.0, &format!("{}. {fname}", k + 1), BODY, (r.w - 6 - mark) as f32, if basic { th().info } else { th().text });
                    if set {
                        // FL3: an entry with a set follow-up list shows a small "+"
                        ui.p.text((r.x + r.w - 7) as f32, r.y as f32 + 2.0, "+", BODY, th().gold);
                    }
                    let card = vec![(fname.clone(), th().gold), (format!("{} {name}, {ap} AP: place {} of {}", if basic { "Basic," } else { "Active," }, k + 1, list.len()), th().info), (desc, th().text), ("Drag to reorder; a click moves it one place up.".into(), th().dim)];
                    ui.push(format!("skills.order.{intent}.{k}"), "row", fname.clone(), r, true, false, (k > 0).then(|| PAct::OrderUp(intent.clone(), k)), card);
                    ui.draggable(format!("order.{intent}.{k}"));
                    ui.drop_target(format!("order.{intent}.{k}"));
                    let is_open = after == Some(k) && open.as_ref().is_some_and(|o| o.0 == *f);
                    let line = if set { format!("After {fname} the planner tries its follow-up list first, then the {name} order.") } else { format!("After {fname} the planner fills from the {name} order; set a follow-up list to try other skills first.") };
                    ui.button_tip(&format!("skills.follow.{f}"), Rect::new(r.x + r.w + 1, r.y, FOLLOW_TOGGLE, 13), if is_open { "v" } else { ">" }, PAct::FollowOpen(f.clone()), true, tip("Follow-ups", &line));
                }
            }
            if let Some((op, intent, k)) = &open {
                let y0 = 132 + (*k as i32 + 1) * 15;
                let iname = intent_name(intent);
                let oname = skill_of(op).0;
                ui.p.panel(Rect::new(310, y0 - 1, 294, (ed_h - 1).min(273 - y0)), th().game("editor_pane", rgba(16, 22, 38, 255)), th().edge, 2.0);
                ui.p.text_fit(314.0, y0 as f32 + 2.0, &format!("After {oname}:"), BODY, 168.0, th().gold);
                ui.button_tip(&format!("skills.follow.clear.{op}"), Rect::new(490, y0, 112, 13), &format!("Use the {iname} order"), PAct::FollowClear(op.clone()), !follow.is_empty(), tip("Use the order", &format!("Empties this list: after {oname} the planner fills from the {iname} order.")));
                let y = y0 + 16;
                for j in 0..=follow.len() {
                    let r = Rect::new(312 + (j % FOLLOW_PER) as i32 * 58, y + (j / FOLLOW_PER) as i32 * 15, 56, 13);
                    if r.y + r.h > 272 {
                        break;
                    }
                    bottom = bottom.max(r.y + r.h);
                    match follow.get(j) {
                        Some(f) => {
                            let (fname, _, ap, _, desc) = skill_of(f);
                            ui.p.panel(r, th().game("slot_filled", rgba(26, 34, 54, 255)), th().edge, 2.0);
                            ui.p.text_fit(r.x as f32 + 3.0, r.y as f32 + 2.0, &format!("{}. {fname}", j + 1), BODY, (r.w - 6) as f32, th().text);
                            let card = vec![(fname.clone(), th().gold), (format!("Follow-up {} of {} after {oname}, {ap} AP", j + 1, follow.len()), th().info), (desc, th().text), ("Drag to reorder. Right click takes it out.".into(), th().dim)];
                            ui.push(format!("skills.follow.{op}.{j}"), "row", fname, r, true, false, None, card);
                            ui.draggable(format!("follow.{op}.{j}"));
                        }
                        None => {
                            ui.p.panel(r, th().game("slot_empty", rgba(20, 28, 46, 120)), th().game("slot_empty_edge", rgba(58, 78, 116, 120)), 2.0);
                            let label = if follow.is_empty() { "None set" } else { "Drop here" };
                            ui.p.text_fit(r.x as f32 + 3.0, r.y as f32 + 2.0, label, BODY, (r.w - 6) as f32, th().dim);
                            ui.push(format!("skills.follow.{op}.end"), "row", label, r, true, false, None, tip("Follow-ups", &format!("Drop one of the {iname} skills here to try it after {oname}; with no list the {iname} order fills.")));
                        }
                    }
                    ui.drop_target(format!("follow.{op}.{j}"));
                }
                let y = y + 15 * lines(follow.len() + 1);
                if !adds.is_empty() && y + 13 <= 272 {
                    ui.p.text(314.0, y as f32 + 2.0, "Add:", BODY, th().info);
                }
                for (j, f) in adds.iter().enumerate() {
                    let r = Rect::new(340 + (j % FOLLOW_PER) as i32 * 52, y + (j / FOLLOW_PER) as i32 * 15, 50, 13);
                    if r.y + r.h > 272 {
                        break;
                    }
                    bottom = bottom.max(r.y + r.h);
                    let (fname, _, ap, _, desc) = skill_of(f);
                    ui.p.panel(r, th().game("slot_open", rgba(22, 30, 48, 255)), th().game("slot_open_edge", rgba(58, 78, 116, 200)), 2.0);
                    ui.p.text_fit(r.x as f32 + 3.0, r.y as f32 + 2.0, &fname, BODY, (r.w - 6) as f32, th().info);
                    let card = vec![(fname.clone(), th().gold), (format!("{iname} skill, {ap} AP"), th().info), (desc, th().text), (format!("Click to try it after {oname} (at the end of the list), or drag it to a place."), th().dim)];
                    ui.push(format!("skills.follow.add.{op}.{f}"), "row", fname, r, true, false, Some(PAct::FollowAdd(op.clone(), f.clone())), card);
                    ui.draggable(format!("follow.add.{op}.{f}"));
                }
            }
            let auto_y = 254.max(bottom + 3);
            if auto_y + 15 <= 273 {
                ui.button_tip("skills.order.auto", Rect::new(310, auto_y, 70, 15), "Auto order", PAct::OrderAuto, !shown.order.is_empty(), tip("Auto order", "Every intent back to the automatic order: the deck's actives in slot order, then the basics."));
                ui.p.text(386.0, auto_y as f32 + 4.0, "Each round fills from the top.", SMALL, th().dim);
            }
        } else {
            let list_area = Rect::new(310, 114, 294, 158);
            ui.push("skills.list", "panel", "Owned", list_area, true, false, Some(PAct::SlotPress("skills.list".into())), tip("Owned", "Drop a slot here to take it out."));
            ui.drop_target("deck.list");
            let owned: Vec<(&'static str, String)> = DECK_KINDS.iter().flat_map(|k| t.owned(k.0).iter().map(move |id| (k.0, id.clone()))).collect();
            // U3.2-S4 (OFFHAND1): the worn items' skills close the list, read-only: open while worn, no slot
            let worn: Vec<String> = built.as_ref().map(|u| u.gear_skills.clone()).unwrap_or_default();
            let total = owned.len() + worn.len();
            const ROWS: usize = 7;
            self.scroll = self.scroll.min(total.saturating_sub(ROWS));
            if self.scroll > 0 || total > ROWS {
                ui.p.text_right(604.0, 103.0, &format!("{}-{} of {}", self.scroll + 1, (self.scroll + ROWS).min(total), total), SMALL, th().dim);
            }
            for (k, id) in worn.iter().enumerate().map(|(j, id)| (owned.len() + j, id)).filter(|(k, _)| (self.scroll..self.scroll + ROWS).contains(k)) {
                let y = 118 + (k - self.scroll) as i32 * 22;
                let (name, intent, ap, _, desc) = skill_of(cat.family_of(id));
                ui.button(&format!("skills.slot.worn.{id}"), Rect::new(310, y, 50, 16), "Worn", PAct::DeckView("owned"), false);
                // PR7-36 (ART-05): the skill's 32 px tile
                skill_tile(ui, cx, Rect::new(OWNED_TILE_X, y + 2, ROW_TILE, ROW_TILE), cat.family_of(id), "active");
                ui.p.text_fit(OWNED_TEXT_X as f32, y as f32 + 1.0, &format!("{name}{}  {ap} AP  from worn gear", tagged(&intent)), BODY, OWNED_TEXT_W as f32, th().gold);
                ui.p.text_fit(OWNED_TEXT_X as f32, y as f32 + 10.0, &desc, SMALL, OWNED_TEXT_W as f32, th().dim);
                let kind = if intent.is_empty() { "Skill".to_string() } else { format!("{intent} skill") };
                let card = vec![(name.clone(), th().gold), (format!("{kind} from worn gear, {ap} AP"), th().info), (desc, th().text), ("Open while the item is worn: it takes no slot, and taking the item off removes it.".into(), th().dim)];
                ui.push(format!("skills.worn.{id}"), "row", name, Rect::new(OWNED_TEXT_X, y, OWNED_TEXT_W, 20), true, false, None, card);
            }
            for (k, &(kind, ref id)) in owned.iter().skip(self.scroll).take(ROWS).enumerate() {
                let y = 118 + k as i32 * 22;
                let slotted = DeckTerms::list(&shown, kind).contains(id);
                let full = !slotted && DeckTerms::list(&shown, kind).len() >= t.cap(kind);
                ui.button(&format!("skills.slot.{kind}.{id}"), Rect::new(310, y, 50, 16), if slotted { "Slotted" } else if full { "Full" } else { "Slot" }, PAct::DeckSlot(kind, id.clone()), !slotted && !full);
                let (name, line, desc) = if kind == "active" {
                    let (name, intent, ap, rank, desc) = skill_of(id);
                    (name.clone(), format!("{name}{}  Rank {}  {ap} AP", tagged(&intent), roman(rank)), desc)
                } else {
                    let (name, desc) = passive_of(id);
                    (name.clone(), format!("{name}  [{}]", title_case(kind)), desc)
                };
                skill_tile(ui, cx, Rect::new(OWNED_TILE_X, y + 2, ROW_TILE, ROW_TILE), id, kind);
                ui.p.text_fit(OWNED_TEXT_X as f32, y as f32 + 1.0, &line, BODY, OWNED_TEXT_W as f32, th().text);
                ui.p.text_fit(OWNED_TEXT_X as f32, y as f32 + 10.0, &desc, SMALL, OWNED_TEXT_W as f32, th().dim);
                ui.push(format!("skills.owned.{kind}.{id}"), "row", name.clone(), Rect::new(OWNED_TEXT_X, y, OWNED_TEXT_W, 20), true, slotted, Some(PAct::DeckSlot(kind, id.clone())), tip(&name, &desc));
                ui.draggable(format!("deck.own.{kind}.{id}"));
            }
        }
        // While something is dragged the pane says where it can go.
        if let Some(from) = ui.dragging().map(String::from) {
            let (mx, my) = ui.mouse;
            let target = ui.widgets.iter().rev().find(|x| x.drop.is_some() && x.rect.contains(mx, my)).and_then(|x| x.drop.clone());
            self.detail = match target {
                Some(to) if t.after_drop(&self.deck, &from, &to).is_ok() => {
                    if let Some((_, j)) = DeckTerms::follow_key(&to) {
                        format!("Puts it at place {} of the follow-ups.", j + 1)
                    } else if let Some((intent, j)) = DeckTerms::order_key(&to) {
                        format!("Moves it to place {} in the {} order.", j + 1, intent_name(intent))
                    } else if to == "deck.list" {
                        "Drop to take it out.".into()
                    } else {
                        let (kind, j) = DeckTerms::slot_key(&to).unwrap_or(("active", 0));
                        let list = DeckTerms::list(&shown, kind);
                        let from_list = from.strip_prefix("deck.own.").and_then(|r| r.split_once('.')).is_some_and(|(k, id)| !DeckTerms::list(&shown, k).iter().any(|x| x == id));
                        match list.get(j) {
                            Some(old) if from_list => format!("Replaces {}.", name_of(kind, old)),
                            Some(old) => format!("Swaps with {}.", name_of(kind, old)),
                            None => "Drop to slot it here.".into(),
                        }
                    }
                }
                _ if from.starts_with("follow.") => "Drop on a place in the same follow-up list.".into(),
                _ => "Drop on a slot of its own kind, on the owned list to take it out, or on a place in the same intent's order.".into(),
            };
        }
        ui.button("skills.reset", Rect::new(68, 312, 70, 18), "Reset", PAct::ResetSkills, true);
        ui.button_tip("skills.default", Rect::new(144, 312, 70, 18), "Use default", PAct::UseDefault, !self.deck.is_empty(), tip("Use default", "The automatic deck: the first class path skills, no passives, the automatic order."));
        ui.button("skills.confirm", Rect::new(498, 312, 70, 18), "Confirm", PAct::ConfirmSkills, self.has_draft(cx));
    }

    /// GEARUI1: three columns like the Godot gear dojo: the hero's stats with this gear (and the change a hovered or
    /// dragged item would make), the equipped slots with the battle pouch under them, the party stash. Clicks and drag
    /// and drop both ways (stash to a slot or the pouch equips, a slot or pouch item to the stash takes it off).
    fn draw_gear(&mut self, ui: &mut Ui<PAct>, cx: &mut Cx, m: &UnitState) {
        self.load_gear(cx);
        let data = cx.data.clone();
        let d = &*data;
        let (work, stash) = self.gear.clone().unwrap();
        // AUDIT-04 (PR5-40): the draft as it would wield once confirmed (its weapon instances synced)
        let wields = wielding(d, cx.gs(), &work, &stash);
        let built = progression::build_with(d, &wields, &cx.gs().world_id, false);
        let head = BODY + 1.0;
        // Middle: the equipped slots, then the pouch.
        let (mx, mw) = (243, 185);
        ui.p.text(mx as f32 + 2.0, 102.0, "Equipped", head, th().info);
        for (i, slot) in LOADOUT_SLOTS.iter().enumerate() {
            let y = 116 + i as i32 * 15;
            let GearSlot { explicit, shown, label, badge, help } = gear_slot(d, &work, &wields, built.as_ref(), slot);
            let card = match &shown {
                Some(item) => item_tip(d, item, &help),
                None => tip(&label, &help),
            };
            // PR7-36 (ART-05): the slot's tile (the item's icon, an empty-slot glyph) at the row's left
            item_tile(ui, cx, Rect::new(mx, y, 14, 14), shown.as_deref());
            let id = format!("gear.slot.{slot}");
            let act = explicit.as_ref().map(|_| PAct::Unequip(slot.to_string())).unwrap_or_else(|| PAct::SlotPress(id.clone()));
            ui.row(&id, Rect::new(mx + 16, y, mw - 16, 14), &label, if explicit.is_some() { th().text } else { th().dim }, Some(act), false, card);
            if let Some((b, _)) = &badge {
                ui.p.text_right((mx + mw - 3) as f32, y as f32 + 2.0, b, SMALL, th().foe);
            }
            if explicit.is_some() {
                ui.draggable(format!("equip.{slot}"));
            }
            ui.drop_target(format!("slot.{slot}"));
        }
        ui.p.text(mx as f32 + 2.0, 210.0, "Battle pouch", head, th().info);
        if self.gear_stacks {
            self.draw_stacks(ui, d, &work, &stash, mx, mw);
        } else {
            for i in 0..POUCH_MAX {
                let y = 224 + i as i32 * 15;
                let item = work.pouch.get(i);
                let label = pouch_label(d, i, item.map(String::as_str));
                let card = match item {
                    Some(item) => item_tip(d, item, POUCH_ITEM_HELP),
                    None => tip(&label, POUCH_EMPTY_HELP),
                };
                item_tile(ui, cx, Rect::new(mx, y, 14, 14), item.map(String::as_str));
                let id = format!("gear.pouch.{i}");
                let act = item.map(|_| PAct::PouchRemove(i)).unwrap_or_else(|| PAct::SlotPress(id.clone()));
                ui.row(&id, Rect::new(mx + 16, y, mw - 16, 14), &label, if item.is_some() { th().text } else { th().dim }, Some(act), false, card);
                if item.is_some() {
                    ui.draggable(format!("pouch.{i}"));
                }
                ui.drop_target(format!("pouch.{i}"));
            }
        }
        // Right: the party stash (the whole column takes items dropped back).
        let (sx, sw) = (436, 179);
        ui.p.text(sx as f32 + 2.0, 102.0, "Party stash", head, th().info);
        let area = Rect::new(sx, 114, sw, 156);
        ui.p.panel(area, th().game("party_area", rgba(20, 28, 46, 160)), th().edge, 2.0);
        ui.push("gear.stash", "panel", "Party stash", area, true, false, Some(PAct::SlotPress("gear.stash".into())), tip("Party stash", "Drop a worn or pouch item here to take it off."));
        ui.drop_target("stash");
        let ids = stash_ids(d, &stash);
        let ids: Vec<&String> = ids.iter().collect();
        const ROWS: usize = 10;
        self.gear_scroll = self.gear_scroll.min(ids.len().saturating_sub(ROWS));
        if ids.is_empty() {
            ui.p.text(sx as f32 + 4.0, 118.0, "Empty", head, th().dim);
        }
        for (row, id) in ids.iter().skip(self.gear_scroll).take(ROWS).enumerate() {
            let def = &d.cat.items[*id];
            let StashRow { act, badge, help } = stash_row(d, cx.gs(), built.as_ref(), Some(&work), id);
            let movable = act.as_ref().is_some_and(|a| !matches!(a, PAct::ReadBook(_)));
            let y = 116 + row as i32 * 15;
            ui.row(&format!("gear.stash.{id}"), Rect::new(sx + 2, y, sw - 4, 14), &format!("{} x{}", def.name, stash[*id]), th().text, act, false, item_tip(d, id, &help));
            if let Some((b, _)) = &badge {
                ui.p.text_right((sx + sw - 5) as f32, y as f32 + 2.0, b, SMALL, th().foe);
            }
            if movable {
                ui.draggable(format!("stash.{id}"));
            }
        }
        if ids.len() > ROWS {
            let shown = format!("{}-{} of {} (wheel)", self.gear_scroll + 1, (self.gear_scroll + ROWS).min(ids.len()), ids.len());
            ui.p.text_right((sx + sw - 4) as f32, 262.0, &shown, SMALL, th().dim);
        }
        // Left: the stats with this gear, and the change of the dragged item over a target, else of the hovered item.
        let ruleset = party_ruleset(cx);
        let preview = self.gear_preview(ui, d, cx.gs(), &work, &stash);
        let now = sheet(d, &cx.gs().world_id, &ruleset, &wields);
        let then = preview.as_ref().map(|p| sheet(d, &cx.gs().world_id, &ruleset, p));
        // GEAR-REWORK1 (PR5-51a pass 2, `docs/sessions/U3_GEAR_REWORK.md` 4): the Off-Hand button as the draft (or the
        // hovered or dragged change) would fight with it: the kit's `Unit::off_hand_button`, greyed with its reason;
        // hidden for an off hand without an action
        // (a chip after the off-hand slot's label)
        let fights = preview.as_ref().and_then(|p| progression::build_with(d, p, &cx.gs().world_id, false)).or(built);
        let slot_row = ui.widgets.iter().find(|w| w.id == "gear.slot.off_hand").map(|w| (w.rect, w.text.clone()));
        if let (Some(b), Some((rr, text))) = (fights.as_ref().and_then(|b| b.unit.off_hand_button(&d.cat)), slot_row) {
            let (label, card) = off_hand_preview(&b);
            let x = rr.x + 4 + ui.p.text_w(&text, BODY).ceil() as i32 + OFF_HAND_CHIP_GAP;
            let w = (ui.p.text_w(&b.name, SMALL).ceil() as i32 + 8).min(rr.x + rr.w - 2 - x);
            if w > OFF_HAND_CHIP_MIN {
                let r = Rect::new(x, rr.y + 1, w, rr.h - 2);
                let live = b.problem.is_none();
                ui.p.panel(r, th().card, if live { th().gold } else { th().edge }, 1.0);
                ui.p.text_fit(r.x as f32 + 4.0, r.y as f32 + (r.h as f32 - ui.p.line_h(SMALL)) / 2.0, &b.name, SMALL, (w - 8) as f32, if live { th().gold } else { th().dim });
                let hover = ui.hover(r);
                ui.push("gear.offhand", "button", label, r, live, hover, None, card);
            }
        }
        let (lx, lw) = (25, 210);
        ui.p.text(lx as f32 + 3.0, 102.0, &format!("{}  Lv {}", d.class_name(&cx.gs().world_id, &work.class_id(d)), work.level(d)), head, th().info);
        // DERIVE1 4.4: catalog rows past the built-in ones close the 12 px step up (the last row starts at 260 at most).
        // XL-FIX2 (PR7-85, FB-455 b): the rows grow with the text size (a line and a unit); the derived rows start under
        // the grown core rows and take two columns, like the core rows, when one has no room for the grown step
        let need = ui.p.line_h(BODY) + 1.0;
        let core_step = 12f32.max(need.ceil()) as i32;
        let top = 117 + STATS.len().div_ceil(2) as i32 * core_step + 5;
        let extra = now.len().saturating_sub(STATS.len());
        let (ncols, per, step) = stat_rows_fit(extra, 12.0, (260 - top) as f32, need);
        // two columns: the value leaves room for a change after it, and a label too long for the rest is cut (its row
        // hovers to it)
        let delta_room = if ncols == 2 { ui.p.text_w("+99", BODY).ceil() as i32 + 3 } else { 26 };
        for (i, r) in now.iter().enumerate() {
            let core = i < STATS.len();
            let k = i.saturating_sub(STATS.len());
            let (x, y, w) = if core {
                (lx + 3 + (i as i32 % 2) * 104, 117 + (i as i32 / 2) * core_step, 100)
            } else if ncols == 2 {
                (lx + 3 + (k / per) as i32 * 104, top + ((k % per) as f32 * step) as i32, 100)
            } else {
                (lx + 3, top + (k as f32 * step) as i32, lw - 6)
            };
            let right = (x + w - if core { 26 } else { delta_room }) as f32;
            if !core && ncols == 2 {
                let room = right - x as f32 - ui.p.text_w(&r.shown, BODY) - 4.0;
                ui.p.text_fit(x as f32, y as f32, &r.label, BODY, room, th().dim);
            } else {
                ui.p.text(x as f32, y as f32, &r.label, BODY, th().dim);
            }
            ui.p.text_right(right, y as f32, &r.shown, BODY, th().text);
            let delta = then.as_ref().and_then(|t| t.get(i)).map(|t| t.value - r.value).unwrap_or(0);
            if delta != 0 {
                ui.p.text(right + 3.0, y as f32, &format!("{delta:+}"), BODY, if delta > 0 { th().good } else { th().foe });
            }
            ui.push(format!("gear.stat.{}", r.label), "row", format!("{} {}", r.label, r.shown), Rect::new(x - 2, y - 1, w, if core { core_step } else { step.min(core_step as f32) as i32 }), true, false, None, tip(&r.label, &r.desc));
        }
        let dirty = &work != m || stash != cx.gs().party.stash;
        ui.button("gear.reset", Rect::new(68, 312, 70, 18), "Reset", PAct::ResetGear, dirty);
        ui.button("gear.confirm", Rect::new(498, 312, 70, 18), "Confirm", PAct::ConfirmGear, dirty);
    }
}

impl Character {
    /// INTENT2-U ("Stacks & Auto-Fill", `pouch_stacks`): the battle pouch as up to POUCH_MAX stack slots. Each slot: the
    /// item's name (a click or a drag to the stash empties it; a drag onto another slot moves it), its pips (visual only,
    /// no counter: `pouch_pips`), and lower / raise buttons for its packed count (`1..min(5, max_stack)`). The numbers
    /// are on the hover card.
    fn draw_stacks(&self, ui: &mut Ui<PAct>, d: &Data, work: &UnitState, stash: &Stash, mx: i32, mw: i32) {
        const PIP: i32 = 7;
        const BTN: i32 = 11;
        let slots = work.pouch_slots();
        for i in 0..POUCH_MAX {
            let y = 224 + i as i32 * 15;
            let item = slots.get(i);
            let pips_w = 5 * PIP;
            let name_w = mw - 2 * (BTN + 2) - pips_w - 2;
            let label = pouch_label(d, i, item.map(String::as_str));
            let card = match item {
                Some(item) => item_tip(d, item, &stack_help(work, stash, item)),
                None => tip(&label, STACK_EMPTY_HELP),
            };
            let id = format!("gear.pouch.{i}");
            let act = item.map(|_| PAct::PouchRemove(i)).unwrap_or_else(|| PAct::SlotPress(id.clone()));
            ui.row(&id, Rect::new(mx, y, name_w, 14), &label, if item.is_some() { th().text } else { th().dim }, Some(act), false, card.clone());
            if item.is_some() {
                ui.draggable(format!("pouch.{i}"));
            }
            ui.drop_target(format!("pouch.{i}"));
            let Some(item) = item else { continue };
            let (cur, packed, limit) = (work.pouch_count(item), work.packed(item), stack_limit(d, item));
            let pips = pouch_pips(cur, packed, limit);
            let px = mx + name_w + 2 + (5 - pips.len() as i32) * PIP;
            for (k, pip) in pips.iter().enumerate() {
                let (cx, cy) = ((px + k as i32 * PIP) as f32 + PIP as f32 / 2.0, y as f32 + 7.0);
                match pip {
                    Pip::Filled => ui.p.ellipse(cx, cy, 2.6, 2.6, th().gold),
                    Pip::Hollow => ui.p.ellipse_ring(cx, cy, 2.5, 2.5, th().gold),
                    Pip::Dim => ui.p.ellipse_ring(cx, cy, 2.5, 2.5, { let c = th().dim; [c[0], c[1], c[2], 110] }),
                }
            }
            // the pips' state for the agent link and the tests (filled / packed / limit; nothing drawn)
            ui.push(format!("gear.pouch.{i}.pips"), "pips", format!("{cur}/{packed}/{limit}"), Rect::new(mx + name_w + 2, y, pips_w, 14), true, false, None, card);
            let bx = mx + mw - 2 * BTN - 2;
            ui.button_full(&format!("gear.pouch.{i}.less"), Rect::new(bx, y + 1, BTN, 12), "-", PAct::PouchPack(item.clone(), packed - 1), packed > 1, false, SMALL, tip("Pack fewer", "Packs one copy less (a copy above the new count goes back to the stash now)."));
            ui.button_full(&format!("gear.pouch.{i}.more"), Rect::new(bx + BTN + 2, y + 1, BTN, 12), "+", PAct::PouchPack(item.clone(), packed + 1), packed < limit, false, SMALL, tip("Pack more", "Packs one copy more: auto-fill brings it from the stash when a fight starts or ends."));
        }
        // PR7-41 (PT-30): the pips explained under the slots: a filled pip is a copy in the pouch, a hollow one a copy
        // still to come from the stash (the stash keeps it until a fight starts)
        if !slots.is_empty() {
            let y = 224 + POUCH_MAX as i32 * 15 + 1;
            let (cy, r) = (y as f32 + 5.0, 2.5);
            ui.p.ellipse(mx as f32 + 5.0, cy, r, r, th().gold);
            let x = ui.p.text(mx as f32 + 10.0, y as f32, "in pouch", SMALL, th().dim) + 6.0;
            ui.p.ellipse_ring(x + 3.0, cy, r, r, th().gold);
            ui.p.text_fit(x + 8.0, y as f32, "from the stash at the next fight", SMALL, (mx + mw) as f32 - x - 10.0, th().dim);
            let legend = "Filled pip: a copy in the pouch. Hollow pip: a packed copy still in the stash; auto-fill moves it into the pouch when a fight starts, so the stash count changes then.";
            ui.push("gear.pouch.legend", "label", legend, Rect::new(mx, y, mw, 11), true, false, None, tip("Pouch pips", legend));
        }
    }

    /// The draft a hovered or dragged item would make (UIR-3B stat change): a drag over a target it can drop on, else
    /// a hovered stash item worn in its first slot, else a hovered worn item taken off; None otherwise. AUDIT-04
    /// (PR5-40): as it would wield (`wielding`: the party's stashed weapon instances follow the move).
    fn gear_preview(&self, ui: &Ui<PAct>, d: &Data, gs: &GameState, work: &UnitState, stash: &Stash) -> Option<UnitState> {
        let (mut w, mut st) = (work.clone(), stash.clone());
        let mouse = ui.mouse;
        if let Some(from) = ui.dragging() {
            let to = ui.widgets.iter().rev().find(|x| x.drop.is_some() && x.rect.contains(mouse.0, mouse.1))?.drop.clone()?;
            return drop_move(d, &self.gear_world, &mut w, &mut st, from, &to, self.gear_stacks).ok().map(|_| wielding(d, gs, &w, &st));
        }
        let hovered = ui.widgets.iter().rev().find(|x| x.action.is_some() && ui.hover(x.rect))?;
        let ok = if let Some(item) = hovered.id.strip_prefix("gear.stash.") {
            d.cat.items.get(item).is_some_and(|i| i.is_equipment()) && equip(d, &self.gear_world, &mut w, &mut st, item, None).is_ok()
        } else if let Some(slot) = hovered.id.strip_prefix("gear.slot.") {
            take_off(d, &self.gear_world, &mut w, &mut st, slot).is_ok()
        } else {
            false
        };
        ok.then(|| wielding(d, gs, &w, &st))
    }
}

/// GEAR-REWORK1 (PR5-51a pass 2): the gap between the off-hand slot's label and its Off-Hand chip, and the narrowest
/// chip drawn (a narrower one would hold no text).
const OFF_HAND_CHIP_GAP: i32 = 6;

/// PR7-36 (ART-05): the Owned list's skill tile (32 px at 1280 x 720) and the text right of it.
const ROW_TILE: i32 = 16;
const OWNED_TILE_X: i32 = 363;
const OWNED_TEXT_X: i32 = OWNED_TILE_X + ROW_TILE + 3;
const OWNED_TEXT_W: i32 = 604 - OWNED_TEXT_X;

/// PR7-36 (ART-05): skill `id`'s I2 tile in `r` (its family's icon, else its kind's; a passive or keystone shows its
/// kind's first letter on the empty tile).
fn skill_tile(ui: &mut Ui<PAct>, cx: &mut Cx, r: Rect, id: &str, kind: &str) {
    let px = ui.icon_px(r);
    let chain = if kind == "active" { crate::tokens::skill_icons(&cx.data, id) } else { vec![format!("skills/kinds/{kind}.png")] };
    let img = cx.art.first(&chain, px, px).cloned();
    let glyph = if kind == "active" { "" } else { &kind[..1] };
    aegis_ui::panes::icon_tile(ui, r, img.as_ref(), &glyph.to_uppercase());
}

/// PR7-36 (ART-05): an item's I2 tile in `r`, or the empty-slot glyph for no item.
fn item_tile(ui: &mut Ui<PAct>, cx: &mut Cx, r: Rect, item: Option<&str>) {
    let px = ui.icon_px(r);
    let img = item.and_then(|i| cx.art.first(&crate::tokens::item_icons(&cx.data, i), px, px).cloned());
    aegis_ui::panes::icon_tile(ui, r, img.as_ref(), if item.is_none() { "-" } else { "" });
}
const OFF_HAND_CHIP_MIN: i32 = 12;

/// GEAR-REWORK1 (PR5-51a pass 2, `docs/sessions/U3_GEAR_REWORK.md` 4): the Gear tab's Off-Hand chip text and card for
/// button `b`: the action's name (with the kit's reason when the hero cannot use it) and what it does.
fn off_hand_preview(b: &emberwake_rules::unit::OffHandButton) -> (String, aegis_ui::ui::Tip) {
    use emberwake_rules::gear::OffHandUse;
    let what = match &b.used {
        OffHandUse::Jab { reach } => format!("A quick off-hand jab with {}, reach 1-{reach}.", b.item),
        OffHandUse::Skill { reload: true, .. } => format!("{}: refills the ammo (only at 0); each ranged shot spends ammo to hit harder while it lasts.", b.item),
        OffHandUse::Skill { .. } => format!("{}'s off-hand skill.", b.item),
    };
    let label = match &b.problem {
        Some(p) => format!("Off-Hand: {} ({p})", b.name),
        None => format!("Off-Hand: {}", b.name),
    };
    let mut card = tip(&format!("Off-Hand: {}", b.name), &format!("{what} In battle the skill menu's Off-Hand button picks it."));
    if let Some(p) = &b.problem {
        card.push((p.clone(), th().foe));
    }
    (label, card)
}

/// A deck as the agent link reads it (every key, empty ones too).
/// INPUT1 FL3: places a line in the follow-up editor, and the width of an order entry's follow-up toggle.
/// (name, intent, AP, rank, description) of family `f` under the deck rule at the rank the member uses now (its top
/// unlocked; `built` the member's battle unit), for the Skills tab and its view (`character_view`).
pub(crate) fn deck_skill(d: &Data, built: Option<&Unit>, t: &DeckTerms, rs: &emberwake_rules::ruleset::Ruleset, f: &str) -> (String, String, i32, i32, String) {
    let cat = &d.cat;
    let top = built.and_then(|u| u.selectable_ranks(cat, f).last().copied()).unwrap_or(0);
    let row = cat.family_rows(f).into_iter().find(|s| s.tier == top).or_else(|| cat.tier_one(f));
    let name = cat.tier_one(f).map(|s| s.name.clone()).unwrap_or_else(|| f.to_string());
    // PR7-37 (PT-06): a worn item's skill (in none of the deck's lists) shows its own intent
    let intent = intent_label(d, &t.intent_for(cat, f));
    match row {
        Some(s) => (name, intent, emberwake_battle::skill::ap_cost_by(s, built, rs), top, emberwake_content::source::skill_description(&s.raw, rs.stances())),
        None => (name, intent, 0, top, String::new()),
    }
}

/// An intent id as the screen names it.
pub(crate) fn intent_label(d: &Data, i: &str) -> String {
    emberwake_battle::round_intent::RoundIntent::parse(i).map(|x| x.label(&d.cat)).unwrap_or_else(|| title_case(i))
}

/// A passive's (name, description).
pub(crate) fn passive_text(d: &Data, p: &str) -> (String, String) {
    (s_or(d.entry("passives", p), "name", p), json::s(d.entry("passives", p), "description"))
}

const FOLLOW_PER: usize = 5;
const FOLLOW_TOGGLE: i32 = 11;

/// PR7-41 (PT-28): the dim line on a Passives or Keystone bucket's header: where that kind comes from, and for the
/// keystone the level it opens at (`progression::keystone_level`) for a hero at `level`. HITCALC1 (PR7-45, FB-338): the
/// keystone line names the slotted keystone's `source` ("Deck keystone, from level 6", "Graft keystone"); an empty slot
/// names the class keystone it will hold.
pub(crate) fn deck_source_hint(kind: &str, level: i32, key_level: i32, source: Option<progression::KeystoneSource>) -> String {
    use progression::KeystoneSource;
    match (kind, source) {
        ("keystone", Some(KeystoneSource::Graft)) => "Graft keystone".into(),
        ("keystone", _) if level < key_level => format!("Opens at level {key_level}"),
        ("keystone", Some(s)) => format!("{} keystone, from level {key_level}", s.label()),
        ("keystone", None) => format!("Class keystone, from level {key_level}"),
        _ => "From the hero's deck and background".into(),
    }
}

pub(crate) fn deck_json(d: &Deck) -> Value {
    let lists = |m: &IndexMap<String, Vec<String>>| Value::Object(m.iter().map(|(k, v)| (k.clone(), json!(v))).collect());
    // PR5-26 (audit B4): the actives marked marrow too
    json!({"active": d.active, "passive": d.passive, "keystone": d.keystone, "order": lists(&d.order), "follow_ups": lists(&d.follow_ups), "channeled": d.channeled})
}

/// AUDIT-04 (PR5-40): gear draft `work` (with draft stash `stash`) as it would wield once confirmed: while weapon
/// instances are active (`weapons::active`), the kit's `weapons::sync_party` over the draft member, the draft stash and
/// the party's stashed instances (`stash_weapons`), so a stashed masterwork moved into the main hand wields its
/// instance (its technique opens in the sheet and the preview); the draft itself otherwise.
pub(crate) fn wielding(d: &Data, gs: &GameState, work: &UnitState, stash: &Stash) -> UnitState {
    if !weapons::active(d, gs) {
        return work.clone();
    }
    let mut party = PartyState { members: vec![work.clone()], stash: stash.clone(), stash_weapons: gs.party.stash_weapons.clone(), ..PartyState::default() };
    weapons::sync_party(d, &mut party);
    party.members.swap_remove(0)
}

/// ENGINE-23: the Gear tab's equipped slot as drawn and as the loadout view shows it: the item worn by choice
/// (`explicit`), the item shown (that, else the class default the built unit wears), the row's label, the wield
/// penalty badge (short, note) and the hover card's help line.
pub(crate) struct GearSlot {
    pub explicit: Option<String>,
    pub shown: Option<String>,
    pub label: String,
    pub badge: Option<(String, String)>,
    pub help: String,
}

pub(crate) fn gear_slot(d: &Data, work: &UnitState, wields: &UnitState, built: Option<&progression::Built>, slot: &str) -> GearSlot {
    // PR5-26 (audit B2): a slot left empty (`NO_ITEM`) shows empty, as no item
    let explicit = work.equipment.get(slot).cloned().filter(|i| i != NO_ITEM);
    let shown = explicit.clone().or_else(|| {
        let s = emberwake_rules::gear::Slot::parse(slot)?;
        built.and_then(|b| b.unit.inventory.get(s).map(|e| e.item.id.clone()))
    });
    let name = shown.as_ref().map(|i| d.item_name(i)).unwrap_or_else(|| "empty".into());
    // AUDIT-04 (PR5-40): a wielded weapon instance shows its durability, and MW when masterwork
    let label = format!("{}: {name}{}", title_case(slot), instance_note(d, wields, slot));
    // U3.2-S3 (FB-34): the worn item's wield penalty, as the built unit fights with it
    let badge = shown.as_ref().and_then(|i| d.cat.items.get(i)).and_then(|def| wield_badge(built.map(|b| &b.unit), def));
    let note = badge.as_ref().map(|(_, n)| format!(" {n}")).unwrap_or_default();
    let help = match (&explicit, &shown) {
        (Some(_), _) => format!("Click or drag it to the stash to take it off (the class default comes back); drag it onto another slot it fits to move it.{note}"),
        (None, Some(_)) => format!("Class default gear: drag an item from the stash onto this slot to replace it.{note}"),
        (None, None) => "Empty: drag an item from the stash onto this slot.".into(),
    };
    GearSlot { explicit, shown, label, badge, help }
}

/// The classic battle pouch's help lines: a filled slot's and an empty one's.
pub(crate) const POUCH_ITEM_HELP: &str = "Click or drag it to the stash to take it out; drag it onto another pouch slot to reorder.";
pub(crate) const POUCH_EMPTY_HELP: &str = "Drag a consumable from the stash here; the hero can use it in battle.";

/// Pouch slot `i`'s label ("1. Name", "1. Empty").
pub(crate) fn pouch_label(d: &Data, i: usize, item: Option<&str>) -> String {
    match item {
        Some(item) => format!("{}. {}", i + 1, d.item_name(item)),
        None => format!("{}. Empty", i + 1),
    }
}

/// INTENT2-U: a stack slot's help line (in the pouch, packed, in the stash, how auto-fill tops it up) and an empty
/// stack slot's.
pub(crate) fn stack_help(work: &UnitState, stash: &Stash, item: &str) -> String {
    let (cur, packed, left) = (work.pouch_count(item), work.packed(item), stash.get(item).copied().unwrap_or(0));
    let short = if cur < packed { " Hollow pips: copies still to come from the stash." } else { "" };
    format!("In the pouch: {cur}; packs {packed} (stash {left}). Auto-fill tops it up to {packed} from the stash when a fight starts while this hero is active, and after each fight this hero comes home from.{short} Click or drag it to the stash to empty the slot; drag it onto another slot to move it; - and + set how many it packs.")
}
pub(crate) const STACK_EMPTY_HELP: &str = "Drag a consumable from the stash here (or click it in the stash): the slot packs as many as its stack holds.";

/// The party stash's catalog items, by name.
pub(crate) fn stash_ids(d: &Data, stash: &Stash) -> Vec<String> {
    let mut ids: Vec<String> = stash.keys().filter(|id| d.cat.items.contains_key(*id)).cloned().collect();
    ids.sort_by_key(|id| d.item_name(id));
    ids
}

/// PR7-76 (PT-60): the stash badge of gear the hero cannot wear.
pub(crate) const CANT_WEAR: &str = "can't wear";

/// ENGINE-23: a stash row's click (wear, pouch, read; None for an item that is none of these), its wield penalty
/// badge and its hover card's help line.
pub(crate) struct StashRow {
    pub act: Option<PAct>,
    pub badge: Option<(String, String)>,
    pub help: String,
}

/// PR7-76 (PT-60): `work` is the hero the stash is shown for; gear the strict gear rule refuses them (`wear_refusal`)
/// is marked "can't wear" and its card says why in words.
pub(crate) fn stash_row(d: &Data, gs: &GameState, built: Option<&progression::Built>, work: Option<&UnitState>, id: &str) -> StashRow {
    let def = &d.cat.items[id];
    let (act, help) = if def.is_equipment() {
        (Some(PAct::Equip(id.to_string())), "Click to wear it, or drag it onto a slot.")
    } else if def.item_type == "CONSUMABLE" {
        (Some(PAct::PouchAdd(id.to_string())), "Click to put one in the battle pouch, or drag it onto a pouch slot.")
    } else if def.item_type == emberwake_data::MASTERY_BOOK {
        // PK2-FOLLOWUP (FB-214 (f)): a mastery book is read, not worn (a click, no drag)
        (Some(PAct::ReadBook(id.to_string())), "Click to read it: this hero gains its weapon family's mastery (proficiency 2 or more, not yet mastery 3).")
    } else {
        (None, "Not wearable.")
    };
    // U3.2-S3 (FB-34): every item shows (training is no gate); one the hero would wear under a wield penalty carries
    // the badge, and its card says why
    let refused = work.filter(|_| def.is_equipment()).and_then(|w| w.wear_refusal(d, def));
    let badge = match refused {
        Some(why) => Some((CANT_WEAR.to_string(), why)),
        None => wield_badge(built.map(|b| &b.unit), def),
    };
    let help = match &badge {
        Some((_, n)) => format!("{help} {n}"),
        None => help.to_string(),
    };
    // PR7-41 (PT-30): what a kept item is for (recipes, story)
    let note = crate::shop::item_use_note(d, gs, id);
    let help = if note.is_empty() { help } else { format!("{help} {note}") };
    StashRow { act, badge, help }
}

/// AUDIT-04 (PR5-40): " (durability/full)" of the weapon instance `m` wields in `slot`, with " MW" for a masterwork;
/// "" when no instance is wielded there.
fn instance_note(d: &Data, m: &UnitState, slot: &str) -> String {
    weapons::wielded(m, slot).map_or_else(String::new, |w| format!(" ({}/{}{})", w.durability, weapons::full(d, &w.item), if w.masterwork { " MW" } else { "" }))
}

/// AUDIT-04 (PR5-40): the top of the Stats tab's PK2 line (`pk2_rows`), under the stat table and over the passives.
const PK2_Y: i32 = 246;

/// AUDIT-04 (PR5-40): the member's PK2 numbers, read only, for the Stats tab's PK2 line, only those it has: its weapon
/// mastery per family (level and XP), the techniques and the mastery keystone open now (as the built unit holds them),
/// and each wielded weapon instance's durability (MW = masterwork).
pub(crate) fn pk2_rows(d: &Data, world: &str, m: &UnitState) -> Vec<(DRow, String)> {
    let row = |label: &str, shown: String, desc: &str, short: String| (DRow { label: label.into(), value: 0, shown, desc: desc.into() }, short);
    let skill = |id: &str| d.cat.skill(id).map_or_else(|| id.to_string(), |s| s.name.clone());
    let top = emberwake_data::mastery::MASTERY_MAX;
    let mut out = Vec::new();
    let family = |f: &str| s_or(d.entry("item_families", f), "name", f);
    let mastered: Vec<(&String, &i64)> = m.mastery_xp.iter().filter(|(_, xp)| **xp > 0).collect();
    if !mastered.is_empty() {
        let full: Vec<String> = mastered.iter().map(|(f, xp)| format!("{} {} ({xp} XP)", family(f), emberwake_data::mastery::level_of(**xp))).collect();
        let short: Vec<String> = mastered.iter().map(|(f, xp)| format!("{} {}", family(f), emberwake_data::mastery::level_of(**xp))).collect();
        out.push(row("Mastery", full.join(", "), &format!("Weapon mastery by family: its level (1-{top}) and XP, gained by using the family's weapons and by reading its books."), short.join(", ")));
    }
    if let Some(b) = progression::build_with(d, m, world, false) {
        let open: Vec<String> = b.unit.techniques.iter().map(|t| skill(&t.skill)).collect();
        if !open.is_empty() {
            let n = open.len();
            out.push(row("Techniques", open.join(", "), "The techniques open now: the main-hand family's at its mastery level, then a masterwork weapon's own. Standard rounds only.", format!("{n} tech")));
        }
        if !b.unit.mastery_keystone.is_empty() {
            out.push(row("Keystone", skill(&b.unit.mastery_keystone), &format!("The wielded family's keystone (mastery {top} and its forge rite). Standard rounds only."), "key".into()));
        }
    }
    let wielded: Vec<(&String, &weapons::Weapon)> = m.weapons.keys().filter_map(|slot| weapons::wielded(m, slot).map(|w| (slot, w))).collect();
    if !wielded.is_empty() {
        let full: Vec<String> = wielded.iter().map(|(slot, w)| format!("{}{}", d.item_name(&w.item), instance_note(d, m, slot))).collect();
        let short: Vec<String> = wielded.iter().map(|(slot, _)| instance_note(d, m, slot).trim().trim_matches(|c| c == '(' || c == ')').to_string()).collect();
        out.push(row("Weapons", full.join(", "), "The wielded weapons' durability (worn down in battle, restored by repair); MW: a masterwork.", short.join(", ")));
    }
    out
}

/// The Gear tab's stat list: the core stats with gear, then the derived rows (`derived`), as `m` fights in `world`.
pub(crate) fn sheet(d: &Data, world: &str, ruleset: &str, m: &UnitState) -> Vec<DRow> {
    let Some(b) = progression::build_with(d, m, world, false) else { return Vec::new() };
    let mut out: Vec<DRow> = STATS.iter().map(|st| DRow::plain(st, b.unit.stats.stat(st, None) as i64, stat_desc(st))).collect();
    out.extend(derived_of(&d.cat, ruleset, &b.unit));
    out
}

/// An item's hover card: its name, then its description (tokens filled), its numbers and what a click or drag does.
/// U3.2-S3 (FB-34, mock): the wield penalty `unit` wears `item` under (the rules' reading, `Equipment::wield_penalty`:
/// the stat-deficit ramp and proficiency 0, stacking) as a badge (the power and armour factor, "x0.75") and a card
/// sentence; None for an item it wears free, or no unit.
pub(crate) fn wield_badge(unit: Option<&Unit>, item: &emberwake_data::ItemDef) -> Option<(String, String)> {
    let u = unit.filter(|_| item.is_equipment())?;
    let pen = emberwake_rules::gear::Equipment::new(item).wield_penalty(&u.stats);
    if !pen.penalized {
        return None;
    }
    let mut why = Vec::new();
    if pen.deficit > 0 {
        why.push(format!("{} stat point{} short (-{}%)", pen.deficit, if pen.deficit == 1 { "" } else { "s" }, (pen.ratio * 100.0).round()));
    }
    Some((format!("x{:.2}", pen.factor()), format!("Wield penalty: weapon power and armour x{:.2}; {}.", pen.factor(), why.join("; "))))
}

fn item_tip(d: &Data, id: &str, help: &str) -> aegis_ui::ui::Tip {
    let Some(def) = d.cat.items.get(id) else { return tip(id, help) };
    let desc = d.item_description(id);
    let numbers = item_numbers(def);
    let body: Vec<&str> = [desc.as_str(), numbers.as_str(), help].into_iter().filter(|s| !s.is_empty()).collect();
    tip(&def.name, &body.join(" "))
}

/// An item's numbers in one sentence: power and range, mitigation, burden, bonuses, requirements, what it heals.
fn item_numbers(def: &emberwake_data::ItemDef) -> String {
    let mut parts: Vec<String> = Vec::new();
    if def.item_type == "WEAPON" {
        parts.push(format!("Power {}, range {}{}", def.base_power, def.base_range, if def.two_handed { ", two-handed" } else { "" }));
    }
    if def.mitigation != 0 {
        parts.push(format!("mitigation {}", def.mitigation));
    }
    if def.burden != 0 {
        parts.push(format!("burden {}", def.burden));
    }
    parts.extend(def.stat_bonuses.iter().map(|(s, v)| format!("{v:+} {s}")));
    if !def.required_stats.is_empty() {
        parts.push(format!("needs {}", def.required_stats.iter().map(|(s, v)| format!("{v} {s}")).collect::<Vec<_>>().join(", ")));
    }
    if def.heal > 0 {
        parts.push(format!("heals {}", def.heal));
    }
    if def.damage > 0 {
        parts.push(format!("{} damage", def.damage));
    }
    if parts.is_empty() {
        return String::new();
    }
    let line = parts.join("; ");
    let mut c = line.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str() + ".").unwrap_or_default()
}

pub(crate) fn roman(n: i32) -> &'static str {
    ["-", "I", "II", "III", "IV", "V"].get(n.max(0) as usize).copied().unwrap_or("V+")
}

#[cfg(test)]
mod tests {
    use super::*;
    use emberwake_world::party_ops::intent_names;
    use emberwake_world::state::{item_fits_slot as fits, off_hand_ok};

    /// PR7-37 (PT-06): a skill row never shows an empty "[]" tag.
    #[test]
    fn an_empty_tag_shows_no_brackets() {
        assert_eq!(tagged(""), "");
        assert_eq!(tagged("Assault"), "  [Assault]");
    }

    fn setup() -> (Data, UnitState, Stash) {
        let dir = Data::find_data_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).expect("data folder");
        let d = Data::open(&dir).expect("data").0;
        let gs = emberwake_world::new_game::create_for_world(&d, "ashlands", 1).expect("new game");
        let m = gs.party.members[0].clone();
        let mut stash = Stash::new();
        for (id, def) in &d.cat.items {
            if def.is_equipment() || def.item_type == "CONSUMABLE" {
                stash.insert(id.clone(), 2);
            }
        }
        (d, m, stash)
    }

    /// PR7-76 (PT-60): stash gear a hero cannot wear (the strict gear rule, picked by rule over the shipped worlds'
    /// starting members) is marked "can't wear" and its card says why with the gear type's name, never its id; gear the
    /// hero may wear carries no such mark.
    #[test]
    fn pt60_gear_a_hero_cannot_wear_is_marked_in_the_stash() {
        let dir = Data::find_data_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).expect("data folder");
        let d = Data::open(&dir).expect("data").0;
        let mut found = None;
        for w in emberwake_world::new_game::playable_worlds(&d) {
            let Ok(gs) = emberwake_world::new_game::create_for_world(&d, &w, 1) else { continue };
            for m in &gs.party.members {
                let mut ids: Vec<&String> = d.cat.items.keys().collect();
                ids.sort();
                if let Some(id) = ids.into_iter().find(|id| m.wear_refusal(&d, &d.cat.items[*id]).is_some()) {
                    found = found.or(Some((gs.clone(), m.clone(), id.clone())));
                }
            }
        }
        let (gs, m, id) = found.expect("a member and an item the strict rule refuses");
        let row = stash_row(&d, &gs, None, Some(&m), &id);
        let (badge, why) = row.badge.clone().expect("marked");
        assert_eq!(badge, CANT_WEAR);
        assert_eq!(Some(why.clone()), m.wear_refusal(&d, &d.cat.items[&id]));
        let gear = &d.cat.items[&id].weapon_type;
        if why.contains("untrained") && d.family_name(gear) != *gear {
            assert!(!why.contains(gear.as_str()) && why.contains(&d.family_name(gear)), "the type in words: {why}");
        }
        assert!(row.help.contains(&why), "the card says why");
        let ok = d.cat.items.keys().find(|i| d.cat.items[*i].is_equipment() && m.wear_refusal(&d, &d.cat.items[*i]).is_none()).expect("gear the member may wear");
        assert!(stash_row(&d, &gs, None, Some(&m), ok).badge.is_none_or(|b| b.0 != CANT_WEAR));
    }

    fn first(d: &Data, slot: &str) -> String {
        let mut ids: Vec<&String> = d.cat.items.iter().filter(|(_, i)| fits(i, slot)).map(|(id, _)| id).collect();
        ids.sort();
        ids[0].clone()
    }

    /// The first item (by id) the member's class can wear in `slot`.
    fn wearable(d: &Data, m: &UnitState, slot: &str) -> String {
        let mut ids: Vec<&String> = d.cat.items.keys().filter(|id| m.can_wear(d, id, slot).is_ok()).collect();
        ids.sort();
        ids[0].clone()
    }

    fn consumables(d: &Data) -> Vec<String> {
        let mut ids: Vec<String> = d.cat.items.iter().filter(|(_, i)| i.item_type == "CONSUMABLE").map(|(id, _)| id.clone()).collect();
        ids.sort();
        ids
    }

    #[test]
    fn a_stash_item_dropped_on_a_slot_it_fits_is_worn_and_the_old_one_returns() {
        let (d, mut m, mut st) = setup();
        let (a, sword) = (first(&d, "accessory_1"), first(&d, "main_hand"));
        drop_move(&d, "", &mut m, &mut st, &format!("stash.{a}"), "slot.accessory_1", false).unwrap();
        assert_eq!(m.equipment.get("accessory_1"), Some(&a));
        assert_eq!(st[&a], 1);
        drop_move(&d, "", &mut m, &mut st, &format!("stash.{a}"), "slot.accessory_1", false).unwrap();
        assert_eq!(st[&a], 1, "the replaced copy came back");
        assert!(drop_move(&d, "", &mut m, &mut st, &format!("stash.{sword}"), "slot.body", false).is_err(), "a weapon is not body armour");
    }

    #[test]
    fn a_worn_item_dropped_on_the_stash_comes_off() {
        let (d, mut m, mut st) = setup();
        let a = first(&d, "accessory_1");
        let before = st[&a];
        drop_move(&d, "", &mut m, &mut st, &format!("stash.{a}"), "slot.accessory_1", false).unwrap();
        drop_move(&d, "", &mut m, &mut st, "equip.accessory_1", "stash", false).unwrap();
        assert!(!m.equipment.contains_key("accessory_1"));
        assert_eq!(st[&a], before);
        assert!(drop_move(&d, "", &mut m, &mut st, "equip.accessory_1", "stash", false).is_err(), "a class default can't come off");
    }

    #[test]
    fn a_worn_item_moves_to_another_slot_it_fits() {
        let (d, mut m, mut st) = setup();
        let a = first(&d, "accessory_1");
        drop_move(&d, "", &mut m, &mut st, &format!("stash.{a}"), "slot.accessory_1", false).unwrap();
        drop_move(&d, "", &mut m, &mut st, "equip.accessory_1", "slot.accessory_2", false).unwrap();
        assert_eq!((m.equipment.get("accessory_1"), m.equipment.get("accessory_2")), (None, Some(&a)));
        assert!(drop_move(&d, "", &mut m, &mut st, "equip.accessory_2", "slot.body", false).is_err());
    }

    #[test]
    fn the_pouch_takes_consumables_replaces_reorders_and_stops_at_its_size() {
        let (d, mut m, mut st) = setup();
        m.pouch.clear();
        let c = consumables(&d);
        let wear = first(&d, "main_hand");
        assert!(drop_move(&d, "", &mut m, &mut st, &format!("stash.{wear}"), "pouch.0", false).is_err(), "gear is not a consumable");
        st.insert(c[0].clone(), 10);
        for _ in 0..POUCH_MAX {
            pouch_put(&d, &mut m, &mut st, &c[0], None, false).unwrap();
        }
        assert!(pouch_put(&d, &mut m, &mut st, &c[0], None, false).is_err(), "a full pouch");
        let other = c.last().unwrap().clone();
        let n = st[&c[0]];
        drop_move(&d, "", &mut m, &mut st, &format!("stash.{other}"), "pouch.1", false).unwrap();
        assert_eq!(m.pouch[1], other);
        assert_eq!(st[&c[0]], n + 1, "the replaced one came back");
        drop_move(&d, "", &mut m, &mut st, "pouch.1", "pouch.0", false).unwrap();
        assert_eq!(m.pouch[0], other);
        drop_move(&d, "", &mut m, &mut st, "pouch.0", "stash", false).unwrap();
        assert_eq!(m.pouch.len(), POUCH_MAX - 1);
    }

    /// GEAR-REWORK1 (PR5-51b, U3.3 1): every shipped class is under the strict gear rule, so a weapon the member has
    /// no training in is refused (the lock's text, `gear::WearLock`) and its slot keeps what it held. U3.2-S3 (FB-34):
    /// the slot's badge still shows the soft wield penalty for a class without roles (the same unit, not strict).
    #[test]
    fn an_untrained_weapon_is_refused_and_the_badge_reads_the_soft_penalty() {
        let (d, mut m, mut st) = setup();
        let class = d.cat.classes.get(&m.class_id(&d)).unwrap().clone();
        let prof = emberwake_rules::stats::Proficiency::from_class(&class);
        assert!(prof.is_strict(), "a shipped class with roles");
        let mut untrained: Vec<&String> = d.cat.items.iter().filter(|(_, i)| fits(i, "main_hand") && !prof.can_use(&i.weapon_type)).map(|(id, _)| id).collect();
        untrained.sort();
        let item = untrained.into_iter().find(|id| !m.trains(&d, id)).expect("a weapon this member has no training in").to_string();
        let held = m.equipment.get("main_hand").cloned();
        let err = drop_move(&d, "", &mut m, &mut st, &format!("stash.{item}"), "slot.main_hand", false).expect_err("the strict lock refuses it");
        assert!(err.contains("untrained"), "{err}");
        assert_eq!(m.equipment.get("main_hand").cloned(), held, "the slot keeps what it held");
        let built = progression::build_with(&d, &m, "", false).unwrap();
        let mut unfit = d.cat.items[&item].clone();
        unfit.weapon_type.clear();
        unfit.required_stats.insert("STR".into(), 999);
        let (badge, note) = wield_badge(Some(&built.unit), &unfit).expect("a penalty badge");
        assert!(badge.starts_with('x') && note.contains("short"), "{badge} {note}");
    }

    /// PR5-26 (audit B2, B6): a member whose grant `forbid_hands` refuses two-handed items (a scratch passive here) can't
    /// wear one from the stash or move one into a slot; a slot left empty (`NO_ITEM`) shows empty, takes an item without
    /// giving anything back and can't be taken off again; taking off the main hand leaves it empty exactly when the
    /// class default the build would bring back is two-handed (`UnitState::forbids_default`).
    #[test]
    fn a_member_forbidden_two_handers_keeps_them_off_and_its_empty_slot() {
        let (mut d, mut m, mut st) = setup();
        let no_2h = emberwake_data::PassiveDef { id: "t_no_2h".into(), name: "No 2H".into(), effects: vec![json!({"type": "forbid_hands", "hands": 2})], slot: String::new(), icon: String::new() };
        std::sync::Arc::make_mut(&mut d.cat).passives.insert(no_2h.id.clone(), no_2h);
        let mut great: Vec<&String> = d.cat.items.iter().filter(|(id, i)| i.two_handed && m.can_wear(&d, id, "main_hand").is_ok()).map(|(id, _)| id).collect();
        great.sort();
        let great = great.first().map(|s| s.to_string()).expect("a two-handed weapon the member can wear");
        m.passives.push("t_no_2h".into());
        // the first main hand item it can wear now: one-handed
        let one = wearable(&d, &m, "main_hand");
        assert!(m.can_wear(&d, &great, "main_hand").is_err(), "forbidden now");
        assert!(drop_move(&d, "", &mut m, &mut st, &format!("stash.{great}"), "slot.main_hand", false).is_err(), "no two-hander from the stash");
        m.equipment.insert("main_hand".into(), NO_ITEM.into());
        assert!(take_off(&d, "", &mut m, &mut st, "main_hand").is_err(), "an empty slot can't be taken off");
        let before = st.clone();
        drop_move(&d, "", &mut m, &mut st, &format!("stash.{one}"), "slot.main_hand", false).unwrap();
        assert_eq!(m.equipment.get("main_hand"), Some(&one));
        assert!(!st.contains_key(NO_ITEM) && st[&one] == before[&one] - 1, "the empty slot gives nothing back");
        take_off(&d, "", &mut m, &mut st, "main_hand").unwrap();
        let left = m.forbids_default(&d, "", "main_hand").then(|| NO_ITEM.to_string());
        assert_eq!(m.equipment.get("main_hand").cloned(), left, "empty exactly when the default is a two-hander");
        assert_eq!(st[&one], before[&one], "the worn item went back");
        // review F1: a worn item moved into an emptied slot gives nothing back, and the slot it leaves is empty exactly
        // when its default is a two-hander. GEAR-REWORK1 (PR5-51b): a hand item goes where its family's hand category
        // says, so the item moved is one the member may wear in either hand (a `1h_light` weapon): when its class trains
        // none, the member trains one such family (a PK2-S3 training, `UnitState::trained`), found by rule
        let both = |m: &UnitState| -> Option<String> {
            let mut ids: Vec<&String> = d.cat.items.iter().filter(|(id, i)| fits(i, "main_hand") && fits(i, "off_hand") && m.can_wear(&d, id, "main_hand").is_ok()).map(|(id, _)| id).collect();
            ids.sort();
            ids.first().map(|s| s.to_string())
        };
        let one = match both(&m) {
            Some(one) => one,
            None => {
                let mut light: Vec<&emberwake_data::ItemDef> = d.cat.items.values().filter(|i| fits(i, "main_hand") && fits(i, "off_hand")).collect();
                light.sort_by(|a, b| a.id.cmp(&b.id));
                let found = light.iter().find_map(|i| {
                    let mut t = m.clone();
                    t.trained.insert(i.weapon_type.clone(), 1);
                    both(&t).map(|one| (t, one))
                });
                let (t, one) = found.expect("a weapon for either hand the member may wear once trained");
                m = t;
                one
            }
        };
        drop_move(&d, "", &mut m, &mut st, &format!("stash.{one}"), "slot.main_hand", false).unwrap();
        m.equipment.insert("off_hand".into(), NO_ITEM.into());
        let before = st.clone();
        drop_move(&d, "", &mut m, &mut st, "equip.main_hand", "slot.off_hand", false).unwrap();
        assert_eq!(m.equipment.get("off_hand"), Some(&one), "moved");
        assert_eq!(st, before, "nothing came back to the stash (no '{NO_ITEM}')");
        assert_eq!(m.equipment.get("main_hand").cloned(), left, "the main hand left behind: empty exactly when the default is a two-hander");
    }

    /// The two-handed rule (decision "Two-handed weapon and the off hand (user 2026-10-20)").
    #[test]
    fn a_two_handed_weapon_and_a_shield_exclude_each_other() {
        let (d, mut m, mut st) = setup();
        let pick = |m: &UnitState, slot: &str, two: bool, kind: &str| {
            let mut ids: Vec<&String> = d.cat.items.iter().filter(|(id, i)| i.two_handed == two && i.item_type == kind && m.can_wear(&d, id, slot).is_ok()).map(|(id, _)| id).collect();
            ids.sort();
            ids.first().map(|s| s.to_string())
        };
        let (Some(great), Some(one), Some(shield)) = (pick(&m, "main_hand", true, "WEAPON"), pick(&m, "main_hand", false, "WEAPON"), pick(&m, "off_hand", false, "SHIELD")) else {
            panic!("a 2H weapon, a 1H weapon and a shield this class can wear")
        };
        // the member's own main hand (or its class default) may be two-handed: a one-handed weapon first frees the off hand
        drop_move(&d, "", &mut m, &mut st, &format!("stash.{one}"), "slot.main_hand", false).unwrap();
        drop_move(&d, "", &mut m, &mut st, &format!("stash.{shield}"), "slot.off_hand", false).unwrap();
        let shields = st[&shield];
        drop_move(&d, "", &mut m, &mut st, &format!("stash.{great}"), "slot.main_hand", false).unwrap();
        assert!(!m.equipment.contains_key("off_hand"), "the shield is stowed");
        assert_eq!(st[&shield], shields + 1);
        let err = drop_move(&d, "", &mut m, &mut st, &format!("stash.{shield}"), "slot.off_hand", false).unwrap_err();
        assert!(err.contains("both hands"), "{err}");
        let built = progression::build_with(&d, &m, "", false).unwrap();
        assert!(built.unit.inventory.get(emberwake_rules::gear::Slot::OffHand).is_none_or(|o| off_hand_ok(Some(&d.cat.items[&great]), &o.item)), "no default shield under the 2H weapon");
        m.equipment.insert("off_hand".into(), shield);
        assert!(m.validate(&d).iter().any(|e| e.contains("two-handed")), "validation refuses the pair");
    }

    /// The focus half of the rule: an orb or tome is not held under a two-handed staff (Equipment.is_focus).
    #[test]
    fn a_two_handed_weapon_and_a_focus_exclude_each_other() {
        let (d, _, mut st) = setup();
        // The plain class row, by id: a named mage such as a founder may start with a two-handed weapon of its own.
        let base = d.cat.units.get("mage").map(|u| u.id.clone()).expect("the mage row");
        let mut m = UnitState::create("test_mage", &base);
        let wear = |m: &UnitState, slot: &str, f: &dyn Fn(&emberwake_data::ItemDef) -> bool| {
            let mut ids: Vec<&String> = d.cat.items.iter().filter(|(id, i)| f(i) && m.can_wear(&d, id, slot).is_ok()).map(|(id, _)| id).collect();
            ids.sort();
            ids.first().map(|s| s.to_string())
        };
        let staff = wear(&m, "main_hand", &|i| i.two_handed && i.item_type == "WEAPON").expect("a 2H weapon a mage can wear");
        // PR7-41 (PT-30): not the class default itself (a copy of the worn default is refused)
        let default_main = m.default_item(&d, "", "main_hand");
        let one = wear(&m, "main_hand", &|i| !i.two_handed && i.item_type == "WEAPON" && Some(&i.id) != default_main.as_ref()).expect("a 1H weapon a mage can wear");
        let focus = wear(&m, "off_hand", &|i| matches!(i.weapon_type.as_str(), "orb" | "tome")).expect("a focus");
        // the class default main hand may be two-handed: a one-handed weapon first frees the off hand for the focus
        drop_move(&d, "", &mut m, &mut st, &format!("stash.{one}"), "slot.main_hand", false).unwrap();
        // PR7-41 (PT-30): a stash copy of the class default is refused, so the default off hand is emptied first
        if m.default_item(&d, "", "off_hand").as_deref() == Some(focus.as_str()) {
            m.equipment.insert("off_hand".into(), emberwake_data::NO_ITEM.into());
        }
        drop_move(&d, "", &mut m, &mut st, &format!("stash.{focus}"), "slot.off_hand", false).unwrap();
        drop_move(&d, "", &mut m, &mut st, &format!("stash.{staff}"), "slot.main_hand", false).unwrap();
        assert!(!m.equipment.contains_key("off_hand"), "the focus is stowed");
        assert!(drop_move(&d, "", &mut m, &mut st, &format!("stash.{focus}"), "slot.off_hand", false).unwrap_err().contains("both hands"));
        let built = progression::build_with(&d, &m, "", false).unwrap();
        assert!(built.unit.inventory.get(emberwake_rules::gear::Slot::OffHand).is_none(), "no default orb under the staff");
        m.equipment.insert("off_hand".into(), focus);
        assert!(m.validate(&d).iter().any(|e| e.contains("two-handed")));
    }

    #[test]
    fn wearing_an_item_changes_the_stat_sheet_the_preview_shows() {
        let (d, m, mut st) = setup();
        let rs = d.ruleset_id("ashlands");
        let before = sheet(&d, "", &rs, &m);
        let mut changed = false;
        for slot in ["main_hand", "body", "accessory_1"] {
            let mut w = m.clone();
            let item = wearable(&d, &m, slot);
            equip(&d, "", &mut w, &mut st, &item, Some(slot)).unwrap();
            changed |= sheet(&d, "", &rs, &w) != before;
        }
        assert!(changed);
        assert_eq!(before.len(), STATS.len() + derived(&d, "", &rs, &m).len());
    }

    /// A scratch derived-stat row (DERIVE1 4.1 keys; the rest take the schema defaults).
    fn row(v: Value) -> emberwake_data::DerivedStatDef {
        emberwake_data::DerivedStatDef::from_obj(v.as_object().unwrap()).expect("the formula parses")
    }

    /// `d` with exactly `rows` as its derived stats (scratch rows in the catalog, the shipped data untouched).
    fn with_rows(d: &Data, rows: Vec<emberwake_data::DerivedStatDef>) -> Data {
        let mut d = d.clone();
        d.edit_cat(|cat| cat.derived_stats = rows.into_iter().map(|r| (r.id.clone(), r)).collect());
        d
    }

    fn labels(rows: &[DRow]) -> Vec<String> {
        rows.iter().map(|r| r.label.clone()).collect()
    }

    /// DERIVE1 4.4 / 7 (U): with no derived row the party table lists the built-in numbers only; a row joins it after
    /// them when its `show_on` names the party screen and its `rulesets` the ruleset, sorted by `order` (ties in
    /// catalog order), with its value, its suffix and the value the rules give.
    #[test]
    fn catalog_derived_rows_join_the_party_table_by_screen_ruleset_and_order() {
        use emberwake_rules::ruleset::{CLASSIC, TIMELINE};
        let (d, m, _) = setup();
        let built = progression::build_with(&d, &m, "", false).unwrap().unit;
        let today: Vec<String> = builtin_of(&built).iter().map(|r| r.0.to_string()).collect();
        let none = with_rows(&d, Vec::new());
        for rs in [CLASSIC, TIMELINE] {
            assert_eq!(labels(&derived(&none, "", rs, &m)), today, "{rs}: no row, the table of today");
        }
        let d = with_rows(&d, vec![
            row(json!({"id": "dread", "name": "Dread", "formula": "100 - KNOW", "rulesets": ["timeline"], "show_on": ["party"]})),
            row(json!({"id": "zeal", "name": "Zeal", "formula": "DEX + level", "show_on": ["party", "battle"]})),
            row(json!({"id": "nerve", "name": "Nerve", "label": "Nrv", "formula": "KNOW * 2 + CONS", "order": 1, "suffix": "%", "show_on": ["party"]})),
            row(json!({"id": "hush", "name": "Hush", "formula": "INT", "show_on": ["dojo"]})),
        ]);
        let with = |extra: &[&str]| today.iter().cloned().chain(extra.iter().map(|s| s.to_string())).collect::<Vec<String>>();
        assert_eq!(labels(&derived(&d, "", CLASSIC, &m)), with(&["Zeal", "Nrv"]), "classic: the timeline row is absent, the dojo row is not on the party screen");
        assert_eq!(labels(&derived(&d, "", TIMELINE, &m)), with(&["Dread", "Zeal", "Nrv"]), "timeline: order 0 in catalog order, then order 1");
        for rs in [CLASSIC, TIMELINE] {
            let rows = derived(&d, "", rs, &m);
            for r in &rows[today.len()..] {
                let id = d.cat.derived_stats.values().find(|x| x.header() == r.label).unwrap();
                let v = derived::value(&d.cat, rs, &built, &id.id).unwrap();
                assert_eq!((r.value, r.shown.clone()), (v as i64, format!("{v}{}", id.suffix)), "{rs} {}", r.label);
            }
            assert_eq!(rows[..today.len()], derived(&none, "", rs, &m)[..], "{rs}: the built-in rows are unchanged");
        }
        assert_eq!(labels(&data_rows(&d.cat, CLASSIC, &built, "dojo")), ["Hush"]);
        assert_eq!(labels(&data_rows(&d.cat, CLASSIC, &built, "battle")), ["Zeal"]);
        let rs = d.ruleset_id("ashlands");
        assert_eq!(sheet(&d, "", &rs, &m).len(), STATS.len() + derived(&d, "", &rs, &m).len(), "the Gear tab lists the same rows");
    }

    /// DERIVE1 4.4: a row's detail text is its description, its formula and the breakdown: the formula with its inputs
    /// filled in, each modifier by the passive or item it came from, the value and its caps.
    #[test]
    fn a_derived_rows_detail_names_its_formula_inputs_modifiers_and_caps() {
        use emberwake_rules::ruleset::CLASSIC;
        let (d, m, _) = setup();
        let d = with_rows(&d, vec![
            row(json!({"id": "nerve", "name": "Nerve", "description": "Holds the line.", "formula": "base + KNOW * per_know", "constants": {"base": 3, "per_know": 2}, "max": 1000})),
            row(json!({"id": "tiny", "name": "Tiny", "formula": "KNOW * 10", "max": 5})),
        ]);
        let detail = |d: &Data, m: &UnitState, id: &str| -> (i64, String) {
            let header = d.cat.derived_stats[id].header().to_string();
            let r = derived(d, "", CLASSIC, m).into_iter().find(|r| r.label == header).unwrap();
            (r.value, r.desc)
        };
        let built = progression::build_with(&d, &m, "", false).unwrap().unit;
        let know = derived::breakdown(&d.cat, CLASSIC, &built, "nerve").unwrap().inputs.iter().find(|i| i.name == "KNOW").unwrap().value;
        let (v, text) = detail(&d, &m, "nerve");
        assert_eq!(v, 3 + know as i64 * 2);
        assert_eq!(text, format!("Holds the line. Formula: base + KNOW * per_know. 3 + KNOW {know} x 2 = {v} (0-1000)."));
        let (tiny, text) = detail(&d, &m, "tiny");
        assert_eq!(tiny, 5);
        assert!(text.ends_with(&format!("KNOW {know} x 10 = 5 (capped at the max; 0-5).")), "{text}");
        // a passive `stat` effect on the derived id (a scratch passive applied to the built unit): the value rises by it
        // and the breakdown names the passive
        let steady = emberwake_data::PassiveDef { id: "test_steady".into(), name: "Steady Test".into(), effects: vec![json!({"type": "stat", "stat": "nerve", "value": 4})], slot: String::new(), icon: String::new() };
        let mut d = d.clone();
        d.edit_cat(|cat| {
            cat.passives.insert(steady.id.clone(), steady.clone());
        });
        let mut u = built.clone();
        u.apply_passive(&d.cat, &steady);
        let r = data_rows(&d.cat, CLASSIC, &u, "party").into_iter().find(|r| r.label == "Nerve").unwrap();
        assert_eq!(r.value, v + 4);
        assert!(r.desc.ends_with(&format!("3 + KNOW {know} x 2 = {v}; Steady Test +4; = {} (0-1000).", v + 4)), "{}", r.desc);
    }

    /// DERIVE1 4.4: with several catalog rows the Stats, Level up and Gear tabs close their derived rows up: every
    /// derived row's hover rect stays inside its column of the popup, above the detail pane, and no two overlap.
    #[test]
    fn many_derived_rows_stay_inside_their_tab_without_overlapping() {
        let mut cx = crate::hud::hud_tests::game_cx();
        let mut data = (*cx.app.data).clone();
        data.edit_cat(|cat| cat.derived_stats = (0..4).map(|i| row(json!({"id": format!("row_{i}"), "name": format!("Row {i}"), "formula": "KNOW + 1", "show_on": ["party"]}))).map(|r| (r.id.clone(), r)).collect());
        cx.app.data = std::sync::Arc::new(data);
        let member = cx.gs().party.members[0].id.clone();
        // (tab, widget prefix of its derived rows, its column: x from, x to); the detail pane starts at y 275
        for (tab, prefix, (x0, x1)) in [("stats", "stats.derived.", (230, 616)), ("level_up", "level.derived.", (340, 616)), ("gear", "gear.stat.", (25, 235))] {
            let mut c = Character::new(&cx, &member, tab);
            let mut g = crate::hud::hud_tests::gfx();
            c.draw(&mut cx, &mut g, (-500, -500), true);
            let rows: Vec<(String, Rect)> = c.w.iter().filter(|w| w.id.starts_with(prefix) && !STATS.iter().any(|s| w.id == format!("{prefix}{s}"))).map(|w| (w.id.clone(), w.rect)).collect();
            for i in 0..4 {
                assert!(rows.iter().any(|r| r.0 == format!("{prefix}Row {i}")), "{tab}: Row {i} is listed");
            }
            for (i, (id, r)) in rows.iter().enumerate() {
                assert!(r.x >= x0 && r.x + r.w <= x1 && r.y >= 96 && r.y + r.h <= 275, "{tab}: {id} {r:?} inside its column, above the detail pane");
                for (other, o) in &rows[i + 1..] {
                    let x = r.intersect(*o);
                    assert!(x.w == 0 || x.h == 0, "{tab}: {id} {r:?} overlaps {other} {o:?}");
                }
            }
        }
    }

    /// ASKNO1: with a draft open, a tab switch and Close ask "Discard the changes on this tab?" with No as the default
    /// (Enter keeps the draft, `y` drops it); "Spend these points?" keeps Yes as the default.
    #[test]
    fn discarding_a_draft_defaults_to_no() {
        let mut cx = crate::hud::hud_tests::game_cx();
        let member = cx.gs().party.members[0].id.clone();
        let mut c = Character::new(&cx, &member, "level_up");
        c.draft.insert(STATS[0].to_string(), 1);
        let ask = |c: &mut Character, cx: &mut Cx, a: PAct| -> Box<dyn Screen<GameCx>> {
            c.act(cx, a);
            let Some(Nav::Push(q)) = cx.nav.pop() else { panic!("a question") };
            assert!(cx.nav.is_empty());
            q
        };
        for (a, tag) in [(PAct::Tab("stats"), "character.discard"), (PAct::Close, "character.close")] {
            let mut q = ask(&mut c, &mut cx, a);
            assert_eq!((q.state(&cx)["question"].clone(), q.state(&cx)["default"].clone()), (json!("Discard the changes on this tab?"), json!("no")));
            q.key(&mut cx, Key::Enter);
            assert!(cx.answers.is_empty(), "{tag}: Enter is No");
            cx.nav.clear();
            c.take_answers(&mut cx);
            assert!(c.has_draft(&cx) && c.tab == "level_up" && cx.nav.is_empty(), "{tag}: the draft stays");
        }
        let mut q = ask(&mut c, &mut cx, PAct::Tab("stats"));
        q.key(&mut cx, Key::Char('y'));
        assert_eq!(cx.answers, ["character.discard"], "y is Yes");
        cx.nav.clear();
        c.take_answers(&mut cx);
        assert!(c.tab == "stats" && c.draft.is_empty(), "y drops the draft and switches");
        c.tab = "level_up";
        c.draft.insert(STATS[0].to_string(), 1);
        let q = ask(&mut c, &mut cx, PAct::ConfirmLevel);
        assert_eq!(q.state(&cx)["default"], json!("yes"), "spending points is not a discard");
    }

    // ---- PK2-FOLLOWUP (PR5-36, FB-214 (f)): reading a mastery book from the stash ----------------------------------

    /// A scratch world (no shipped data): a class at sword proficiency 2 and axe 1, a sword book naming no XP (the
    /// default) and an axe book; mastery opens from act 2, where the game plays.
    fn book_cx() -> (Cx, String) {
        const FROM_ACT: i64 = 2;
        let with_ids = |rows: Value| -> Value {
            Value::Array(rows.as_array().unwrap().iter().map(|r| {
                let mut r = r.as_object().unwrap().clone();
                let id = r["id"].as_str().unwrap().to_string();
                r.insert("_world".into(), json!("ward"));
                r.insert("_qid".into(), json!(format!("ward:{id}")));
                Value::Object(r)
            }).collect())
        };
        let catalog = json!({
            "classes": [{"id": "fighter", "name": "Fighter", "proficiency": {"sword": {"level": 2}, "axe": {"level": 1}}}],
            "units": [{"id": "hero", "name": "Hero", "side": "party", "class_id": "fighter", "level": 1}],
            "items": [{"id": "sword_book", "name": "Sword Book", "item_type": emberwake_data::MASTERY_BOOK, "mastery_family": "sword"},
                {"id": "axe_book", "name": "Axe Book", "item_type": emberwake_data::MASTERY_BOOK, "mastery_family": "axe"}]
        });
        let families = json!([{"id": "sword", "item_type": "WEAPON", "hands": ["main_1h"]}, {"id": "axe", "item_type": "WEAPON", "hands": ["main_1h"]}]);
        let worlds = json!({"ward": {"manifest": {"id": "ward", "name": "Ward", "start_location": "hub", "start_party": ["hero"], "campaign": {"start_act": 1}}, "own": {
            "locations": with_ids(json!([{"id": "hub", "name": "Hub"}])),
            "characters": with_ids(json!([{"id": "hero", "name": "Hero", "role": "party", "base_unit": "hero"}]))
        }}});
        let mut d = Data::from_values(&catalog, &worlds, &json!({"item_families": families}));
        d.from_act = FROM_ACT;
        let mut cx = crate::story::tests::story_cx(d.clone());
        let mut gs = emberwake_world::new_game::create_for_world(&d, "ward", 1).expect("a new game");
        gs.campaign.as_mut().expect("a campaign world").act = FROM_ACT;
        gs.party.add_to_stash("sword_book", 2);
        gs.party.add_to_stash("axe_book", 1);
        crate::screens::enter_game(&mut cx, gs, -1, Vec::new());
        cx.nav.clear();
        let member = cx.gs().party.members[0].id.clone();
        (cx, member)
    }

    #[test]
    fn a_mastery_book_is_read_from_the_stash() {
        use emberwake_data::mastery::{scaled, BOOK_XP_DEFAULT};
        let (mut cx, member) = book_cx();
        let mut g = crate::hud::hud_tests::gfx();
        let mut c = Character::new(&cx, &member, "gear");
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        assert!(c.widgets().iter().any(|w| w["id"] == "gear.stash.sword_book" && w["enabled"] == json!(true)), "the book's stash row is clickable");
        c.click_id(&mut cx, "gear.stash.sword_book").expect("the row");
        let xp = |cx: &Cx, fam: &str| cx.gs().party.members[0].mastery_xp.get(fam).copied().unwrap_or(0);
        assert_eq!((xp(&cx, "sword"), cx.gs().party.stash["sword_book"]), (scaled(i64::from(BOOK_XP_DEFAULT), 2), 1), "+the default XP at the proficiency 2 rate, one copy used");
        assert!(!c.has_draft(&cx), "the open gear draft follows the read: nothing to confirm");
        c.act(&mut cx, PAct::ReadBook("axe_book".into()));
        assert_eq!((xp(&cx, "axe"), cx.gs().party.stash["axe_book"]), (0, 1), "below proficiency 2: refused, the book kept");
        cx.gs_mut().party.members[0].mastery_xp.insert("sword".into(), emberwake_world::mastery::xp_cap());
        c.act(&mut cx, PAct::ReadBook("sword_book".into()));
        assert_eq!(cx.gs().party.stash["sword_book"], 1, "at mastery 3: refused, the book kept");
    }

    // ---- AUDIT-04 (PR5-40): Confirm syncs the weapon instances; the PK2 numbers on the Character screen ----------------

    /// A scratch world (no shipped data) whose ruleset has the rule `durability`, playing at `FROM_ACT` (weapon
    /// instances active): the hero wields the plain sword `blade`; the stash holds `mw_blade`, whose one instance is a
    /// masterwork opening its own technique `own_cut`.
    fn masterwork_cx() -> (Cx, String) {
        const FROM_ACT: i64 = 2;
        let with_ids = |rows: Value| -> Value {
            Value::Array(rows.as_array().unwrap().iter().map(|r| {
                let mut r = r.as_object().unwrap().clone();
                let id = r["id"].as_str().unwrap().to_string();
                r.insert("_world".into(), json!("ward"));
                r.insert("_qid".into(), json!(format!("ward:{id}")));
                Value::Object(r)
            }).collect())
        };
        let sword = |id: &str, extra: Value| {
            let mut row = json!({"id": id, "name": id, "item_type": "WEAPON", "slot": "MAIN_HAND", "weapon_type": "sword", "base_power": 10, "value": 10, "durability": 30});
            row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            row
        };
        let catalog = json!({
            "classes": [{"id": "fighter", "name": "Fighter", "skill_path": {}, "proficiency": {"sword": {"level": 2, "role": "main"}}}],
            "skills": [{"id": "own_cut", "name": "Own Cut", "kind": "ATTACK", "level": 1, "blocks": 1, "target_mode": "ENEMY"},
                {"id": "fam_cut", "name": "Family Cut", "kind": "ATTACK", "level": 1, "blocks": 1, "target_mode": "ENEMY"},
                {"id": "key_cut", "name": "Key Cut", "kind": "ATTACK", "level": 1, "blocks": 1, "target_mode": "ENEMY"}],
            "units": [{"id": "hero", "name": "Hero", "side": "party", "class_id": "fighter", "level": 1}],
            "items": [sword("blade", json!({})), sword("mw_blade", json!({"technique": {"skill": "own_cut"}, "family_techniques": [{"skill": "fam_cut"}], "family_keystone": "key_cut"}))],
            "rulesets": [{"id": "steel", "name": "Steel", "rules": ["durability"]}]
        });
        let families = json!([{"id": "sword", "item_type": "WEAPON", "hands": ["main_1h"], "techniques": [{"skill": "fam_cut"}], "keystone": "key_cut"}]);
        let worlds = json!({"ward": {"manifest": {"id": "ward", "name": "Ward", "ruleset": "steel", "start_location": "hub", "start_party": ["hero"], "campaign": {"start_act": 1}}, "own": {
            "locations": with_ids(json!([{"id": "hub", "name": "Hub"}])),
            "characters": with_ids(json!([{"id": "hero", "name": "Hero", "role": "party", "base_unit": "hero"}]))
        }}});
        let mut d = Data::from_values(&catalog, &worlds, &json!({"item_families": families}));
        d.from_act = FROM_ACT;
        let mut cx = crate::story::tests::story_cx(d.clone());
        let mut gs = emberwake_world::new_game::create_for_world(&d, "ward", 1).expect("a new game");
        gs.campaign.as_mut().expect("a campaign world").act = FROM_ACT;
        gs.party.members[0].equipment.insert("main_hand".into(), "blade".into());
        gs.party.add_to_stash("mw_blade", 1);
        assert!(weapons::active(&d, &gs), "weapon instances are active at FROM_ACT");
        weapons::sync(&d, &mut gs);
        gs.party.stash_weapons.iter_mut().filter(|w| w.item == "mw_blade").for_each(|w| w.masterwork = true);
        crate::screens::enter_game(&mut cx, gs, -1, Vec::new());
        cx.nav.clear();
        let member = cx.gs().party.members[0].id.clone();
        (cx, member)
    }

    fn slot_widget<'a>(c: &'a Character, id: &str) -> Option<&'a Widget<PAct>> {
        c.w.iter().find(|w| w.id == id)
    }

    fn draft_of(c: &Character) -> &(UnitState, Stash) {
        c.gear.as_ref().expect("a gear draft")
    }

    fn opens_own_cut(cx: &Cx, member: &str) -> bool {
        let m = cx.gs().party.member(member).unwrap();
        progression::build(&cx.data, m).expect("a build").unit.techniques.iter().any(|t| t.skill == "own_cut")
    }

    /// GEAR-REWORK1 (PR5-51a pass 2) fixture: a scratch world (no shipped data) whose hero wields a 1h_heavy saber, with a
    /// cloak (off-hand skill Fade-Step), a 1h_light dirk (the off-hand jab) and a focus from before the rework (no hand
    /// fields) in the stash; resolved item rows carry their family's keys as the loader writes them.
    fn offhand_cx() -> (Cx, String) {
        let with_ids = |rows: Value| -> Value {
            Value::Array(rows.as_array().unwrap().iter().map(|r| {
                let mut r = r.as_object().unwrap().clone();
                let id = r["id"].as_str().unwrap().to_string();
                r.insert("_world".into(), json!("ward"));
                r.insert("_qid".into(), json!(format!("ward:{id}")));
                Value::Object(r)
            }).collect())
        };
        let item = |id: &str, family: &str, slot: &str, extra: Value| {
            let mut row = json!({"id": id, "name": id, "item_type": "WEAPON", "slot": slot, "weapon_type": family, "base_power": 10, "value": 10});
            row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            row
        };
        let catalog = json!({
            "classes": [{"id": "scout", "name": "Scout", "skill_path": {}}],
            "skills": [{"id": "t_jab", "name": "Jab", "kind": "ATTACK", "level": 1, "blocks": 1, "basic": true, "power_mult": 0.5, "weapon_hand": "off", "target_mode": "ENEMY"},
                {"id": "t_fade", "name": "Fade-Step", "kind": "SUPPORT", "level": 1, "blocks": 1, "target_mode": "SELF", "heal_base": 1, "learned_only": true}],
            "units": [{"id": "hero", "name": "Hero", "side": "party", "class_id": "scout", "level": 1}],
            "items": [item("saber", "sword", "MAIN_HAND", json!({"family_slot_rule": "1h_heavy"})),
                item("mantle", "cloak", "OFF_HAND", json!({"family_slot_rule": "off_only", "off_hand_category": "cloak", "family_off_hand_skill": "t_fade"})),
                item("dirk", "knife", "MAIN_HAND", json!({"family_slot_rule": "1h_light", "family_reach_max": 2})),
                item("focus", "orb", "OFF_HAND", json!({"off_hand_category": "orb"}))]
        });
        let worlds = json!({"ward": {"manifest": {"id": "ward", "name": "Ward", "start_location": "hub", "start_party": ["hero"], "campaign": {"start_act": 1}}, "own": {
            "locations": with_ids(json!([{"id": "hub", "name": "Hub"}])),
            "characters": with_ids(json!([{"id": "hero", "name": "Hero", "role": "party", "base_unit": "hero"}]))
        }}});
        let d = Data::from_values(&catalog, &worlds, &json!({}));
        let mut cx = crate::story::tests::story_cx(d.clone());
        let mut gs = emberwake_world::new_game::create_for_world(&d, "ward", 1).expect("a new game");
        gs.party.members[0].equipment.insert("main_hand".into(), "saber".into());
        for id in ["mantle", "dirk", "focus"] {
            gs.party.add_to_stash(id, 1);
        }
        crate::screens::enter_game(&mut cx, gs, -1, Vec::new());
        cx.nav.clear();
        let member = cx.gs().party.members[0].id.clone();
        (cx, member)
    }

    /// GEAR-REWORK1 (PR5-51a pass 2, `docs/sessions/U3_GEAR_REWORK.md` 4): the Gear tab shows the Off-Hand button the draft
    /// would fight with (the kit's `Unit::off_hand_button`): none for an empty off hand or a focus from before the rework,
    /// the cloak's Fade-Step, the light dirk's jab; its card names the item. With `AEGIS_REVIEW_DIR` set it writes the tab
    /// at 1280 x 720 as `gear_offhand.png` there.
    #[test]
    fn the_gear_tab_previews_the_off_hand_button_of_the_draft() {
        let (mut cx, member) = offhand_cx();
        let mut g = crate::hud::hud_tests::gfx();
        let mut c = Character::new(&cx, &member, "gear");
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        assert!(slot_widget(&c, "gear.offhand").is_none(), "an empty off hand: no button");
        let shown = |c: &mut Character, cx: &mut Cx, g: &mut Gfx, id: &str| -> Option<String> {
            let d = cx.data.clone();
            let (w, st) = c.gear.as_mut().expect("a gear draft");
            equip(&d, "ward", w, st, id, Some("off_hand")).expect("fits the off hand");
            assert_eq!(draft_of(c).0.equipment.get("off_hand").map(String::as_str), Some(id), "worn in the off hand");
            crate::hud::hud_tests::frame(c, cx, g, 1.0);
            slot_widget(c, "gear.offhand").map(|w| w.text.clone())
        };
        assert_eq!(shown(&mut c, &mut cx, &mut g, "focus"), None, "gear from before the rework: no button");
        assert_eq!(shown(&mut c, &mut cx, &mut g, "dirk").as_deref(), Some("Off-Hand: Jab"), "a light weapon's jab");
        assert_eq!(shown(&mut c, &mut cx, &mut g, "mantle").as_deref(), Some("Off-Hand: Fade-Step"), "the cloak's skill");
        let card = &slot_widget(&c, "gear.offhand").unwrap().tip;
        assert!(card.iter().any(|(t, _)| t.contains("mantle")), "the card names the item: {card:?}");
        let (chip, row) = (slot_widget(&c, "gear.offhand").unwrap().rect, slot_widget(&c, "gear.slot.off_hand").unwrap().rect);
        assert!(row.contains(chip.x, chip.y) && row.contains(chip.x + chip.w - 1, chip.y + chip.h - 1), "a chip inside the off-hand slot's row: {chip:?} in {row:?}");
        if let Ok(out) = std::env::var("AEGIS_REVIEW_DIR") {
            g.canvas = aegis_ui::canvas::Canvas::new(1280, 720);
            g.view = aegis_ui::painter::View::fit(1280, 720);
            c.draw(&mut cx, &mut g, (-500, -500), true);
            let file = std::fs::File::create(std::path::Path::new(&out).join("gear_offhand.png")).unwrap();
            let mut enc = png::Encoder::new(std::io::BufWriter::new(file), 1280, 720);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&g.canvas.px).unwrap();
        }
    }

    #[test]
    fn confirming_gear_syncs_a_stashed_masterwork_and_opens_its_technique_at_once() {
        let (mut cx, member) = masterwork_cx();
        let mut g = crate::hud::hud_tests::gfx();
        assert!(!opens_own_cut(&cx, &member), "the plain sword: no technique");
        let mut c = Character::new(&cx, &member, "gear");
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        assert!(slot_widget(&c, "gear.slot.main_hand").expect("the slot").text.ends_with("(30/30)"), "the worn instance's durability");
        c.act(&mut cx, PAct::Unequip("main_hand".into()));
        c.act(&mut cx, PAct::Equip("mw_blade".into()));
        assert_eq!(draft_of(&c).0.equipment.get("main_hand").map(String::as_str), Some("mw_blade"), "the draft's main hand");
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        assert!(slot_widget(&c, "gear.slot.main_hand").unwrap().text.ends_with("(30/30 MW)"), "the draft wields the stashed masterwork instance");
        assert!(!weapons::masterwork_main(cx.gs().party.member(&member).unwrap()), "nothing saved before Confirm");
        c.act(&mut cx, PAct::ConfirmGear);
        let m = cx.gs().party.member(&member).unwrap();
        assert!(weapons::masterwork_main(m), "Confirm synced the instances: the masterwork is in the main hand");
        assert!(cx.gs().party.stash_weapons.iter().any(|w| w.item == "blade" && !w.masterwork), "the plain sword's instance went to the stash");
        assert!(opens_own_cut(&cx, &member), "its technique opens at once");
        // the Stats tab reads it back (read only)
        let mut c = Character::new(&cx, &member, "stats");
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        let card = |c: &Character| slot_widget(c, "stats.pk2").map(|w| w.tip.get(1).map(|l| l.0.clone()).unwrap_or_default());
        let line = slot_widget(&c, "stats.pk2").expect("the PK2 line").text.clone();
        assert!(line.contains("1 tech") && line.contains("30/30 MW") && !line.contains("key"), "{line}");
        let full = card(&c).unwrap();
        assert!(full.contains("Techniques: Own Cut") && full.contains("Weapons: mw_blade (30/30 MW)") && !full.contains("Mastery:"), "{full}");
        cx.gs_mut().party.members[0].mastery_xp.insert("sword".into(), 1);
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        let lvl = emberwake_data::mastery::level_of(1);
        assert!(card(&c).unwrap().contains(&format!("Mastery: sword {lvl} (1 XP)")), "mastery by family");
    }

    /// AUDIT-04 review (PR5-40): a member with all four PK2 rows (mastery 3 with the forge rite: the family's techniques
    /// and keystone, a masterwork main hand) reads them on one line between the stat table and the passives; the
    /// derived rows keep their step (as without the line) and no two rows of the tab overlap; the hover card holds every
    /// row in full. With `AEGIS_REVIEW_DIR` set it writes the tab at 1280 x 720 as `stats_tab.png` there.
    #[test]
    fn the_pk2_line_fits_between_the_stats_and_the_passives() {
        use emberwake_data::mastery::MASTERY_LEVEL_XP;
        let (mut cx, member) = masterwork_cx();
        let before = {
            let mut c = Character::new(&cx, &member, "stats");
            c.draw(&mut cx, &mut crate::hud::hud_tests::gfx(), (-500, -500), true);
            c.w.iter().filter(|w| w.id.starts_with("stats.derived.")).map(|w| w.rect).collect::<Vec<_>>()
        };
        {
            let gs = cx.gs_mut();
            let m = &mut gs.party.members[0];
            m.equipment.insert("main_hand".into(), "mw_blade".into());
            m.equipment.insert("off_hand".into(), NO_ITEM.into());
            m.mastery_xp.insert("sword".into(), *MASTERY_LEVEL_XP.last().unwrap());
            m.set_forge_rite("sword", true);
            gs.party.stash.insert("blade".into(), 1);
            gs.party.stash.shift_remove("mw_blade");
        }
        let d = cx.data.clone();
        weapons::sync(&d, cx.gs_mut());
        let m = cx.gs().party.members[0].clone();
        assert_eq!(pk2_rows(&d, &cx.gs().world_id, &m).iter().map(|(r, _)| r.label.as_str()).collect::<Vec<_>>(), ["Mastery", "Techniques", "Keystone", "Weapons"], "all four rows");
        let mut c = Character::new(&cx, &member, "stats");
        let mut g = crate::hud::hud_tests::gfx();
        if let Ok(out) = std::env::var("AEGIS_REVIEW_DIR") {
            g.canvas = aegis_ui::canvas::Canvas::new(1280, 720);
            g.view = aegis_ui::painter::View::fit(1280, 720);
            c.draw(&mut cx, &mut g, (-500, -500), true);
            let file = std::fs::File::create(std::path::Path::new(&out).join("stats_tab.png")).unwrap();
            let mut enc = png::Encoder::new(std::io::BufWriter::new(file), 1280, 720);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&g.canvas.px).unwrap();
        } else {
            c.draw(&mut cx, &mut g, (-500, -500), true);
        }
        let derived: Vec<Rect> = c.w.iter().filter(|w| w.id.starts_with("stats.derived.")).map(|w| w.rect).collect();
        assert_eq!(derived, before, "the derived rows keep their places and step");
        let line = slot_widget(&c, "stats.pk2").expect("the PK2 line");
        assert!(line.text.contains("key") && line.text.contains("MW"), "{}", line.text);
        let full = &line.tip[1].0;
        for label in ["Mastery:", "Techniques:", "Keystone:", "Weapons:"] {
            assert!(full.contains(label), "the card holds {label}: {full}");
        }
        let rows: Vec<(String, Rect)> = c.w.iter().filter(|w| w.id.starts_with("stats.")).map(|w| (w.id.clone(), w.rect)).collect();
        for (i, (id, r)) in rows.iter().enumerate() {
            assert!(r.y + r.h <= 275, "{id} {r:?} above the detail pane");
            for (other, o) in &rows[i + 1..] {
                let x = r.intersect(*o);
                assert!(x.w == 0 || x.h == 0, "{id} {r:?} overlaps {other} {o:?}");
            }
        }
        // the painter's line height at the tab's text size (`Painter::line_h`: size x 1.28 at scale 1)
        let text_h = ((BODY + 1.0) * 1.28).ceil() as i32;
        assert!(line.rect.h + 1 >= text_h, "the line's room ({}) holds a line of text ({text_h})", line.rect.h + 1);
    }

    // ---- RULESET1 9 D6: the deck view ------------------------------------------------------------------------------

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// Scratch terms for the pure deck rules (test-only ids): three actives over two intents, two passives, a keystone,
    /// one basic per intent; slots 2 / 1 / 1; the auto deck slots two actives, an empty active row plays as `lunge`.
    fn terms() -> DeckTerms {
        DeckTerms {
            slots: emberwake_rules::ruleset::DeckSlots { active: 2, passive: 1, keystone: 1 },
            intents: strs(&["assault", "guard"]),
            basics: strs(&["strike", "hold"]),
            actives: strs(&["cleave", "lunge", "wall"]),
            passives: strs(&["p1", "p2"]),
            keystones: strs(&["k1"]),
            intent_of: [("cleave", "assault"), ("lunge", "assault"), ("wall", "guard"), ("strike", "assault"), ("hold", "guard")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
            rows_of: IndexMap::new(),
            auto: Deck { active: strs(&["cleave", "wall"]), ..Default::default() },
            auto_actives: strs(&["lunge"]),
            intent_names: IndexMap::new(),
        }
    }

    /// PR5-26 (audit B4): the actives marked marrow survive a deck edit: a passive edit on an automatic deck keeps the
    /// marks (its actives stay automatic), an actives edit pins the deck with them, an active that leaves the deck drops
    /// its mark, and the agent link's deck lists them.
    #[test]
    fn deck_edits_keep_the_marrow_marks() {
        let t = terms();
        let auto = Deck { keystone: strs(&["k1"]), channeled: strs(&["lunge"]), ..Default::default() };
        let d = t.slot(&auto, "passive", "p2").unwrap();
        assert_eq!((d.active.clone(), d.channeled.clone()), (Vec::new(), strs(&["lunge"])), "a passive edit keeps the actives automatic and the mark");
        let d = t.slot(&auto, "active", "cleave").unwrap();
        assert_eq!((d.active.clone(), d.channeled.clone()), (strs(&["lunge", "cleave"]), strs(&["lunge"])), "pinned with the mark");
        let d = t.unslot(&d, "active", 0).unwrap();
        assert_eq!((d.active.clone(), d.channeled.clone()), (strs(&["cleave"]), Vec::new()), "the unslotted active's mark goes");
        let d = t.after_drop(&Deck { active: strs(&["lunge", "cleave"]), channeled: strs(&["lunge"]), ..Default::default() }, "deck.own.active.wall", "deck.active.0").unwrap();
        assert_eq!((d.active.clone(), d.channeled.clone()), (strs(&["wall", "cleave"]), Vec::new()), "a replaced active's mark goes");
        assert_eq!(deck_json(&auto)["channeled"], json!(["lunge"]));
    }

    /// A4.2-K1b (INTENT2 IR15): with derived rows (`rows_of`) a dual skill fits the player's order of either row and the
    /// auto order of its primary row only; a follow-up joins an opener that shares one of its rows.
    #[test]
    fn deck_orders_read_the_derived_rows() {
        let mut t = terms();
        t.intents = strs(&["assault", "guard", "field"]);
        t.intent_of.insert("cleave".into(), "field".into());
        t.rows_of.insert("cleave".into(), strs(&["field", "assault"]));
        let mut deck = Deck { active: strs(&["cleave", "lunge"]), ..Default::default() };
        assert_eq!(t.order(&deck, "field"), strs(&["cleave"]), "auto: the primary row");
        assert!(!t.order(&deck, "assault").contains(&"cleave".to_string()), "auto: not the second row");
        deck.order.insert("assault".into(), strs(&["cleave", "lunge", "strike"]));
        assert_eq!(t.order(&deck, "assault"), strs(&["cleave", "lunge", "strike"]), "the player's order: any row");
        assert!(t.follow_candidates(&deck, "cleave").contains(&"lunge".to_string()), "lunge shares Assault with cleave");
        assert!(t.follow_add(&deck, "cleave", "lunge", None).is_ok());
        assert!(t.follow_add(&deck, "lunge", "cleave", None).is_ok(), "either way round");
    }

    /// D5, D6: an empty deck plays as the auto deck; a passive or keystone edit keeps the actives automatic (user
    /// 2026-10-29: the empty active row plays as the class path's actives), an actives or order edit pins them; a bucket
    /// holds its slot count and only what the hero owns of its kind.
    #[test]
    fn only_an_actives_or_order_edit_pins_the_automatic_actives_and_a_bucket_stops_at_its_slots() {
        let t = terms();
        let empty = Deck::default();
        assert_eq!(t.shown(&empty), t.auto);
        assert!(t.slot(&empty, "active", "lunge").unwrap_err().contains("full"), "the auto deck fills both active slots");
        let d = t.slot(&empty, "passive", "p1").unwrap();
        assert_eq!((d.active.clone(), d.passive.clone()), (Vec::<String>::new(), strs(&["p1"])), "a passive edit leaves the actives automatic");
        assert_eq!(t.shown(&d).active, t.auto_actives, "the shown actives follow the class path");
        let k = t.slot(&d, "keystone", "k1").unwrap();
        assert!(k.active.is_empty() && k.order.is_empty(), "a keystone edit pins nothing either");
        let pinned = t.slot(&d, "active", "cleave").unwrap();
        assert_eq!(pinned.active, [t.auto_actives.clone(), strs(&["cleave"])].concat(), "an actives edit pins the shown actives");
        let ordered = t.after_drop(&d, "order.assault.1", "order.assault.0").unwrap();
        assert_eq!(ordered.active, t.auto_actives, "the order editor pins the actives its entries need");
        assert!(t.slot(&d, "passive", "p2").unwrap_err().contains("full"));
        assert!(t.slot(&d, "passive", "k1").is_err(), "a keystone is not a passive");
        assert!(t.slot(&d, "active", "nope").is_err(), "not owned");
        assert_eq!(t.slot(&d, "passive", "p1").unwrap_err(), "Already slotted.");
        let only_passive = Deck { passive: strs(&["p1"]), ..Default::default() };
        assert_eq!(t.shown(&only_passive).active, t.auto_actives);
    }

    /// D6 "filled by click or drag like today's slots": a bucket takes its own kind only; a dragged owned entry replaces
    /// a filled slot, a slotted one swaps or moves; a slot dropped on the list comes out; the last active stays.
    #[test]
    fn a_deck_bucket_takes_its_own_kind_and_slots_swap_replace_or_come_out() {
        let t = terms();
        let empty = Deck::default();
        assert!(t.after_drop(&empty, "deck.own.passive.p1", "deck.active.0").unwrap_err().contains("active skills only"));
        assert!(t.after_drop(&empty, "deck.active.0", "deck.keystone.0").unwrap_err().contains("keystones only"));
        assert_eq!(t.after_drop(&empty, "deck.own.active.lunge", "deck.active.1").unwrap().active, strs(&["cleave", "lunge"]), "replaces");
        assert_eq!(t.after_drop(&empty, "deck.active.0", "deck.active.1").unwrap().active, strs(&["wall", "cleave"]), "swaps");
        assert_eq!(t.after_drop(&empty, "deck.own.active.wall", "deck.active.0").unwrap().active, strs(&["wall", "cleave"]), "a slotted one moves from its slot");
        let one = t.after_drop(&empty, "deck.active.0", "deck.list").unwrap();
        assert_eq!(one.active, strs(&["wall"]));
        assert!(t.after_drop(&one, "deck.active.0", "deck.list").unwrap_err().contains("at least one"));
        assert!(t.unslot(&one, "active", 0).is_err());
        let p = t.after_drop(&empty, "deck.own.passive.p2", "deck.passive.0").unwrap();
        assert_eq!(p.passive, strs(&["p2"]));
        assert!(t.after_drop(&p, "deck.passive.0", "deck.list").unwrap().passive.is_empty());
        assert!(t.after_drop(&p, "deck.passive.1", "deck.list").is_err(), "an empty slot");
    }

    /// D6 order editor and RULESET1_INTENT FU4: the auto order is the deck's actives of the intent in slot order, then
    /// the basics of the intent; a drag reorders within one intent and writes that intent's list only; a new active
    /// joins a written list at its end, a removed one leaves it; Auto order clears the written lists only.
    #[test]
    fn the_order_editor_reorders_within_an_intent_and_follows_the_slots() {
        let t = terms();
        let empty = Deck::default();
        assert_eq!((t.order(&t.auto, "assault"), t.order(&t.auto, "guard")), (strs(&["cleave", "strike"]), strs(&["wall", "hold"])));
        let d = t.after_drop(&empty, "order.assault.1", "order.assault.0").unwrap();
        assert_eq!(d.order.get("assault"), Some(&strs(&["strike", "cleave"])));
        assert!(!d.order.contains_key("guard"), "the other intents stay automatic");
        assert_eq!(t.order(&d, "assault"), strs(&["strike", "cleave"]));
        assert!(t.after_drop(&d, "order.assault.0", "order.guard.0").unwrap_err().contains("own order"));
        let swapped = t.after_drop(&d, "deck.own.active.lunge", "deck.active.0").unwrap();
        assert_eq!(swapped.order.get("assault"), Some(&strs(&["strike", "lunge"])), "cleave left the written order, lunge joined its end");
        let d2 = t.after_drop(&empty, "order.guard.1", "order.guard.0").unwrap();
        let gone = t.after_drop(&d2, "deck.active.1", "deck.list").unwrap();
        assert_eq!(gone.order.get("guard"), Some(&strs(&["hold"])), "wall left; the basic stays");
        let (mut cx, member) = deck_cx(true);
        let mut c = Character::new(&cx, &member, "skills");
        c.load_skills(&cx);
        c.terms = Some(t.clone());
        c.deck = d.clone();
        c.act(&mut cx, PAct::OrderAuto);
        assert!(c.deck.order.is_empty() && c.deck.active == d.active, "Auto order clears the written orders only");
    }

    /// INPUT1 FL1, FL3: a follow-up edit pins the deck as it plays; a list takes skills of the opener's intent in the
    /// deck (the opener may stand in its own list), reorders within itself, loses an entry or empties ("Use the order");
    /// an actives edit that removes a family takes it out of every list and drops its own list.
    #[test]
    fn follow_up_lists_take_the_openers_intent_and_follow_the_slots() {
        let t = terms();
        let empty = Deck::default();
        let d = t.follow_add(&empty, "cleave", "strike", None).unwrap();
        assert_eq!(d.active, t.auto.active, "a follow-up edit pins the automatic actives");
        assert_eq!(d.follow_ups.get("cleave"), Some(&strs(&["strike"])));
        let d2 = t.follow_add(&d, "cleave", "cleave", None).unwrap();
        assert_eq!(t.follow_list(&d2, "cleave"), strs(&["strike", "cleave"]), "the opener in its own list");
        assert_eq!(t.follow_candidates(&d, "cleave"), strs(&["cleave"]), "the intent's actives and basics not yet listed");
        assert!(t.follow_add(&d, "cleave", "wall", None).unwrap_err().contains("is Guard, not Assault"));
        // TERMS1 TU5: the refusal names the intents through the catalog's terms
        let mut renamed = t.clone();
        renamed.intent_names = intent_names(&emberwake_data::Catalog::from_value(&json!({"terms": [{"id": "intent_assault", "name": "Onslaught", "origin": "test"}]})));
        assert!(renamed.follow_add(&d, "cleave", "wall", None).unwrap_err().contains("is Guard, not Onslaught"));
        assert!(t.follow_add(&d, "cleave", "lunge", None).unwrap_err().contains("not in the deck"));
        assert!(t.follow_add(&d, "lunge", "strike", None).unwrap_err().contains("not an opener"));
        // drag: reorder, add at a place, never across lists
        assert_eq!(t.follow_list(&t.after_drop(&d2, "follow.cleave.1", "follow.cleave.0").unwrap(), "cleave"), strs(&["cleave", "strike"]));
        assert_eq!(t.follow_list(&t.after_drop(&d, "follow.add.cleave.cleave", "follow.cleave.0").unwrap(), "cleave"), strs(&["cleave", "strike"]));
        assert_eq!(t.follow_list(&t.after_drop(&d, "follow.add.cleave.cleave", "follow.cleave.1").unwrap(), "cleave"), strs(&["strike", "cleave"]), "the end place");
        let w = t.follow_add(&d2, "wall", "hold", None).unwrap();
        assert!(t.after_drop(&w, "follow.cleave.0", "follow.wall.0").unwrap_err().contains("own follow-ups"));
        assert!(t.after_drop(&w, "follow.add.cleave.strike", "order.assault.0").is_err());
        // remove, clear
        assert_eq!(t.follow_list(&t.follow_remove(&d2, "cleave", 0).unwrap(), "cleave"), strs(&["cleave"]));
        assert!(!t.follow_remove(&d, "cleave", 0).unwrap().follow_ups.contains_key("cleave"), "the last one out: no list");
        let cleared = t.follow_clear(&w, "cleave").unwrap();
        assert!(!cleared.follow_ups.contains_key("cleave") && cleared.follow_ups.contains_key("wall"), "only that opener's list");
        assert!(t.follow_clear(&cleared, "cleave").is_err(), "nothing to clear");
        // an active that leaves the deck leaves every list and drops its own
        let two = t.after_drop(&empty, "deck.own.active.lunge", "deck.active.1").unwrap();
        assert_eq!(two.active, strs(&["cleave", "lunge"]));
        let lists = t.follow_add(&t.follow_add(&t.follow_add(&two, "lunge", "cleave", None).unwrap(), "lunge", "strike", None).unwrap(), "cleave", "lunge", None).unwrap();
        let gone = t.unslot(&lists, "active", 0).unwrap();
        assert!(!gone.follow_ups.contains_key("cleave"), "cleave's own list is dropped");
        assert_eq!(gone.follow_ups.get("lunge"), Some(&strs(&["strike"])), "cleave left lunge's list");
        let back = t.after_drop(&lists, "deck.own.active.wall", "deck.active.1").unwrap();
        assert!(!back.follow_ups.contains_key("lunge") && back.follow_ups.get("cleave").is_none(), "replacing lunge drops its list and takes it out of cleave's: {back:?}");
    }

    /// FL3 on the Skills tab (shipped data, ids picked by rule): an order entry's toggle opens its list under it; a click
    /// adds a skill of the intent, the entry shows "+", a right click takes an entry out, "Use the order" empties the
    /// list; the editor fits the popup; Confirm saves a deck the member's validation accepts.
    #[test]
    fn the_follow_up_editor_opens_under_its_entry_and_saves_a_valid_list() {
        let (mut cx, member) = deck_cx(true);
        let mut g = crate::hud::hud_tests::gfx();
        let mut c = Character::new(&cx, &member, "skills");
        c.act(&mut cx, PAct::DeckView("order"));
        c.draw(&mut cx, &mut g, (-500, -500), true);
        let t = c.terms.clone().unwrap();
        let shown = t.shown(&c.deck);
        let intent = t.intents.iter().find(|i| t.order(&shown, i).len() > 1).or_else(|| t.intents.iter().find(|i| !t.order(&shown, i).is_empty())).cloned().expect("an intent with an order");
        let order = t.order(&shown, &intent);
        let op = order[0].clone();
        assert!(c.w.iter().any(|w| w.id == format!("skills.follow.{op}")), "every order entry has its toggle");
        assert!(!c.w.iter().any(|w| w.id == format!("skills.follow.clear.{op}")), "closed until toggled");
        c.act(&mut cx, PAct::FollowOpen(op.clone()));
        c.draw(&mut cx, &mut g, (-500, -500), true);
        let ids: Vec<String> = c.w.iter().map(|w| w.id.clone()).collect();
        assert!(ids.contains(&format!("skills.follow.clear.{op}")) && ids.contains(&format!("skills.follow.{op}.end")), "{ids:?}");
        for f in &order {
            assert!(ids.contains(&format!("skills.follow.add.{op}.{f}")), "{f} can be added");
        }
        let entry = rect_of(&c, &format!("skills.order.{intent}.0"));
        assert!(rect_of(&c, &format!("skills.follow.clear.{op}")).y > entry.y, "the list opens under its entry");
        assert_laid_out(&c, "follow-up editor");
        let last = order.last().unwrap().clone();
        c.act(&mut cx, PAct::FollowAdd(op.clone(), last.clone()));
        assert_eq!(c.deck.follow_ups.get(&op), Some(&vec![last.clone()]));
        let recs = crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        assert!(recs.iter().any(|r| r.text == "+"), "a set list marks its entry");
        assert!(c.w.iter().any(|w| w.id == format!("skills.follow.{op}.0")));
        if order.len() > 1 {
            c.act(&mut cx, PAct::FollowAdd(op.clone(), order[0].clone()));
            assert!(c.can_drop(&cx, &format!("follow.{op}.1"), &format!("follow.{op}.0")));
            assert_eq!(t.follow_list(&c.deck, &op), [last.clone(), order[0].clone()], "added at the end");
            c.accept_drop(&mut cx, &format!("follow.{op}.1"), &format!("follow.{op}.0"));
            assert_eq!(t.follow_list(&c.deck, &op), [order[0].clone(), last.clone()], "a drag reorders");
        }
        // a right click on the first entry takes it out
        c.draw(&mut cx, &mut g, (-500, -500), true);
        let n = t.follow_list(&c.deck, &op).len();
        let r = rect_of(&c, &format!("skills.follow.{op}.0"));
        c.mouse = (r.x + 2, r.y + 2);
        c.back(&mut cx);
        assert_eq!(t.follow_list(&c.deck, &op).len(), n - 1);
        assert!(cx.nav.is_empty(), "the popup stays open");
        c.act(&mut cx, PAct::FollowAdd(op.clone(), op.clone()));
        let draft = c.deck.clone();
        c.act(&mut cx, PAct::ConfirmSkills);
        assert!(cx.notice.is_empty(), "{:?}", cx.notice);
        let m = cx.gs().party.member(&member).unwrap().clone();
        assert_eq!(m.deck, draft);
        assert!(m.validate(&cx.data).is_empty(), "{:?}", m.validate(&cx.data));
        c.act(&mut cx, PAct::FollowClear(op.clone()));
        assert!(!c.deck.follow_ups.contains_key(&op), "Use the order empties the list");
    }

    /// A game on the shipped data in a world that plays under the deck rule (`deck` true) or without it, and its first
    /// member.
    pub(super) fn deck_cx(deck: bool) -> (Cx, String) {
        // The test bed (decision "Ashlands is a test bed"), by name: a pick by rule follows whichever world sorts first,
        // and sunk_ward's empty class paths leave a member no actives. It plays classic, so the deck case gives this
        // test's own copy of its manifest the timeline row.
        const WORLD: &str = "ashlands";
        let mut cx = crate::hud::hud_tests::game_cx();
        if deck {
            let manifest = &mut std::sync::Arc::get_mut(&mut cx.app.data).expect("this test's own data").catalogs.worlds.get_mut(WORLD).expect("the world").manifest;
            manifest.insert("ruleset".into(), json!(emberwake_rules::ruleset::TIMELINE));
        }
        assert_eq!(emberwake_rules::DeckRule::of(&cx.data.ruleset(WORLD)).is_some(), deck, "{WORLD} under the wanted rule");
        cx.gs_mut().world_id = WORLD.into();
        let member = cx.gs().party.members[0].id.clone();
        (cx, member)
    }

    fn rect_of(c: &Character, id: &str) -> Rect {
        c.w.iter().find(|w| w.id == id).unwrap_or_else(|| panic!("widget {id}")).rect
    }

    /// Every `skills.` widget but the owned-list panel sits inside the popup (above the detail pane, the bottom buttons
    /// aside), none overlapping.
    fn assert_laid_out(c: &Character, what: &str) {
        let ws: Vec<(String, Rect)> = c.w.iter().filter(|w| w.id.starts_with("skills.") && w.id != "skills.list").map(|w| (w.id.clone(), w.rect)).collect();
        for (i, (id, r)) in ws.iter().enumerate() {
            let below = id == "skills.reset" || id == "skills.default" || id == "skills.confirm";
            assert!(r.x >= 25 && r.x + r.w <= 615 && r.y >= 96 && (below || r.y + r.h <= 275), "{what}: {id} {r:?} inside the popup, above the detail pane");
            for (other, o) in &ws[i + 1..] {
                let x = r.intersect(*o);
                assert!(x.w == 0 || x.h == 0, "{what}: {id} {r:?} overlaps {other} {o:?}");
            }
        }
    }

    /// "The classic ruleset shows today's screen unchanged": five class and three extra slots, no deck bucket.
    #[test]
    fn classic_keeps_the_skills_tab_of_today() {
        let (mut cx, member) = deck_cx(false);
        let mut c = Character::new(&cx, &member, "skills");
        c.draw(&mut cx, &mut crate::hud::hud_tests::gfx(), (-500, -500), true);
        assert!(c.terms.is_none());
        let ids: Vec<&str> = c.w.iter().map(|w| w.id.as_str()).collect();
        for i in 0..emberwake_rules::stats::MAX_CLASS_SLOTS {
            assert!(ids.contains(&format!("skills.class.{i}").as_str()));
        }
        assert!(!ids.iter().any(|id| id.starts_with("skills.active.") || id.starts_with("skills.basic.") || id.starts_with("skills.view.")));
        assert!(c.state(&cx).get("deck").is_none());
    }

    /// D6: under the deck rule the tab shows a bucket per slot kind with the ruleset's slot counts, a read-only chip per
    /// basic and, on the right, the owned list or one order list per intent; everything fits the popup.
    #[test]
    fn under_the_deck_rule_the_skills_tab_shows_buckets_basics_and_the_order_editor() {
        let (mut cx, member) = deck_cx(true);
        let rule = emberwake_rules::DeckRule::of(&cx.data.ruleset(&cx.gs().world_id)).unwrap();
        let mut c = Character::new(&cx, &member, "skills");
        c.draw(&mut cx, &mut crate::hud::hud_tests::gfx(), (-500, -500), true);
        let t = c.terms.clone().expect("deck terms under the deck rule");
        assert_eq!(t.slots, rule.slots);
        let ids: Vec<String> = c.w.iter().map(|w| w.id.clone()).collect();
        for (kind, _, _) in DECK_KINDS {
            assert_eq!(ids.iter().filter(|id| id.starts_with(&format!("skills.{kind}."))).count(), t.cap(kind), "{kind}: one widget per slot");
        }
        assert!(!t.basics.is_empty());
        for b in &t.basics {
            assert!(ids.contains(&format!("skills.basic.{b}")), "basic {b}");
            assert!(!t.actives.contains(b), "a basic is never an active");
        }
        let shown = t.shown(&c.deck);
        assert_eq!(c.state(&cx)["deck_shown"]["active"], json!(shown.active));
        assert!(shown.active.len() <= t.cap("active") && !shown.active.is_empty());
        assert_laid_out(&c, "owned view");
        c.act(&mut cx, PAct::DeckView("order"));
        c.draw(&mut cx, &mut crate::hud::hud_tests::gfx(), (-500, -500), true);
        for intent in &t.intents {
            assert!(c.w.iter().any(|w| w.id == format!("skills.order.{intent}")), "{intent}");
            let n = c.w.iter().filter(|w| w.id.starts_with(&format!("skills.order.{intent}."))).count();
            assert_eq!(n, t.order(&shown, intent).len(), "{intent}: one entry per skill of its order");
        }
        assert_laid_out(&c, "order view");
    }

    /// U3.2-S4 (OFFHAND1): a worn item's skill shows read-only under the basics (open while worn, no slot), never among
    /// the actives, and goes when the item comes off. The skill effect is test-only, on this test's own data.
    #[test]
    fn under_the_deck_rule_a_worn_items_skill_shows_read_only_and_takes_no_slot() {
        let (mut cx, member) = deck_cx(true);
        let world = cx.gs().world_id.clone();
        let m = cx.gs().party.member(&member).unwrap().clone();
        let owned = m.owned_families_anywhere(&cx.data);
        let base = progression::build_with(&cx.data, &m, &world, false).map(|b| b.unit);
        let skill = cx.data.cat.skills.iter().find(|s| s.tier == 1 && !s.basic && !s.system && !owned.contains(&s.family_id().to_string()) && !base.as_ref().is_some_and(|u| u.owns_skill(&cx.data.cat, &s.id))).map(|s| s.id.clone()).expect("a skill the member does not own");
        let mut rings: Vec<String> = cx.data.cat.items.iter().filter(|(_, i)| i.item_type == "ACCESSORY").map(|(id, _)| id.clone()).collect();
        rings.sort();
        let ring = rings[0].clone();
        let data = std::sync::Arc::get_mut(&mut cx.app.data).expect("this test's own data");
        std::sync::Arc::make_mut(&mut data.cat).items.get_mut(&ring).unwrap().effects.push(json!({"type": "skill", "skill": skill}));
        assert!(std::sync::Arc::ptr_eq(&cx.data.cat, cx.data.cat_in(&world)), "{world} builds with the base catalog");
        cx.gs_mut().party.member_mut(&member).unwrap().equipment.insert("accessory_1".into(), ring);
        let mut c = Character::new(&cx, &member, "skills");
        c.draw(&mut cx, &mut crate::hud::hud_tests::gfx(), (-500, -500), true);
        let t = c.terms.clone().expect("deck terms");
        // the worn rows close the owned list, which scrolls past its 7 rows when the member owns more: scroll to the end
        // (draw clamps it) so the check holds for any owned count
        c.scroll = usize::MAX;
        c.draw(&mut cx, &mut crate::hud::hud_tests::gfx(), (-500, -500), true);
        assert!(c.w.iter().any(|w| w.id == format!("skills.worn.{skill}")), "the worn skill shows");
        assert!(!t.shown(&c.deck).active.iter().any(|f| f == cx.data.cat.family_of(&skill)), "it takes no active slot");
        assert_laid_out(&c, "worn skills");
        cx.gs_mut().party.member_mut(&member).unwrap().equipment.shift_remove("accessory_1");
        let mut c = Character::new(&cx, &member, "skills");
        c.draw(&mut cx, &mut crate::hud::hud_tests::gfx(), (-500, -500), true);
        assert!(!c.w.iter().any(|w| w.id == format!("skills.worn.{skill}")), "gone with the item");
    }

    /// AUDIT-05 (OFFHAND1) on the classic Skills tab: a worn item's skill closes the owned list read-only (open while
    /// worn, no slot) and goes when the item comes off. The skill effect is test-only, on this test's own data.
    #[test]
    fn the_classic_skills_tab_shows_a_worn_items_skill_read_only() {
        let (mut cx, member) = deck_cx(false);
        let m = cx.gs().party.member(&member).unwrap().clone();
        let owned = m.owned_families_anywhere(&cx.data);
        let base = progression::build_with(&cx.data, &m, &cx.gs().world_id, false).map(|b| b.unit);
        let skill = cx.data.cat.skills.iter().find(|s| s.tier == 1 && !s.basic && !s.system && !owned.contains(&s.family_id().to_string()) && !base.as_ref().is_some_and(|u| u.owns_skill(&cx.data.cat, &s.id))).map(|s| s.id.clone()).expect("a skill the member does not own");
        let mut rings: Vec<String> = cx.data.cat.items.iter().filter(|(_, i)| i.item_type == "ACCESSORY").map(|(id, _)| id.clone()).collect();
        rings.sort();
        let ring = rings[0].clone();
        let data = std::sync::Arc::get_mut(&mut cx.app.data).expect("this test's own data");
        std::sync::Arc::make_mut(&mut data.cat).items.get_mut(&ring).unwrap().effects.push(json!({"type": "skill", "skill": skill}));
        cx.gs_mut().party.member_mut(&member).unwrap().equipment.insert("accessory_1".into(), ring);
        let mut c = Character::new(&cx, &member, "skills");
        // the worn rows close the list: scroll to its end (clamped to the last page)
        c.scroll = usize::MAX;
        c.draw(&mut cx, &mut crate::hud::hud_tests::gfx(), (-500, -500), true);
        assert!(c.terms.is_none(), "classic");
        assert!(c.w.iter().any(|w| w.id == format!("skills.worn.{skill}")), "the worn skill shows");
        let worn = c.w.iter().find(|w| w.id == format!("skills.slot.worn.{skill}")).expect("its Worn chip");
        assert!(!worn.enabled, "read-only: no slot");
        let r = rect_of(&c, &format!("skills.worn.{skill}"));
        assert!(r.x >= 310 && r.x + r.w <= 604 && r.y >= 114 && r.y + r.h <= 272, "inside the owned list: {r:?}");
        cx.gs_mut().party.member_mut(&member).unwrap().equipment.shift_remove("accessory_1");
        let mut c = Character::new(&cx, &member, "skills");
        c.scroll = usize::MAX;
        c.draw(&mut cx, &mut crate::hud::hud_tests::gfx(), (-500, -500), true);
        assert!(!c.w.iter().any(|w| w.id == format!("skills.worn.{skill}")), "gone with the item");
    }

    /// AUDIT-05: a derived-stat breakdown names a worn item's stat effect by its item (its tier, its family mastery),
    /// never the raw `gear_effect` source; the bare kind reads as worn item effects.
    #[test]
    fn a_breakdown_names_the_item_behind_a_worn_stat_effect() {
        let cx = crate::hud::hud_tests::game_cx();
        let cat = &cx.data.cat;
        let mut ids: Vec<&String> = cat.items.keys().collect();
        ids.sort();
        let (id, name) = (ids[0].clone(), cat.items[ids[0]].name.clone());
        let src = |grant: &str| emberwake_rules::unit::gear_effect_source(grant);
        assert_eq!(source_name(cat, &src(&format!("gear:{id}"))), name);
        assert_eq!(source_name(cat, &src(&format!("gear:{id}:tier2"))), format!("{name} II"));
        assert_eq!(source_name(cat, &src(&format!("gear:{id}:mastery"))), format!("{name} mastery"));
        assert_eq!(source_name(cat, GEAR_EFFECT_SOURCE), "Worn item effects");
        for grant in [format!("gear:{id}"), format!("gear:{id}:tier2"), format!("gear:{id}:mastery")] {
            assert!(!source_name(cat, &src(&grant)).contains(GEAR_EFFECT_SOURCE), "{grant}");
        }
    }

    /// PR7-41 (PT-28): the Passives and Keystone headers say where they come from, the keystone with the level it opens
    /// at (`progression::keystone_level`); an empty keystone slot below that level says so on its card.
    #[test]
    fn the_deck_buckets_say_where_passives_and_the_keystone_come_from() {
        use progression::KeystoneSource;
        assert_eq!(deck_source_hint("keystone", 3, 6, None), "Opens at level 6");
        assert_eq!(deck_source_hint("keystone", 6, 6, None), "Class keystone, from level 6");
        // HITCALC1 (PR7-45): the header names the slotted keystone's source
        assert_eq!(deck_source_hint("keystone", 6, 6, Some(KeystoneSource::Class)), "Class keystone, from level 6");
        assert_eq!(deck_source_hint("keystone", 6, 6, Some(KeystoneSource::Deck)), "Deck keystone, from level 6");
        assert_eq!(deck_source_hint("keystone", 3, 6, Some(KeystoneSource::Graft)), "Graft keystone", "a graft holds the slot below the level");
        assert!(deck_source_hint("passive", 1, 6, None).contains("deck"));
        let (mut cx, member) = deck_cx(true);
        let m = cx.gs().party.member(&member).unwrap().clone();
        let (level, key_level) = (m.level(&cx.data) as i32, progression::keystone_level(&cx.data, &m));
        let mut c = Character::new(&cx, &member, "skills");
        c.draw(&mut cx, &mut crate::hud::hud_tests::gfx(), (-500, -500), true);
        let slot = c.w.iter().find(|w| w.id == "skills.keystone.0").expect("the keystone slot");
        if level < key_level && slot.text == "Empty" {
            assert!(slot.tip.iter().any(|t| t.0.contains(&format!("opens at level {key_level}"))), "{:?}", slot.tip);
        }
    }

    /// D3-D6 end to end: the member owns a slottable passive and keystone (shipped rows picked by `slot`); slotting
    /// one, reordering an intent and Confirm save a deck the member's validation accepts; the battle build applies a
    /// slottable passive only while slotted; a right click on a filled slot takes it out.
    #[test]
    fn a_confirmed_deck_is_valid_and_slots_its_passives_in_battle() {
        let (mut cx, member) = deck_cx(true);
        let pick = |slot: &str| cx.data.cat.passives.values().filter(|p| p.slot == slot).map(|p| p.id.clone()).min().unwrap_or_else(|| panic!("a {slot} passive"));
        let (passive, keystone) = (pick("passive"), pick("keystone"));
        cx.gs_mut().party.member_mut(&member).unwrap().passives.extend([passive.clone(), keystone.clone()]);
        let mut c = Character::new(&cx, &member, "skills");
        c.draw(&mut cx, &mut crate::hud::hud_tests::gfx(), (-500, -500), true);
        assert!(!c.has_draft(&cx));
        c.act(&mut cx, PAct::DeckSlot("passive", passive.clone()));
        assert_eq!(c.deck.passive, [passive.clone()]);
        let t = c.terms.clone().unwrap();
        let shown = t.shown(&c.deck);
        if let Some(intent) = t.intents.iter().find(|i| t.order(&shown, i).len() > 1).cloned() {
            let before = t.order(&shown, &intent);
            c.act(&mut cx, PAct::OrderUp(intent.clone(), 1));
            let want: Vec<String> = [before[1].clone(), before[0].clone()].into_iter().chain(before[2..].iter().cloned()).collect();
            assert_eq!(t.order(&c.deck, &intent), want);
        }
        assert!(c.has_draft(&cx));
        let draft = c.deck.clone();
        c.act(&mut cx, PAct::ConfirmSkills);
        assert!(cx.notice.is_empty() && cx.nav.is_empty(), "{:?}", cx.notice);
        let m = cx.gs().party.member(&member).unwrap().clone();
        assert_eq!(m.deck, draft);
        assert!(m.validate(&cx.data).is_empty(), "{:?}", m.validate(&cx.data));
        let rule = emberwake_rules::DeckRule::of(&cx.data.ruleset(&cx.gs().world_id)).unwrap();
        let u = progression::build_in(&cx.data, &m, "", Some(&rule)).unwrap().unit;
        assert!(u.passives.contains(&passive) && !u.passives.contains(&keystone), "only the slotted passive applies");
        assert_eq!(u.active_families(), draft.active);
        let back = UnitState::from_dict(m.to_value().as_object().unwrap());
        assert_eq!(back.deck, draft, "the saved form reads back the same deck");
        // a right click on the filled passive slot takes it out; the popup stays open
        c.draw(&mut cx, &mut crate::hud::hud_tests::gfx(), (-500, -500), true);
        let r = rect_of(&c, "skills.passive.0");
        c.mouse = (r.x + 2, r.y + 2);
        c.back(&mut cx);
        assert!(c.deck.passive.is_empty() && cx.nav.is_empty());
        c.act(&mut cx, PAct::UseDefault);
        assert!(c.deck.is_empty() && c.has_draft(&cx));
    }

    /// TEXTFIT1 on the deck view: at every text size no text leaves the canvas, overlaps another or runs out of its
    /// control, in both right-hand views (`text_fit` shortening a long description is allowed, as on today's tab).
    #[test]
    fn the_deck_view_reads_clean_at_every_text_size() {
        let (mut cx, member) = deck_cx(true);
        let mut g = crate::hud::hud_tests::gfx();
        let mut c = Character::new(&cx, &member, "skills");
        for view in ["owned", "order", "follow"] {
            if view == "follow" {
                // INPUT1 FL3: the follow-up editor open under the first entry of the longest order, a list set
                let t = c.terms.clone().unwrap();
                let shown = t.shown(&c.deck);
                let order = t.intents.iter().map(|i| t.order(&shown, i)).max_by_key(Vec::len).unwrap_or_default();
                let op = order.first().cloned().expect("an order entry");
                c.act(&mut cx, PAct::FollowAdd(op.clone(), order.last().cloned().unwrap()));
                c.act(&mut cx, PAct::FollowOpen(op));
            } else {
                c.act(&mut cx, PAct::DeckView(view));
            }
            for (size, scale) in aegis_ui::screen::TEXT_SIZES {
                let recs = crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, scale as f32);
                let boxes: Vec<(String, f32, f32, f32, f32)> = c.w.iter().map(|w| (w.id.clone(), w.rect.x as f32, w.rect.y as f32, w.rect.w as f32, w.rect.h as f32)).collect();
                let v = aegis_ui::text_audit::issues(&recs, W as f32, H as f32, &boxes);
                for k in ["edge", "overlap", "spill"] {
                    assert_eq!(v["counts"][k], json!(0), "{view} at {size}: {v}");
                }
            }
        }
    }

    /// ROSTER1-U on the Stats tab: a classic world shows no bunk chip and no wounded mark; with a roster block the chip
    /// reads "Bunks used/cap" and a wounded member shows its mark with the HP it takes the field with (W2, the cut max);
    /// the tab reads clean at every text size.
    #[test]
    fn the_stats_tab_marks_the_wounded_and_counts_the_bunks() {
        let mut cx = crate::hud::hud_tests::game_cx();
        let member = cx.gs().party.members[0].id.clone();
        let mut g = crate::hud::hud_tests::gfx();
        let mut c = Character::new(&cx, &member, "stats");
        let texts = |recs: &[aegis_ui::painter::TextRec]| recs.iter().map(|r| r.text.clone()).collect::<Vec<String>>();
        let t = texts(&crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0));
        assert!(!t.iter().any(|x| x.starts_with("Bunks") || x == "Wounded"), "classic: {t:?}");
        assert!(!c.w.iter().any(|w| w.id == "stats.wounded"));
        let max = cx.gs().party.roster.party_max;
        cx.gs_mut().party.roster = emberwake_world::state::RosterCaps { party_max: max, manifest: emberwake_data::RosterManifest::from_obj(json!({"bunks": 6}).as_object().unwrap()), ..Default::default() };
        cx.gs_mut().party.member_mut(&member).unwrap().add_condition(emberwake_world::roster::WOUNDED);
        let (hp, field, wounded) = crate::hub::field_hp(&cx, cx.gs().party.member(&member).unwrap());
        assert!(wounded && hp <= field);
        let t = texts(&crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0));
        assert!(t.contains(&format!("Bunks {}/6", cx.gs().party.members.len())), "{t:?}");
        assert!(t.contains(&"Wounded".to_string()) && t.contains(&format!("field HP {hp} / {field}")), "{t:?}");
        assert!(c.w.iter().any(|w| w.id == "stats.wounded"));
        for (size, scale) in aegis_ui::screen::TEXT_SIZES {
            let recs = crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, scale as f32);
            let boxes: Vec<(String, f32, f32, f32, f32)> = c.w.iter().map(|w| (w.id.clone(), w.rect.x as f32, w.rect.y as f32, w.rect.w as f32, w.rect.h as f32)).collect();
            let v = aegis_ui::text_audit::issues(&recs, W as f32, H as f32, &boxes);
            for k in ["edge", "overlap", "spill"] {
                assert_eq!(v["counts"][k], json!(0), "stats tab at {size}: {v}");
            }
        }
    }
}

/// PORTRAITFX1-R (docs/specs/PORTRAITFX1.md 6.2 row 2, PORTRAITFX1_TASKS 1.6 R1-R3): the Character screen's portrait.
#[cfg(test)]
mod portrait_tests {
    use super::*;
    use crate::hud::hud_tests::{frame, game_cx, gfx};
    use crate::portraits::tests::{roster_cx, row};
    use aegis_ui::fx::Clock;
    use rpgkit_ui::portrait_fx::EASE_MS;
    use aegis_ui::screen::TEXT_SIZES;

    /// The shown member's portrait rect.
    fn portrait_rect(c: &Character) -> Rect {
        c.w.iter().find(|w| w.id == "character.portrait").expect("the portrait's widget").rect
    }

    /// R1 and R3: on every tab at every text size the portrait is 48 px inside the frame at its top-left (left of the
    /// member picker), overlaps no widget and no text, draws the member's file; the screen reads clean (TEXTFIT1).
    #[test]
    fn r1_r3_the_member_portrait_sits_clear_on_every_tab() {
        let mut cx = roster_cx(game_cx(), "party_r1", Vec::new(), [200, 80, 40]);
        let member = cx.gs().party.members[0].id.clone();
        let fr = Rect::new(16, 16, 608, 328);
        let mut g = gfx();
        for (tab, _) in TABS {
            let mut c = Character::new(&cx, &member, tab);
            for (size, scale) in TEXT_SIZES {
                let recs = frame(&mut c, &mut cx, &mut g, scale as f32);
                let pr = portrait_rect(&c);
                assert_eq!((pr.w, pr.h), (PORTRAIT, PORTRAIT), "{tab} at {size}");
                assert!(pr.x > fr.x && pr.y > fr.y + 24 && pr.x + pr.w < fr.x + fr.w && pr.y + pr.h < fr.y + fr.h, "{tab} at {size}: {pr:?} inside the frame, below its title");
                let picker = c.w.iter().find(|w| w.id == "character.member").expect("the picker").rect;
                assert!(pr.x + pr.w < picker.x, "{tab} at {size}: left of the member picker");
                for w in c.w.iter().filter(|w| w.id != "character.portrait") {
                    let x = pr.intersect(w.rect);
                    assert!(x.w <= 0 || x.h <= 0, "{tab} at {size}: the portrait {pr:?} overlaps {} {:?}", w.id, w.rect);
                }
                let on = recs.iter().find(|r| !r.clipped && r.x < (pr.x + pr.w) as f32 && r.x + r.w > pr.x as f32 && r.y < (pr.y + pr.h) as f32 && r.y + r.h > pr.y as f32);
                assert!(on.is_none(), "{tab} at {size}: text on the portrait: {:?}", on.map(|r| &r.text));
                assert!(c.faces.get(&format!("member:{member}")).and_then(|f| f.composed()).is_some(), "{tab} at {size}: the member's file drew");
                let boxes: Vec<(String, f32, f32, f32, f32)> = c.w.iter().map(|w| (w.id.clone(), w.rect.x as f32, w.rect.y as f32, w.rect.w as f32, w.rect.h as f32)).collect();
                let v = aegis_ui::text_audit::issues(&recs, W as f32, H as f32, &boxes);
                for k in ["edge", "overlap", "spill"] {
                    assert_eq!(v["counts"][k], json!(0), "{tab} at {size}: {v}");
                }
            }
        }
    }

    /// R2: a wounded member's portrait holds the `wounded` row's desaturate 0.35; E draws the next member's portrait (not
    /// wounded: no desaturate) and the old one's `PortraitFx` is dropped at the next frame; Q goes back. The screen's
    /// `state` lists only the shown member's portrait.
    #[test]
    fn r2_a_wounded_member_desaturates_and_cycling_drops_the_old_portrait() {
        let rows = vec![row(json!({"id": "wounded", "trigger": "condition", "condition": "wounded", "effect": "desaturate", "intensity": 0.35}))];
        let mut cx = game_cx();
        let mut copy = cx.gs().party.members[0].clone();
        copy.id = "test_member_r2".into();
        cx.gs_mut().party.members.push(copy);
        let mut cx = roster_cx(cx, "party_r2", rows, [200, 80, 40]);
        let first = cx.gs().party.members[0].id.clone();
        cx.gs_mut().party.member_mut(&first).unwrap().add_condition(emberwake_world::roster::WOUNDED);
        let mut g = gfx();
        let mut c = Character::new(&cx, &first, "stats");
        let mut draw_at = |c: &mut Character, cx: &mut Cx, t: u64| {
            c.faces.clock = Clock { ms: t as f64, hold: 0.0 };
            frame(c, cx, &mut g, 1.0);
        };
        for t in [1000, 1000 + EASE_MS] {
            draw_at(&mut c, &mut cx, t);
        }
        let now = c.faces.now();
        let key = format!("member:{first}");
        assert!(c.faces.get(&key).and_then(|f| f.level("desaturate", now)).is_some_and(|l| (l.i - 0.35).abs() < 1e-3), "wounded: desaturate 0.35");
        c.key(&mut cx, Key::Char('e'));
        let next = c.member.clone();
        assert_ne!(next, first, "E shows the next member");
        for t in [2000, 2000 + EASE_MS] {
            draw_at(&mut c, &mut cx, t);
        }
        let now = c.faces.now();
        let next_key = format!("member:{next}");
        assert!(c.faces.get(&next_key).is_some_and(|f| f.composed().is_some() && f.level("desaturate", now).is_none()), "the new member's portrait, not wounded");
        assert!(c.faces.get(&key).is_none(), "the old member's portrait is dropped");
        let listed: Vec<Value> = c.state(&cx)["portraits"].as_array().cloned().unwrap_or_default();
        assert!(listed.len() == 1 && listed[0]["key"] == json!(next_key), "{listed:?}");
        c.key(&mut cx, Key::Char('q'));
        draw_at(&mut c, &mut cx, 3000);
        assert_eq!(c.member, first, "Q goes back");
        assert!(c.faces.get(&key).is_some(), "the first member's portrait again");
    }
}

/// INTENT2-U (W2-4 slice 7b; INTENT2 section 6 "Stacks & Auto-Fill"): the Gear tab's battle pouch under the played
/// world's `pouch_stacks` (switched on here in memory, with a stack limit of 5 on a catalog consumable: no shipped
/// numbers): stack slots with pips only (filled, hollow up to the packed count, dimmed above it; no counter), lower and
/// raise buttons, the draft topped up from the stash, a second slot of the same item refused, the packed counts saved on
/// Confirm. With the switch off the classic pouch is unchanged.
#[cfg(test)]
mod pouch_stack_tests {
    use super::*;
    use crate::hud::hud_tests::{frame, game_cx, gfx};

    /// A game whose world plays `pouch_stacks` as `on`, a battle consumable with stack limit 5 and `stash` copies of it
    /// in the stash, the first member's pouch empty. Returns (cx, member, item).
    fn stack_cx(on: bool, stash: i64) -> (Cx, String, String) {
        let mut cx = game_cx();
        let world = cx.gs().world_id.clone();
        let mut data = (*cx.app.data).clone();
        let rid = data.ruleset_id(&world);
        let item = data.cat.items.values().filter(|i| i.offered_in_battle()).map(|i| i.id.clone()).min().expect("a battle consumable");
        data.edit_cat(|cat| {
            let rid = if cat.rulesets.contains_key(&rid) { rid.clone() } else { emberwake_rules::ruleset::CLASSIC.to_string() };
            cat.rulesets.entry(rid.clone()).or_insert_with(|| json!({"id": rid}).as_object().unwrap().clone()).insert("pouch_stacks".into(), json!(if on { "on" } else { "off" }));
            cat.items.get_mut(&item).unwrap().max_stack = 5;
        });
        cx.app.data = std::sync::Arc::new(data);
        assert_eq!(cx.data.ruleset(&world).numbers.pouch_stacks, on);
        let member = cx.gs().party.members[0].id.clone();
        let gs = cx.gs_mut();
        let m = gs.party.member_mut(&member).unwrap();
        m.pouch.clear();
        m.pouch_packed.clear();
        gs.party.stash.shift_remove(&item);
        if stash > 0 {
            gs.party.stash.insert(item.clone(), stash);
        }
        (cx, member, item)
    }

    /// TEXTFIT1: no text leaves the canvas, overlaps another or runs out of its control, at every text size.
    fn assert_clean(screen: &mut dyn Screen<GameCx>, cx: &mut Cx, what: &str) {
        let mut g = gfx();
        for (size, scale) in aegis_ui::screen::TEXT_SIZES {
            let recs = frame(screen, cx, &mut g, scale as f32);
            let boxes: Vec<(String, f32, f32, f32, f32)> = screen.widgets().into_iter().map(|w| {
                let (x, y, ww, h) = crate::hud::hud_tests::rect(&w);
                (w["id"].as_str().unwrap_or("").to_string(), x as f32, y as f32, ww as f32, h as f32)
            }).collect();
            let v = aegis_ui::text_audit::issues(&recs, W as f32, H as f32, &boxes);
            for k in ["edge", "overlap", "spill"] {
                assert_eq!(v["counts"][k], json!(0), "{what} at {size}: {v}");
            }
        }
    }

    fn draft(c: &Character) -> &(UnitState, Stash) {
        c.gear.as_ref().expect("the gear draft")
    }

    fn widget<'a>(c: &'a Character, id: &str) -> Option<&'a Widget<PAct>> {
        c.w.iter().find(|w| w.id == id)
    }

    #[test]
    fn the_pips_are_filled_hollow_to_the_packed_count_then_dimmed_capped_at_5() {
        use Pip::*;
        assert_eq!(pouch_pips(2, 4, 5), [Filled, Filled, Hollow, Hollow, Dim]);
        assert_eq!(pouch_pips(3, 3, 3), [Filled, Filled, Filled], "one pip per copy the stack holds");
        assert_eq!(pouch_pips(0, 1, 9), [Hollow, Dim, Dim, Dim, Dim], "capped at 5 pips");
    }

    /// Assigning a slot packs `min(5, max_stack)` even when the stash holds fewer, and moves no copy (the Party Screen
    /// does not top up: the kit's auto-fill does at combat start and after a fight), so its pips are hollow; the slot
    /// shows pips and no counter text; - and + set the packed count in its range (a lower count gives the copies above it
    /// back to the stash); a second slot of the same item is refused; Confirm saves the packed count with the pouch.
    #[test]
    fn a_stack_slot_packs_its_limit_shows_pips_and_saves_the_packed_count() {
        let (mut cx, member, item) = stack_cx(true, 2);
        let mut c = Character::new(&cx, &member, "gear");
        frame(&mut c, &mut cx, &mut gfx(), 1.0);
        c.act(&mut cx, PAct::PouchAdd(item.clone()));
        let (work, stash) = draft(&c).clone();
        assert_eq!((work.pouch_count(&item), work.packed(&item), stash[&item]), (0, 5, 2), "packs 5 though the stash has 2; no copy moves here");
        let texts: Vec<String> = frame(&mut c, &mut cx, &mut gfx(), 1.0).iter().map(|r| r.text.clone()).collect();
        assert_eq!(widget(&c, "gear.pouch.0.pips").expect("the slot's pips").text, "0/5/5", "filled / packed / limit: all hollow");
        assert!(!texts.iter().any(|t| t.contains("0/5") || t.contains("of 5") || t == "0" || t == "5"), "no counter text: {texts:?}");
        assert!(widget(&c, "gear.pouch.0.more").is_some_and(|w| !w.enabled), "+ is off at the stack limit");
        c.act(&mut cx, PAct::PouchAdd(item.clone()));
        assert_eq!(draft(&c).0.pouch_slots(), std::slice::from_ref(&item), "a second slot of the same item is refused");
        c.act(&mut cx, PAct::PouchPack(item.clone(), 0));
        assert_eq!(draft(&c).0.packed(&item), 5, "below 1 refused");
        c.act(&mut cx, PAct::PouchPack(item.clone(), 3));
        c.act(&mut cx, PAct::ConfirmGear);
        let m = cx.gs().party.member(&member).unwrap();
        assert_eq!((m.pouch_count(&item), m.packed(&item), cx.gs().party.stash[&item]), (0, 3, 2), "saved with the packed count");
        assert!(m.validate(&cx.data).is_empty(), "{:?}", m.validate(&cx.data));
        // copies in the pouch (as auto-fill leaves them): a lower count gives the extra back
        let gs = cx.gs_mut();
        gs.party.member_mut(&member).unwrap().pouch = vec![item.clone(); 3];
        let mut c = Character::new(&cx, &member, "gear");
        frame(&mut c, &mut cx, &mut gfx(), 1.0);
        assert_eq!(widget(&c, "gear.pouch.0.pips").unwrap().text, "3/3/5");
        c.act(&mut cx, PAct::PouchPack(item.clone(), 1));
        let (work, stash) = draft(&c).clone();
        assert_eq!((work.pouch_count(&item), work.packed(&item), stash[&item]), (1, 1, 4), "the copies above 1 go back");
        frame(&mut c, &mut cx, &mut gfx(), 1.0);
        assert!(widget(&c, "gear.pouch.0.less").is_some_and(|w| !w.enabled), "- is off at 1");
        assert_clean(&mut c, &mut cx, "the gear tab with a stack slot");
        c.act(&mut cx, PAct::PouchRemove(0));
        let (work, stash) = draft(&c).clone();
        assert!(work.pouch_slots().is_empty() && work.pouch_packed.is_empty(), "the slot empties");
        assert_eq!(stash[&item], 5, "its copies go back");
    }

    /// Drops under `pouch_stacks`: an item dropped on its own slot is a no-op; one dropped on another item's slot takes
    /// that place (the old one's copies back); a slot dragged to another place keeps it.
    #[test]
    fn stack_slot_drops_keep_their_places() {
        let (cx, member, a) = stack_cx(true, 2);
        let d = &cx.data;
        let others: Vec<String> = d.cat.items.values().filter(|i| i.offered_in_battle() && i.id != a).map(|i| i.id.clone()).collect();
        let (b, c) = (others[0].clone(), others[1].clone());
        let mut m = cx.gs().party.member(&member).unwrap().clone();
        let mut st: Stash = [(a.clone(), 2), (b.clone(), 1), (c.clone(), 1)].into_iter().collect();
        drop_move(d, "", &mut m, &mut st, &format!("stash.{a}"), "pouch.0", true).unwrap();
        drop_move(d, "", &mut m, &mut st, &format!("stash.{b}"), "pouch.1", true).unwrap();
        let before = (m.clone(), st.clone());
        drop_move(d, "", &mut m, &mut st, &format!("stash.{a}"), "pouch.0", true).unwrap();
        assert_eq!((m.clone(), st.clone()), before, "its own slot: nothing changes");
        drop_move(d, "", &mut m, &mut st, "pouch.1", "pouch.0", true).unwrap();
        assert_eq!(m.pouch_slots(), [b.clone(), a.clone()], "the moved slot keeps its place");
        // a copy in the slot, as the kit's auto-fill would have put there at a fight's start
        m.pouch.push(a.clone());
        drop_move(d, "", &mut m, &mut st, &format!("stash.{c}"), "pouch.1", true).unwrap();
        assert_eq!(m.pouch_slots(), [b.clone(), c.clone()], "the dropped item takes that place");
        assert_eq!(st[&a], 3, "the replaced slot's copy came back");
        // a key-less slot (copies with no packed target, as an old save before its first fight) sorts after the keyed
        // ones: a drop on slot 0 puts the new item there and leaves the key-less slot where it is
        let k = others[2].clone();
        let mut m = cx.gs().party.member(&member).unwrap().clone();
        m.pouch = vec![k.clone()];
        m.pouch_packed.clear();
        drop_move(d, "", &mut m, &mut st, &format!("stash.{b}"), "pouch.1", true).unwrap();
        assert_eq!(m.pouch_slots(), [b.clone(), k.clone()], "the keyed slot first, the key-less one after it");
        drop_move(d, "", &mut m, &mut st, &format!("stash.{a}"), "pouch.0", true).unwrap();
        assert_eq!(m.pouch_slots(), [a.clone(), k.clone()], "the new item in slot 0; the key-less slot not moved");
        assert!(!m.pouch_packed.contains_key(&k), "the key-less slot untouched");
    }

    /// The classic pouch (switch off): copies, no pips, no packed counts.
    #[test]
    fn without_pouch_stacks_the_classic_pouch_is_unchanged() {
        let (mut cx, member, item) = stack_cx(false, 2);
        let mut c = Character::new(&cx, &member, "gear");
        frame(&mut c, &mut cx, &mut gfx(), 1.0);
        c.act(&mut cx, PAct::PouchAdd(item.clone()));
        let (work, stash) = draft(&c).clone();
        assert_eq!((work.pouch.len(), work.pouch_packed.len(), stash[&item]), (1, 0, 1), "one copy a click");
        frame(&mut c, &mut cx, &mut gfx(), 1.0);
        assert!(widget(&c, "gear.pouch.0").is_some() && widget(&c, "gear.pouch.0.pips").is_none(), "the classic rows");
    }
}

/// PR7-26 (3) (`PLAYTEST-UI1`): the Character screen of a full party fits its frame at every text size: on every tab,
/// for every member, no text or control leaves the frame and the text audit is clean (nothing cut off the canvas, no
/// overlap, no spill).
#[cfg(test)]
mod fit_tests {
    use super::*;
    use crate::hud::hud_tests::{frame, game_cx, gfx};
    use aegis_ui::screen::TEXT_SIZES;

    /// The frame the screen draws in.
    const SHEET_RECT: Rect = Rect::new(16, 16, 608, 328);

    /// A game whose party is full, every extra member a copy of the first under its own id: `bunks` 0 fills the
    /// world's party max; more gives the world a roster block of that many bunks (ROSTER1 BK1) and fills them, the
    /// first copy wounded (its mark widens the rows).
    pub(crate) fn full_party_cx(bunks: i64) -> Cx {
        let mut cx = game_cx();
        if bunks > 0 {
            let max = cx.gs().party.roster.party_max;
            cx.gs_mut().party.roster = emberwake_world::state::RosterCaps { party_max: max, manifest: emberwake_data::RosterManifest::from_obj(json!({"bunks": bunks, "bunks_max": bunks}).as_object().unwrap()), ..Default::default() };
        }
        let cap = if bunks > 0 { emberwake_world::roster::bunk_cap(cx.gs()) } else { cx.gs().party.roster.party_max };
        let max = cap.max(cx.gs().party.members.len() as i64) as usize;
        let first = cx.gs().party.members[0].clone();
        let gs = cx.gs_mut();
        while gs.party.members.len() < max {
            let mut m = first.clone();
            m.id = format!("{}_copy{}", first.id, gs.party.members.len());
            gs.party.members.push(m);
        }
        if bunks > 0 {
            if let Some(m) = cx.gs_mut().party.members.get_mut(1) {
                m.add_condition(emberwake_world::roster::WOUNDED);
            }
        }
        cx
    }

    /// The problems of one frame of the hub: the text audit's counts, and every text or control outside its frame.
    fn hub_problems(h: &crate::hub::Hub, recs: &[aegis_ui::painter::TextRec]) -> Vec<String> {
        let w = h.widgets();
        let boxes: Vec<(String, f32, f32, f32, f32)> = w.iter().map(|w| (w["id"].as_str().unwrap_or_default().to_string(), w["rect"][0].as_f64().unwrap() as f32, w["rect"][1].as_f64().unwrap() as f32, w["rect"][2].as_f64().unwrap() as f32, w["rect"][3].as_f64().unwrap() as f32)).collect();
        let v = aegis_ui::text_audit::issues(recs, W as f32, H as f32, &boxes);
        let mut out: Vec<String> = ["edge", "overlap", "spill"].iter().filter(|k| v["counts"][**k] != json!(0)).map(|k| format!("{k}: {}", v[*k])).collect();
        let fr = crate::hub::HUB_RECT;
        let inside = |x: f32, y: f32, w: f32, h: f32| x >= fr.x as f32 - 0.5 && y >= fr.y as f32 - 0.5 && x + w <= (fr.x + fr.w) as f32 + 0.5 && y + h <= (fr.y + fr.h) as f32 + 0.5;
        for r in recs.iter().filter(|r| !r.clipped && !r.covered) {
            if !inside(r.x, r.y, r.w, r.h) {
                out.push(format!("text {:?} at {:?}", r.text, (r.x, r.y, r.w, r.h)));
            }
        }
        for (id, x, y, w, h) in &boxes {
            if !inside(*x, *y, *w, *h) {
                out.push(format!("widget {id} at {:?}", (x, y, w, h)));
            }
        }
        out
    }

    /// The hub's party list of a full party (the party max, and a roster of 8 bunks) fits the hub's frame at every
    /// text size: no row, button or line pushed out, nothing overlapping.
    #[test]
    fn a_full_party_fits_the_hub_at_every_text_size() {
        let mut bad = Vec::new();
        for bunks in [0, 8] {
            let mut cx = full_party_cx(bunks);
            let mut g = gfx();
            let n = cx.gs().party.members.len();
            for (size, scale) in TEXT_SIZES {
                let mut h = crate::hub::Hub::default();
                let recs = frame(&mut h, &mut cx, &mut g, scale as f32);
                for p in hub_problems(&h, &recs) {
                    bad.push(format!("{n} members at {size}: {p}"));
                }
                // the window's measure (1280 x 720) runs a little wider: the controls stay inside there too
                let mut big = gfx();
                big.canvas = aegis_ui::canvas::Canvas::new(1280, 720);
                big.view = aegis_ui::painter::View::fit(1280, 720);
                frame(&mut h, &mut cx, &mut big, scale as f32);
                for p in hub_problems(&h, &[]) {
                    bad.push(format!("{n} members at {size}, 1280 x 720: {p}"));
                }
            }
        }
        assert!(bad.is_empty(), "{} problems:\n{}", bad.len(), bad.join("\n"));
    }

    /// The problems of one frame: the text audit's counts and every text or control outside the frame.
    fn problems(c: &Character, recs: &[aegis_ui::painter::TextRec]) -> Vec<String> {
        let mut out = Vec::new();
        let boxes: Vec<(String, f32, f32, f32, f32)> = c.w.iter().map(|w| (w.id.clone(), w.rect.x as f32, w.rect.y as f32, w.rect.w as f32, w.rect.h as f32)).collect();
        let v = aegis_ui::text_audit::issues(recs, W as f32, H as f32, &boxes);
        for k in ["edge", "overlap", "spill"] {
            if v["counts"][k] != json!(0) {
                out.push(format!("{k}: {}", v[k]));
            }
        }
        let inside = |x: f32, y: f32, w: f32, h: f32| x >= SHEET_RECT.x as f32 - 0.5 && y >= SHEET_RECT.y as f32 - 0.5 && x + w <= (SHEET_RECT.x + SHEET_RECT.w) as f32 + 0.5 && y + h <= (SHEET_RECT.y + SHEET_RECT.h) as f32 + 0.5;
        for r in recs.iter().filter(|r| !r.clipped && !r.covered) {
            if !inside(r.x, r.y, r.w, r.h) {
                out.push(format!("text {:?} at {:?}", r.text, (r.x, r.y, r.w, r.h)));
            }
        }
        for w in &c.w {
            if !inside(w.rect.x as f32, w.rect.y as f32, w.rect.w as f32, w.rect.h as f32) {
                out.push(format!("widget {} at {:?}", w.id, w.rect));
            }
        }
        out
    }

    #[test]
    fn a_full_party_fits_the_frame_on_every_tab_at_every_text_size() {
        let mut cx = full_party_cx(8);
        let mut g = gfx();
        let ids: Vec<String> = cx.gs().party.members.iter().map(|m| m.id.clone()).collect();
        assert!(ids.len() as i64 >= cx.gs().party.roster.party_max, "the party is full");
        let mut bad = Vec::new();
        for id in &ids {
            for (tab, _) in TABS {
                let mut c = Character::new(&cx, id, tab);
                for (size, scale) in TEXT_SIZES {
                    let recs = frame(&mut c, &mut cx, &mut g, scale as f32);
                    for p in problems(&c, &recs) {
                        bad.push(format!("{id} {tab} at {size}: {p}"));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{} problems:\n{}", bad.len(), bad.join("\n"));
    }

    /// The proof shots (only with `AEGIS_REVIEW_DIR` set): every tab of the full party's first member at Normal and
    /// Extra large text and the hub's party list, 1280 x 720, as `party_<tab>_<size>.png` and `party_hub_<size>.png`.
    #[test]
    fn full_party_shots() {
        let Ok(out) = std::env::var("AEGIS_REVIEW_DIR") else { return };
        let mut cx = full_party_cx(8);
        let id = cx.gs().party.members[0].id.clone();
        let mut g = gfx();
        g.canvas = aegis_ui::canvas::Canvas::new(1280, 720);
        g.view = aegis_ui::painter::View::fit(1280, 720);
        for (tab, _) in TABS {
            for (size, scale) in [("normal", 1.0f32), ("xl", 1.3)] {
                let mut c = Character::new(&cx, &id, tab);
                g.fonts.scale = scale;
                c.draw(&mut cx, &mut g, (-500, -500), true);
                let file = std::fs::File::create(std::path::Path::new(&out).join(format!("party_{tab}_{size}.png"))).unwrap();
                let mut enc = png::Encoder::new(std::io::BufWriter::new(file), 1280, 720);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().unwrap().write_image_data(&g.canvas.px).unwrap();
            }
        }
        for (size, scale) in [("normal", 1.0f32), ("xl", 1.3)] {
            let mut h = crate::hub::Hub::default();
            g.fonts.scale = scale;
            g.canvas = aegis_ui::canvas::Canvas::new(1280, 720);
            h.draw(&mut cx, &mut g, (-500, -500), true);
            let file = std::fs::File::create(std::path::Path::new(&out).join(format!("party_hub_{size}.png"))).unwrap();
            let mut enc = png::Encoder::new(std::io::BufWriter::new(file), 1280, 720);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&g.canvas.px).unwrap();
        }
    }
}

/// XL-FIX2 (PR7-85, FB-455 b and c): the Stats and Gear tabs' stat rows grow with the text size (one under the other
/// at least a line apart, a second column when one has no room), and every line cut on the Character screen hovers to
/// its full words, at every text size.
#[cfg(test)]
mod xl_rows_tests {
    use super::*;
    use crate::hud::hud_tests::{frame, game_cx, gfx};
    use aegis_ui::screen::TEXT_SIZES;

    /// The rule: one column at the base step, closed up to the room, while that holds the rows a line apart; else two,
    /// the first the longer, at the base step or the line, whichever is more, within the room.
    #[test]
    fn stat_rows_take_a_second_column_when_one_cannot_hold_the_line() {
        let close = |n: usize, base: f32, room: f32| base.min(room / (n - 1) as f32);
        // lists the room closes up (the room per row under the base step)
        for (n, base, room) in [(11usize, 15.0f32, 120.0f32), (11, 12.0, 102.0), (14, 12.0, 96.0)] {
            let one = close(n, base, room);
            assert_eq!(stat_rows_fit(n, base, room, one - 0.5), (1, n, one), "{n} rows: a short line keeps one column");
            assert_eq!(stat_rows_fit(n, base, room, one), (1, n, one), "{n} rows: a line the step just holds");
            let per = n.div_ceil(2);
            for need in [one + 0.5, base + 1.0] {
                let (cols, rows, step) = stat_rows_fit(n, base, room, need);
                assert_eq!((cols, rows), (2, per), "{n} rows, line {need}");
                assert_eq!(step, base.max(need).min(room / (per - 1) as f32), "{n} rows, line {need}");
                assert!(step * (per - 1) as f32 <= room + 1e-3, "{n} rows stay in the room");
            }
        }
        assert_eq!(stat_rows_fit(7, 15.0, 120.0, 17.0), (1, 7, 17.0), "a list with room grows its one column");
        assert_eq!(stat_rows_fit(1, 12.0, 102.0, 30.0).0, 1, "a single row stays one column");
    }

    /// The line height of `size` at text size `scale` (`Painter::line_h`).
    fn line_h(g: &mut Gfx, scale: f32, size: f32) -> f32 {
        g.fonts.scale = scale;
        let p = aegis_ui::painter::Painter { c: &mut g.canvas, v: g.view, fonts: &mut g.fonts };
        p.line_h(size)
    }

    /// At every text size the rows of each column are a line or more apart, no two rows' boxes meet, and every row
    /// stays above the detail pane (y 275).
    #[test]
    fn the_stat_rows_grow_with_the_text_size() {
        let mut cx = game_cx();
        let mut g = gfx();
        let member = cx.gs().party.members[0].id.clone();
        let mut bad = Vec::new();
        for (tab, prefix, size) in [("stats", "stats.derived.", BODY + 1.0), ("gear", "gear.stat.", BODY)] {
            let mut c = Character::new(&cx, &member, tab);
            for (name, scale) in TEXT_SIZES {
                frame(&mut c, &mut cx, &mut g, scale as f32);
                let line = line_h(&mut gfx(), scale as f32, size);
                let rows: Vec<Rect> = c.w.iter().filter(|w| w.id.starts_with(prefix)).map(|w| w.rect).collect();
                assert!(rows.len() > STATS.len().min(6), "{tab} at {name}: the rows are drawn");
                let mut cols: IndexMap<i32, Vec<i32>> = IndexMap::new();
                for r in &rows {
                    cols.entry(r.x).or_default().push(r.y);
                    if r.y + r.h > 275 {
                        bad.push(format!("{tab} at {name}: a row at {r:?} meets the detail pane"));
                    }
                }
                for ys in cols.values_mut() {
                    ys.sort();
                    for pair in ys.windows(2) {
                        if ((pair[1] - pair[0]) as f32) < line.floor() {
                            bad.push(format!("{tab} at {name}: rows {} and {} under a line ({line}) apart", pair[0], pair[1]));
                        }
                    }
                }
                for (i, a) in rows.iter().enumerate() {
                    for b in &rows[i + 1..] {
                        let x = a.intersect(*b);
                        if x.w > 0 && x.h > 0 {
                            bad.push(format!("{tab} at {name}: rows {a:?} and {b:?} meet"));
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// Every text cut on any tab, at any text size, has a widget at it whose hover holds the full words (the engine's
    /// audit reads it: `bare_cut`).
    #[test]
    fn every_cut_on_the_character_screen_hovers_to_its_full_words() {
        let mut cx = crate::party::fit_tests::full_party_cx(8);
        let mut g = gfx();
        let member = cx.gs().party.members[0].id.clone();
        let mut bad = Vec::new();
        for (tab, _) in TABS {
            let mut c = Character::new(&cx, &member, tab);
            for (name, scale) in TEXT_SIZES {
                let recs = frame(&mut c, &mut cx, &mut g, scale as f32);
                let v = aegis_ui::layout_audit::frame_report(g.view, aegis_ui::painter::Grid::Old, &recs, &[], &c.widgets(), &[]).report;
                if v["bare_cut"] != json!(0) {
                    bad.push(format!("{tab} at {name}: {}", json!(v["cut"].as_array().map(|a| a.iter().filter(|c| c["hover"] == json!(false)).cloned().collect::<Vec<_>>()))));
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

}

/// PR7-92 (INPUT-REACH2): slots without a mouse.
#[cfg(test)]
mod reach_slot_tests {
    use super::*;
    use super::tests::deck_cx;

    // ---- PR7-92 (INPUT-REACH2): slots without a mouse ------------------------------------------------------------

    fn widget_of<'a>(c: &'a Character, id: &str) -> Option<&'a Widget<PAct>> {
        c.w.iter().find(|w| w.id == id)
    }

    /// What the keys miss on the open tab (`aegis_ui::reach`): a mouse-only widget.
    fn keys_miss(c: &Character) -> Vec<String> {
        let infos = c.widgets();
        aegis_ui::reach::unreached(&infos, &aegis_ui::reach::tab_reach(&infos)).into_iter().map(|u| u.0).collect()
    }

    /// Enter picks a filled deck slot and puts it on another slot (a swap) or puts a list row in it; Esc drops the pick
    /// and leaves the window open; Space empties a slot; every slot and the list are in the keys' reach.
    #[test]
    fn the_keys_pick_place_swap_and_empty_deck_slots() {
        let (mut cx, member) = deck_cx(true);
        let mut g = crate::hud::hud_tests::gfx();
        let mut c = Character::new(&cx, &member, "skills");
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        assert_eq!(keys_miss(&c), Vec::<String>::new(), "the keys reach every slot and the list");
        let t = c.terms.clone().expect("deck terms");
        let shown = |c: &Character| t.shown(&c.deck).active.clone();
        let before = shown(&c);
        assert!(before.len() >= 2, "two actives to swap: {before:?}");
        assert!(c.press_focus(&mut cx, "skills.active.0", Key::Enter) && c.pick.as_ref().is_some_and(|p| p.id == "skills.active.0"), "Enter picks a filled slot");
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        assert!(c.press_focus(&mut cx, "skills.active.1", Key::Enter) && c.pick.is_none());
        assert_eq!(shown(&c)[..2], [before[1].clone(), before[0].clone()], "Enter on another slot swaps the two");
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        c.press_focus(&mut cx, "skills.active.0", Key::Enter);
        c.escape(&mut cx);
        assert!(c.pick.is_none() && cx.nav.is_empty(), "Esc drops the pick; the window stays");
        // a list row into the picked slot
        let spare = t.owned("active").iter().find(|f| !shown(&c).contains(f)).cloned();
        if let Some(f) = spare {
            crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
            c.press_focus(&mut cx, "skills.active.0", Key::Enter);
            assert!(c.press_focus(&mut cx, &format!("skills.owned.active.{f}"), Key::Enter), "a list row takes the key while a pick waits");
            assert_eq!(shown(&c)[0], f, "the row went into the picked slot");
        }
        // Space empties
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        let n = shown(&c).len();
        assert!(c.press_focus(&mut cx, &format!("skills.active.{}", n - 1), Key::Space));
        assert_eq!(shown(&c).len(), n - 1, "Space takes the skill out");
        // an empty slot with no pick: taken, nothing picked
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        assert!(c.press_focus(&mut cx, &format!("skills.active.{}", n - 1), Key::Enter) && c.pick.is_none());
        // the hint line names the keys while a pick waits
        c.press_focus(&mut cx, "skills.active.0", Key::Enter);
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        let hint = c.w.iter().filter(|w| w.kind == "label" || w.kind == "para").map(|w| w.text.clone()).collect::<Vec<_>>().join(" ");
        assert!(c.pick.is_some() && (hint.contains("Picked") || hint.is_empty()), "{hint}");
        assert!(!c.press_focus(&mut cx, "character.tab.stats", Key::Enter), "elsewhere Enter stays a click");
    }

    /// The gear slots and the pouch follow the same rule; the stash takes a pick back (unequip), a stash row goes into
    /// the picked slot.
    #[test]
    fn the_keys_pick_place_and_empty_gear_slots() {
        let (mut cx, member) = deck_cx(false);
        // gear the member may wear, in the stash
        let d = cx.data.clone();
        let m = cx.gs().party.member(&member).unwrap().clone();
        let mut ids: Vec<String> = d.cat.items.iter().filter(|(_, i)| i.is_equipment() && m.wear_refusal(&d, i).is_none()).map(|(id, _)| id.clone()).collect();
        ids.sort();
        for id in ids.iter().take(6) {
            cx.gs_mut().party.stash.insert(id.clone(), 1);
        }
        let mut g = crate::hud::hud_tests::gfx();
        let mut c = Character::new(&cx, &member, "gear");
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        assert_eq!(keys_miss(&c), Vec::<String>::new(), "the keys reach every slot, the pouch and the stash");
        let filled = |c: &Character| c.w.iter().filter(|w| w.id.starts_with("gear.slot.") && w.drag.is_some()).map(|w| w.id.clone()).collect::<Vec<_>>();
        if filled(&c).is_empty() {
            // wear one the way a drag does, then confirm it
            let pair = c.w.iter().filter_map(|w| w.drag.clone()).filter(|f| f.starts_with("stash.")).find_map(|f| c.w.iter().filter_map(|w| w.drop.clone()).find(|t| t.starts_with("slot.") && c.can_drop(&cx, &f, t)).map(|t| (f.clone(), t)));
            let (f, t) = pair.expect("a stash item that fits a slot");
            c.accept_drop(&mut cx, &f, &t);
            c.act(&mut cx, PAct::ConfirmGear);
            crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        }
        let slot = filled(&c).first().cloned().expect("a worn item");
        assert!(c.press_focus(&mut cx, &slot, Key::Enter) && c.pick.is_some(), "Enter picks a worn item (a click would take it off)");
        assert!(filled(&c).contains(&slot), "picking moves nothing");
        c.escape(&mut cx);
        assert!(c.pick.is_none() && cx.nav.is_empty());
        c.press_focus(&mut cx, &slot, Key::Enter);
        assert!(c.press_focus(&mut cx, "gear.stash", Key::Enter), "the stash takes the pick");
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        assert!(!filled(&c).contains(&slot), "Enter on the stash takes it off");
        // a stash row into the emptied slot
        let to = widget_of(&c, &slot).and_then(|w| w.drop.clone()).expect("a drop key");
        c.act(&mut cx, PAct::ResetGear);
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        assert!(c.press_focus(&mut cx, &slot, Key::Space), "Space on a worn item");
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        assert!(!filled(&c).contains(&slot), "Space takes it off");
        c.act(&mut cx, PAct::ResetGear);
        crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
        let row = c.w.iter().find(|w| w.id.starts_with("gear.stash.") && w.drag.as_deref().is_some_and(|f| c.can_drop(&cx, f, &to))).map(|w| w.id.clone());
        {
            let row = row.expect("a stash item for the slot");
            let was = widget_of(&c, &slot).unwrap().text.clone();
            c.press_focus(&mut cx, &slot, Key::Enter);
            assert!(c.press_focus(&mut cx, &row, Key::Enter));
            crate::hud::hud_tests::frame(&mut c, &mut cx, &mut g, 1.0);
            assert_ne!(widget_of(&c, &slot).unwrap().text, was, "the stash row went into the picked slot");
        }
    }
}
