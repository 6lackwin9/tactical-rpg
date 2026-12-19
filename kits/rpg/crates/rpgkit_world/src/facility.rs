//! Facilities (PR6-8, `docs/sessions/PK4_PK5_CAMPAIGN_HUB.md` section 4; engine-only, no Godot original; story-free):
//! the NPC service `facility`. A character keeps the facility rows naming it (`keeper_character`); each facility is at
//! level `LEVEL_MIN` until the party buys the next level (`upgrade`: the level's `requires_flags` hold, its purse cost
//! and materials are paid, its `set_flag` effects set), saved in `GameState.facilities`. The passive hooks read the
//! effects of every level reached (`effects`): `shop_pct` lowers the keeper's shop prices (`shop::offers`),
//! `recipe_pct` the keeper's recipe purse costs (`recipe`), `rest_upkeep` a campaign rest's upkeep
//! (`campaign::purse`). With no facility rows (or none raised) every hook is inert.

use crate::data::Data;
use crate::dialogue;
use crate::quest;
use crate::state::GameState;
use crate::terms;
use aegis_core::json::{self, int, Dict};
use rpgkit_data::facility::{self as f, FacilityLevel, FACILITIES_KIND, LEVEL_MAX, LEVEL_MIN};
use serde_json::Value;

/// The refusals of an upgrade.
pub const TOP_TEXT: &str = "Already at its highest level.";
pub const NOT_YET_TEXT: &str = "Not available yet.";
pub const UNKNOWN_TEXT: &str = "Unknown facility.";

/// Every facility row of the played world (lineage merged), in row order.
pub fn facilities<'a>(d: &'a Data, gs: &GameState) -> Vec<&'a Dict> {
    d.merged_entries(&gs.world_id, FACILITIES_KIND)
}

/// The facility row `r` refers to ({} when none).
pub fn facility_of<'a>(d: &'a Data, gs: &GameState, r: &str) -> &'a Dict {
    if r.is_empty() {
        json::empty()
    } else {
        d.resolve(&gs.world_id, FACILITIES_KIND, r)
    }
}

/// The character qid that keeps facility row `fac`.
pub fn keeper_qid(d: &Data, gs: &GameState, fac: &Dict) -> String {
    dialogue::character_qid(d, gs, &json::s(fac, "keeper_character"))
}

/// The facilities character `npc_qid` keeps, in row order (none while that character is gone).
pub fn kept_by<'a>(d: &'a Data, gs: &GameState, npc_qid: &str) -> Vec<&'a Dict> {
    if npc_qid.is_empty() || dialogue::is_gone(d, gs, npc_qid) {
        return Vec::new();
    }
    facilities(d, gs).into_iter().filter(|fac| keeper_qid(d, gs, fac) == npc_qid).collect()
}

/// Facility `fqid`'s level now (`LEVEL_MIN` until raised).
pub fn level(gs: &GameState, fqid: &str) -> i64 {
    gs.facilities.get(fqid).copied().unwrap_or(LEVEL_MIN).clamp(LEVEL_MIN, LEVEL_MAX)
}

/// The highest level facility row `fac` lists (`LEVEL_MIN` for a row without levels), at most `LEVEL_MAX`.
pub fn top_level(fac: &Dict) -> i64 {
    f::levels(fac).iter().map(|l| l.level).filter(|l| (LEVEL_MIN..=LEVEL_MAX).contains(l)).max().unwrap_or(LEVEL_MIN)
}

/// Facility row `fac`'s level row `level` (None when it lists none).
pub fn level_row(fac: &Dict, level: i64) -> Option<FacilityLevel> {
    f::levels(fac).into_iter().find(|l| l.level == level)
}

/// The level row the next upgrade of facility row `fac` buys (None at its top level).
pub fn next(gs: &GameState, fac: &Dict) -> Option<FacilityLevel> {
    let now = level(gs, &json::s(fac, "_qid"));
    if now >= top_level(fac) {
        return None;
    }
    level_row(fac, now + 1)
}

/// PR7-18: whether facility effect `fx`'s optional `requires_flags` hold now.
pub fn effect_active(gs: &GameState, fx: &Dict) -> bool {
    match fx.get("requires_flags") {
        Some(cond) => quest::all_hold(gs, cond),
        None => true,
    }
}

/// PR7-18: the factor in percent on `scrap_cost` for upgrading facility `fqid` (100 = none).
pub fn upgrade_pct(d: &Data, gs: &GameState, fqid: &str) -> i64 {
    if facilities(d, gs).is_empty() {
        return 100;
    }
    let id_only = fqid.split_once(':').map_or(fqid, |(_, id)| id);
    let all = effects_with_facility(d, gs);
    pct_of(
        all.iter()
            .filter(|(fac_qid, _, fx)| {
                if json::s(fx, "effect") != f::FX_UPGRADE_PCT {
                    return false;
                }
                let target = json::s(fx, "facility");
                if target.is_empty() {
                    fac_qid == fqid
                } else {
                    target == fqid || target == id_only || d.resolve(&gs.world_id, FACILITIES_KIND, &target).get("_qid").and_then(Value::as_str) == Some(fqid)
                }
            })
            .map(|(_, _, fx)| fx),
    )
}

/// PR7-18: the effective purse cost to buy level `lv` of facility `fqid` after any active `upgrade_pct` discounts.
pub fn upgrade_cost(d: &Data, gs: &GameState, fqid: &str, lv: &FacilityLevel) -> i64 {
    scaled(lv.scrap_cost, upgrade_pct(d, gs, fqid))
}

/// A level's cost as lines ("40 <currency>", "<material> x2"), purse first.
pub fn cost_lines(d: &Data, gs: &GameState, lv: &FacilityLevel) -> Vec<String> {
    cost_lines_for(d, gs, "", lv)
}

/// A level's cost as lines for facility `fqid`, applying any active `upgrade_pct` discounts.
pub fn cost_lines_for(d: &Data, gs: &GameState, fqid: &str, lv: &FacilityLevel) -> Vec<String> {
    let mut out = Vec::new();
    let cost = if fqid.is_empty() { lv.scrap_cost } else { upgrade_cost(d, gs, fqid, lv) };
    if cost > 0 {
        out.push(format!("{cost} {}", terms::word(d, &gs.world_id, terms::CURRENCY)));
    }
    out.extend(lv.materials.iter().map(|(id, n)| format!("{} x{n}", d.item_name(id))));
    out
}

/// A level effect as a line for the pane ("" for `set_flag` and unknown effects).
pub fn effect_text(d: &Data, gs: &GameState, fx: &Dict) -> String {
    let pct = json::i(fx, "pct", 100);
    match json::s(fx, "effect").as_str() {
        f::FX_SHOP_PCT => format!("Shop prices -{}%", 100 - pct),
        f::FX_RECIPE_PCT => {
            let tags = json::sget(fx, "recipe_tags");
            let on = if tags.is_empty() { String::new() } else { format!(" ({})", tags.join(", ")) };
            format!("Work costs -{}%{on}", 100 - pct)
        }
        f::FX_REST_UPKEEP => format!("Rest {} {:+}", terms::word(d, &gs.world_id, terms::UPKEEP), json::i(fx, "delta", 0)),
        f::FX_BUNKS => format!("Bunks {:+}", json::i(fx, "delta", 0)),
        f::FX_ALERT_PCT => {
            let m = json::s(fx, "meter");
            let label = if m.is_empty() || m == f::DEFAULT_ALERT_METER { "Alert".to_string() } else { m };
            format!("{label} gain -{}%", 100 - pct)
        }
        f::FX_REST_REFUND => {
            let every = json::i(fx, "every", 2).max(1);
            let count = json::i(fx, "count", 1).max(1);
            let item = json::s(fx, "item");
            let name = if item == f::SUPPLIES_ITEM { terms::word(d, &gs.world_id, terms::UPKEEP) } else { d.item_name(&item) };
            let ord = match every {
                1 => "every rest".to_string(),
                2 => "every 2nd rest".to_string(),
                3 => "every 3rd rest".to_string(),
                n => format!("every {n}th rest"),
            };
            format!("Refund +{count} {name} {ord}")
        }
        f::FX_UPGRADE_PCT => format!("Upgrade cost -{}%", 100 - pct),
        _ => String::new(),
    }
}

/// Why facility `fqid` can't be raised now (None: it can). Changes nothing.
pub fn refusal(d: &Data, gs: &GameState, fqid: &str) -> Option<String> {
    let fac = facility_of(d, gs, fqid);
    if fac.is_empty() {
        return Some(UNKNOWN_TEXT.into());
    }
    let over = crate::campaign::save_refusal(gs);
    if !over.is_empty() {
        return Some(over.into());
    }
    let Some(lv) = next(gs, fac) else { return Some(TOP_TEXT.into()) };
    if !quest::all_hold(gs, &lv.requires_flags) {
        return Some(NOT_YET_TEXT.into());
    }
    let qid = json::s(fac, "_qid");
    let cost = upgrade_cost(d, gs, &qid, &lv);
    if cost > gs.party.gold {
        return Some(terms::not_enough_currency(d, &gs.world_id));
    }
    for (item, n) in &lv.materials {
        if gs.party.stash.get(item).copied().unwrap_or(0) < *n {
            return Some(format!("Not enough {}.", d.item_name(item)));
        }
    }
    None
}

/// Raises facility `fqid` one level: {ok, errors, level, notes}. Refused (nothing changes) as `refusal` says; else the
/// cost is paid, the level saved and its `set_flag` effects set.
pub fn upgrade(d: &Data, gs: &mut GameState, fqid: &str) -> Dict {
    if let Some(why) = refusal(d, gs, fqid) {
        return json::fail(&why);
    }
    let fac = facility_of(d, gs, fqid).clone();
    let Some(lv) = next(gs, &fac) else { return json::fail(TOP_TEXT) };
    let qid = json::s(&fac, "_qid");
    let cost = upgrade_cost(d, gs, &qid, &lv);
    gs.party.gold -= cost;
    for (item, n) in &lv.materials {
        gs.party.remove_from_stash(item, *n);
    }
    gs.facilities.insert(qid, lv.level);
    let mut notes = vec![format!("{} is now level {}: {}.", json::s_or(&fac, "name", fqid), lv.level, lv.name)];
    for fx in &lv.effects {
        if json::s(fx, "effect") == f::FX_SET_FLAG && effect_active(gs, fx) {
            let why = gs.set_flag(&json::s(fx, "key"), fx.get("value").cloned().unwrap_or(Value::Bool(true)));
            if !why.is_empty() {
                notes.push(why);
            }
        }
    }
    let mut out = json::ok_result(true, &[]);
    out.insert("level".into(), int(lv.level));
    out.insert("notes".into(), json::strs(&notes));
    out
}

/// Internal: (facility qid, keeper qid, active effect) of every level reached of every facility whose `requires_flags`
/// hold, in row then level order.
fn effects_with_facility(d: &Data, gs: &GameState) -> Vec<(String, String, Dict)> {
    let mut out = Vec::new();
    for fac in facilities(d, gs) {
        let qid = json::s(fac, "_qid");
        let now = level(gs, &qid);
        let keeper = keeper_qid(d, gs, fac);
        for lv in f::levels(fac).into_iter().filter(|l| l.level <= now) {
            for fx in lv.effects {
                if effect_active(gs, &fx) {
                    out.push((qid.clone(), keeper.clone(), fx));
                }
            }
        }
    }
    out
}

/// The effects in force: (the keeper's qid, the effect) of every level reached of every facility whose `requires_flags`
/// hold, in row then level order.
pub fn effects(d: &Data, gs: &GameState) -> Vec<(String, Dict)> {
    effects_with_facility(d, gs).into_iter().map(|(_, k, fx)| (k, fx)).collect()
}

/// The product of the `pct` of `list`'s effects, in percent (100 = none).
fn pct_of<'a>(list: impl Iterator<Item = &'a Dict>) -> i64 {
    list.fold(100, |acc, fx| acc * json::i(fx, "pct", 100).clamp(f::PCT_RANGE.0, f::PCT_RANGE.1) / 100)
}

/// `shop_pct`: the factor in percent on the stock and loot prices of the shops character `keeper_qid` runs (100 = none).
pub fn shop_pct(d: &Data, gs: &GameState, keeper_qid: &str) -> i64 {
    if facilities(d, gs).is_empty() {
        return 100;
    }
    let all = effects(d, gs);
    pct_of(all.iter().filter(|(k, fx)| k == keeper_qid && json::s(fx, "effect") == f::FX_SHOP_PCT).map(|(_, fx)| fx))
}

/// `recipe_pct`: the factor in percent on the purse cost of a recipe character `keeper_qid` offers carrying `tags`
/// (100 = none; an effect with `recipe_tags` counts only when the recipe carries one of them).
pub fn recipe_pct(d: &Data, gs: &GameState, keeper_qid: &str, tags: &[String]) -> i64 {
    if facilities(d, gs).is_empty() {
        return 100;
    }
    let all = effects(d, gs);
    pct_of(
        all.iter()
            .filter(|(k, fx)| {
                let want = json::sget(fx, "recipe_tags");
                k == keeper_qid && json::s(fx, "effect") == f::FX_RECIPE_PCT && (want.is_empty() || want.iter().any(|t| tags.contains(t)))
            })
            .map(|(_, fx)| fx),
    )
}

/// `rest_upkeep`: the sum of the deltas in force on a campaign rest's upkeep cost.
pub fn rest_upkeep_delta(d: &Data, gs: &GameState) -> i64 {
    if facilities(d, gs).is_empty() {
        return 0;
    }
    effects(d, gs).iter().filter(|(_, fx)| json::s(fx, "effect") == f::FX_REST_UPKEEP).map(|(_, fx)| json::i(fx, "delta", 0)).sum()
}

/// PR7-18: `bunks`: the sum of active bunk-cap deltas in force from facilities.
pub fn bunks_delta(d: &Data, gs: &GameState) -> i64 {
    if facilities(d, gs).is_empty() {
        return 0;
    }
    effects(d, gs).iter().filter(|(_, fx)| json::s(fx, "effect") == f::FX_BUNKS).map(|(_, fx)| json::i(fx, "delta", 0)).sum()
}

/// PR7-18: `alert_pct`: the factor in percent on positive gauge input gains for `meter_id` (100 = none).
pub fn alert_pct(d: &Data, gs: &GameState, meter_id: &str) -> i64 {
    if facilities(d, gs).is_empty() {
        return 100;
    }
    let all = effects(d, gs);
    pct_of(
        all.iter()
            .filter(|(_, fx)| {
                if json::s(fx, "effect") != f::FX_ALERT_PCT {
                    return false;
                }
                let m = json::s(fx, "meter");
                let target = if m.is_empty() { f::DEFAULT_ALERT_METER } else { m.as_str() };
                target == meter_id
            })
            .map(|(_, fx)| fx),
    )
}

/// PR7-18: `rest_refund`: active `(every, item, count)` refund rules from facilities.
pub fn rest_refunds(d: &Data, gs: &GameState) -> Vec<(i64, String, i64)> {
    if facilities(d, gs).is_empty() {
        return Vec::new();
    }
    effects(d, gs)
        .into_iter()
        .filter(|(_, fx)| json::s(fx, "effect") == f::FX_REST_REFUND)
        .filter_map(|(_, fx)| {
            let every = json::i(&fx, "every", 0);
            let item = json::s(&fx, "item");
            let count = json::i(&fx, "count", 0);
            (every >= 1 && !item.is_empty() && count >= 1).then_some((every, item, count))
        })
        .collect()
}

/// `price` after the factor `pct` (percent): ceil(price x pct / 100), at least 1; the price itself at 100 or for 0.
pub fn scaled(price: i64, pct: i64) -> i64 {
    if pct >= 100 || price <= 0 {
        return price;
    }
    ((price * pct + 99) / 100).max(1)
}

/// The pane's reading of character `npc_qid`'s facilities: [{id, name, level, top, levels: [{level, name, desc?,
/// effects: [line], reached}], next: {level, name, desc?, cost: [line], effects: [line]} | null, ready, reason}] in
/// row order.
pub fn view(d: &Data, gs: &GameState, npc_qid: &str) -> Vec<Value> {
    kept_by(d, gs, npc_qid)
        .into_iter()
        .map(|fac| {
            let qid = json::s(fac, "_qid");
            let now = level(gs, &qid);
            let lines = |lv: &FacilityLevel, only_active: bool| -> Vec<String> {
                lv.effects
                    .iter()
                    .filter(|fx| !only_active || effect_active(gs, fx))
                    .map(|fx| effect_text(d, gs, fx))
                    .filter(|t| !t.is_empty())
                    .collect()
            };
            let levels: Vec<Value> = f::levels(fac)
                .iter()
                .map(|lv| {
                    let reached = lv.level <= now;
                    let mut row = json::obj([
                        ("level", int(lv.level)),
                        ("name", lv.name.clone().into()),
                        ("effects", json::strs(&lines(lv, reached))),
                        ("reached", Value::Bool(reached)),
                    ]);
                    if !lv.desc.is_empty() {
                        row.insert("desc".into(), lv.desc.clone().into());
                    }
                    Value::Object(row)
                })
                .collect();
            let next_row = next(gs, fac).map_or(Value::Null, |lv| {
                let mut row = json::obj([
                    ("level", int(lv.level)),
                    ("name", lv.name.clone().into()),
                    ("cost", json::strs(&cost_lines_for(d, gs, &qid, &lv))),
                    ("effects", json::strs(&lines(&lv, false))),
                ]);
                if !lv.desc.is_empty() {
                    row.insert("desc".into(), lv.desc.clone().into());
                }
                Value::Object(row)
            });
            let why = refusal(d, gs, &qid).unwrap_or_default();
            Value::Object(json::obj([
                ("id", qid.into()),
                ("name", json::s_or(fac, "name", &json::s(fac, "id")).into()),
                ("level", int(now)),
                ("top", int(top_level(fac))),
                ("levels", Value::Array(levels)),
                ("next", next_row),
                ("ready", Value::Bool(why.is_empty())),
                ("reason", why.into()),
            ]))
        })
        .collect()
}
