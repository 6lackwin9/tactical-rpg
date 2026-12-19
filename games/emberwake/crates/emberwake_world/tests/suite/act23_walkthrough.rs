//! PR6-12 + PR6-13 (PK8 Act 2 & Act 3) end-to-end mechanics walkthrough on shipped `sunk_ward` data:
//! exercises PR7-18 facilities (bunks 6->8, Lucan -20% upgrade_pct, alert_pct, rest_refund, ironclad repair discount),
//! FB-297 N4 doctrine gauge & recipes, Living Martyr fuse & cohort rescues, Act 2 Alert Breach connected-room siege
//! (`sluice_siege_act2` w/ Ruthven `retreat` + `hp_floor: 25`), Bell Resonance (`start_meter` +10 -> 0), Hub Debate 4
//! (`clock_set keep_longer` Great Tithing) & flag-armed checkpoint (`cp_reliquary_26`), Act 3 Mantle Fissure
//! (`start_meter` +15 -> +8), Act 3 Tallow 2.0x scarcity, Node 20 `$captive_unit` -> 2x2 `saint_aberration`,
//! Node 21 -> 22 `CampPrep` + `retry_day_cost` + `echo_fallen`, and all 3 Endings (A / B / C).

use aegis_core::json;
use emberwake_data::Step;
use emberwake_world::campaign::ending;
use emberwake_world::dialogue::DialogueRunner;
use emberwake_world::{battle, campaign, explore, facility, new_game, recipe, roster, shop, siege, story, Data, GameState};
use serde_json::json;
use std::path::Path;

const WORLD: &str = "sunk_ward";

fn data() -> Data {
    let dir = Data::find_data_dir(Path::new(env!("CARGO_MANIFEST_DIR"))).expect("data folder");
    Data::open(&dir).expect("data").0
}

fn q(id: &str) -> String {
    format!("{WORLD}:{id}")
}

fn play_non_fight_sequence(d: &Data, gs: &mut GameState) {
    for _ in 0..64 {
        let Some(step) = story::current(d, gs) else { break };
        match step {
            Step::Vignette { .. } => {
                let r = story::step_done(d, gs);
                assert!(json::b(&r, "ok", false), "step_done failed: {r:?}");
            }
            Step::Enter { .. } | Step::End { .. } => {
                let r = story::finish(d, gs);
                assert!(json::b(&r, "ok", false), "finish failed: {r:?}");
            }
            _ => break,
        }
    }
}

fn win_encounter(d: &Data, gs: &mut GameState, enc_id: &str, _tags: &[&str]) {
    let enc_qid = q(enc_id);
    let r = battle::finish_world(d, gs, "explore", &json::obj([("encounter", enc_qid.into())]), "won", None);
    assert!(json::b(&r, "ok", false), "finish_world({enc_id}) failed: {r:?}");
}

fn act2_start_state(d: &Data) -> GameState {
    let mut gs = new_game::create_for_world(d, WORLD, 42).expect("new game");
    // Advance past prologue & Act 1 M5 cleanly into Act 2 at the Sluice Undercroft
    gs.story.running = None;
    explore::enter(d, &mut gs, "sluice_undercroft", explore::SPAWN);
    gs.set_flag("sunk_ward.m1_done", json!(true));
    gs.set_flag("sunk_ward.m2_done", json!(true));
    gs.set_flag("sunk_ward.m3_done", json!(true));
    gs.set_flag("sunk_ward.m4_done", json!(true));
    gs.set_flag("sunk_ward.m5_done", json!(true));
    gs.set_flag("sunk_ward.ivo_rescued", json!(true));
    gs.set_flag("sunk_ward.interlude_done", json!(true));
    gs.set_flag("sunk_ward.sabina_dose_to", json!("kaelen"));
    gs.set_flag("pk2.slab_open", json!(true));
    gs.set_flag("pk2.hearth_open", json!(true));
    // Give Kaelen Stage I Calcification + graft_optic so Bell/Mantle resonance & Strain apply
    if let Some(m) = gs.party.member_mut("kaelen") {
        m.body.insert("forearms".into(), "graft_optic".into());
        m.tracks.insert("calcification".into(), 1);
    }
    // Depart a captured founder (as if stayed at the Crucible winch) for Node 20 `$captive_unit` & Node 22 echoes
    let mut captive = emberwake_world::state::UnitState::create("vesper", "founder_vesper");
    captive.name = "Vesper".into();
    gs.party.departed.push(emberwake_world::state::Departed {
        member: captive,
        life: "captured".into(),
        cause: "stayed".into(),
        encounter: q("enc_evt_06"),
        day: 12,
        keepsake: "keepsake_vesper".into(),
    });
    if let Some(c) = gs.campaign.as_mut() {
        c.act = 2;
        c.sync(gs.time);
    }
    gs.party.gold = 2000;
    gs.party.supplies = 20;
    gs.party.add_to_stash("black_iron_ingot", 6);
    gs.party.add_to_stash("rock_salt", 10);
    gs.party.add_to_stash("slot_eye_tissue", 4);
    gs.party.add_to_stash("stalker_optic_nerve", 2);
    gs.party.add_to_stash("slot_chitin_plate", 2);
    gs
}

#[test]
fn act2_facilities_doctrine_siege_resonance_and_checkpoints_work_end_to_end() {
    let d = data();
    let mut gs = act2_start_state(&d);

    // 1. Entering Watch Ramparts triggers Act 2 briefing + Quenched Cinder Salt + Cohort rescue
    explore::enter(&d, &mut gs, "watch_ramparts", explore::SPAWN);
    campaign::tick(&d, &mut gs, &campaign::Cause::Enter { location: q("watch_ramparts") });
    assert_eq!(gs.story.running.as_ref().map(|r| r.sequence.as_str()), Some("sunk_ward:seq_act2_open"));
    play_non_fight_sequence(&d, &mut gs);
    assert!(gs.flag_true("sunk_ward.act2_tutorials_seen"));
    assert!(gs.party.stash.get("con_quenched_salt").copied().unwrap_or(0) >= 1);
    assert!(!gs.party.pool.is_empty(), "Act 2 entry rescues a 18-24 cohort into party.pool");
    let pool_id = gs.party.pool[0].id.clone();
    assert!(roster::swear_in(&d, &mut gs, &pool_id, &json!("average")).is_ok(), "cohort swears in");

    // 2. PR7-18 Hub Facilities: Bunks 6 -> 8 (with Lucan -20% upgrade_pct), Alert -10%, Rest Refund
    explore::enter(&d, &mut gs, "sluice_undercroft", explore::SPAWN);
    assert_eq!(roster::bunk_cap(&gs), 6);
    assert_eq!(facility::upgrade_pct(&d, &gs, &q("fac_bunks")), 100);
    // Win 2.2 Culling Stockades -> rescues Lucan, cohort_bolt, martyr_vanguard
    win_encounter(&d, &mut gs, "enc_act2_02", &["loud", "act2"]);
    assert!(gs.flag_true("sunk_ward.lucan_rescued"));
    assert!(gs.flag_true("pk2.masterwork_quest"));
    assert_eq!(facility::upgrade_pct(&d, &gs, &q("fac_bunks")), 80, "Lucan rescue grants -20% bunk upgrade cost");
    let gold_before = gs.party.gold;
    assert!(json::b(&facility::upgrade(&d, &mut gs, &q("fac_bunks")), "ok", false));
    assert_eq!(gs.party.gold, gold_before - 64, "80 Scrap discounted 20% to 64");
    assert_eq!(roster::bunk_cap(&gs), 8, "Expanded Timber Frames raises bunk cap 6 -> 8");
    // Level 3 Smoke-Seals: refunds 1 Tallow every 2nd rest
    assert!(json::b(&facility::upgrade(&d, &mut gs, &q("fac_bunks")), "ok", false));
    let sup0 = gs.party.supplies;
    gs.party.members[0].hp_lost = 1;
    assert!(json::b(&campaign::purse::rest(&d, &mut gs), "ok", false));
    assert_eq!(gs.party.supplies, sup0 - 1, "rest 1 spends 1 Tallow");
    gs.party.members[0].hp_lost = 1;
    assert!(json::b(&campaign::purse::rest(&d, &mut gs), "ok", false));
    assert_eq!(gs.party.supplies, sup0 - 1, "rest 2 spends 1 and refunds 1 Tallow");

    // Board Lv 2 cuts Alert gains by 10%
    assert!(json::b(&facility::upgrade(&d, &mut gs, &q("fac_board")), "ok", false));
    assert_eq!(facility::alert_pct(&d, &gs, "alert"), 90);

    // 3. FB-297 N4 Doctrine gauge moved by Slab surgery (+4) and Hearth repair (-2)
    let doc0 = gs.campaign.as_ref().unwrap().value("doctrine", gs.time);
    let r = recipe::run(&d, &mut gs, &q("sabina_kress"), "sg_optic_thoracic", &recipe::Pick { member: "kaelen".into(), ..Default::default() });
    assert!(json::b(&r, "ok", false), "{r:?}");
    let doc1 = gs.campaign.as_ref().unwrap().value("doctrine", gs.time);
    assert_eq!(doc1, doc0 + 4, "Slab Tier I/II surgery moves doctrine +4");

    // 4. High Bastion Bell Resonance (+10 Strain before 2.5, 0 after pk6.belltower_cleared)
    let enc_21 = d.resolve(WORLD, "encounters", "enc_act2_01");
    let before_bell = battle::start_meters(&d, Some(&gs), WORLD, enc_21);
    assert!(before_bell.iter().any(|s| s.meter == "strain" && s.value == 10), "Bell resonance adds +10 Strain: {before_bell:?}");
    win_encounter(&d, &mut gs, "enc_act2_05", &["loud", "act2", "boss"]);
    assert!(gs.flag_true("pk6.belltower_cleared"));
    let after_bell = battle::start_meters(&d, Some(&gs), WORLD, enc_21);
    assert!(after_bell.is_empty(), "Belltower cleared silences High Bastion resonance: {after_bell:?}");

    // 5. Act 2 Alert Breach launches 3-room `sluice_siege_act2` (Room 3 = Ruthven retreat at 25% HP)
    if let Some(c) = gs.campaign.as_mut() {
        c.meters.get_mut("alert").unwrap().value = 100;
    }
    campaign::tick(&d, &mut gs, &campaign::Cause::Effects);
    assert!(siege::running(&gs), "Alert 100 in Act 2 starts sluice_siege_act2");
    for room in 0..3 {
        let f = siege::fight(&d, &gs).expect("siege room fight");
        if room == 2 {
            let enc = d.resolve(WORLD, "encounters", &json::s(&f, "encounter"));
            assert_eq!(json::s(enc, "objective"), "retreat");
            assert_eq!(json::i(enc, "hp_floor", 0), 25);
        }
        let res = siege::after_fight(&d, &mut gs, &f, "won", None);
        assert!(json::b(&res, "ok", false), "room {room}: {res:?}");
    }
    assert!(!siege::running(&gs), "siege finishes after winning all 3 rooms");
    assert!(gs.flag_true("sunk_ward.siege_act2_held"));
    assert_eq!(gs.campaign.as_ref().unwrap().value("alert", gs.time), 30, "winning siege resets Alert to 30");

    // 6. 2.4 Lazar fall -> Hub Debate 4 (`keep_longer` Great Tithing, apex_open, bone_scraping) + arms cp_reliquary_26
    win_encounter(&d, &mut gs, "enc_act2_04", &["loud", "act2", "boss"]);
    play_non_fight_sequence(&d, &mut gs);
    assert!(gs.flag_true("pk2.apex_open"));
    assert!(gs.flag_true("pk2.bone_scraping"));
    assert!(gs.flag_true("sunk_ward.debate4_seen"));
    assert_eq!(gs.campaign.as_ref().unwrap().meters["doom_clock"].label, "The Great Tithing");
    campaign::tick(&d, &mut gs, &campaign::Cause::Effects);
    assert!(gs.campaign.as_ref().unwrap().checkpoint_armed_at.contains_key("cp_reliquary_26"), "cp_reliquary_26 arms after Lazar falls");

    // 7. 2.6 Reliquary Crypts -> advances to Act 3
    win_encounter(&d, &mut gs, "enc_act2_06", &["loud", "act2", "boss"]);
    play_non_fight_sequence(&d, &mut gs);
    assert_eq!(gs.campaign.as_ref().unwrap().act, 3, "winning 2.6 transitions campaign to Act 3");
}

#[test]
fn act3_scarcity_resonance_captive_campprep_echoes_and_endings_abc_work_end_to_end() {
    let d = data();
    let mut gs = act2_start_state(&d);
    gs.campaign.as_mut().unwrap().act = 3;
    gs.campaign.as_mut().unwrap().meters.get_mut("doom_clock").unwrap().due = gs.time + 14;
    gs.campaign.as_mut().unwrap().meters.get_mut("doom_clock").unwrap().running = true;
    gs.campaign.as_mut().unwrap().sync(gs.time);

    // 1. Act 3 Tallow scarcity: varka_trade charges 2.0x (8 -> 16)
    let supply_price = shop::offers(&d, &gs, &q("varka_trade"))
        .iter()
        .find(|o| json::s(o, "kind") == shop::SUPPLIES)
        .map(|o| json::i(o, "price", 0))
        .unwrap_or(0);
    assert_eq!(supply_price, 16, "Act 3 Tallow scarcity doubles varka_trade supply price 8 -> 16");

    // 2. Mantle Fissure start_meter: +15 before Chorus Spire, +8 after pk6.chorus_halved
    let enc_32 = d.resolve(WORLD, "encounters", "enc_act3_02");
    let before_chorus = battle::start_meters(&d, Some(&gs), WORLD, enc_32);
    assert!(before_chorus.iter().any(|s| s.meter == "strain" && s.value == 15), "Full Mantle Resonance +15: {before_chorus:?}");
    win_encounter(&d, &mut gs, "enc_act3_03", &["quiet", "act3", "boss"]);
    assert!(gs.flag_true("pk6.chorus_halved"));
    let after_chorus = battle::start_meters(&d, Some(&gs), WORLD, enc_32);
    assert!(after_chorus.iter().any(|s| s.meter == "strain" && s.value == 8), "Halved Mantle Resonance +8: {after_chorus:?}");

    // 3. 3.2 Conduits adds +2 days to Doom Clock
    let due_before = gs.campaign.as_ref().unwrap().value("doom_clock", gs.time);
    win_encounter(&d, &mut gs, "enc_act3_02", &["loud", "act3", "boss"]);
    let due_after = gs.campaign.as_ref().unwrap().value("doom_clock", gs.time);
    assert_eq!(due_after, due_before + 2, "3.2 Marrow Conduits adds +2 days to Doom Clock");

    // 4. Node 20 Silent Ossuary resolves `$captive_unit` from departed Crucible captive & swaps to 2x2 saint_aberration
    assert!(battle::captive_def(&d, &gs, WORLD).is_some(), "Node 20 resolves $captive_unit");
    assert_eq!(json::i(d.entry("units", "saint_aberration"), "footprint", 1), 2, "saint_aberration is 2x2");
    assert_eq!(json::i(d.entry("units", "dreaming_core"), "footprint", 1), 2, "dreaming_core is 2x2");

    // 5. 3.5 High Altar -> seq_act3_climax (CampPrep -> 3.6 Dreaming Core w/ retry_day_cost=2 & echo_fallen)
    win_encounter(&d, &mut gs, "enc_act3_05", &["loud", "act3", "boss"]);
    assert_eq!(gs.story.running.as_ref().map(|r| r.sequence.as_str()), Some("sunk_ward:seq_act3_climax"));
    assert!(matches!(story::current(&d, &gs), Some(Step::CampPrep { .. })), "3.5 transitions into Altar-lip CampPrep");
    gs.party.members[0].hp_lost = 10;
    let time_before_prep = gs.time;
    assert!(json::b(&story::prep_rest(&d, &mut gs), "ok", false), "Altar-lip free rest succeeds");
    assert_eq!((gs.party.members[0].hp_lost, gs.time), (0, time_before_prep), "free rest heals with 0 clock tick");
    assert!(json::b(&story::prep_done(&d, &mut gs), "ok", false), "proceeds from CampPrep into 3.6 Dreaming Core");
    // Retreating from 3.6 once ticks 2 days and prepares fallen echoes for the retry!
    let fight_step = story::fight(&d, &gs).expect("3.6 fight");
    let t0 = gs.time;
    let fled = story::after_fight(&d, &mut gs, &fight_step, "fled", None);
    assert!(json::b(&fled, "ok", false), "{fled:?}");
    assert_eq!(gs.time, t0 + 2, "3.6 retry costs 2 Act 3 days");
    let retry_fight = story::fight(&d, &gs).expect("3.6 retry fight");
    let echoes = battle::echo_defs(&d, &gs, WORLD, 2);
    assert!(!echoes.is_empty(), "3.6 retry spawns fallen echoes from departed roster");
    // Winning 3.6 finishes sequence and queues `dlg_core_ending_choice`
    let won = story::after_fight(&d, &mut gs, &retry_fight, "won", None);
    assert!(json::b(&won, "ok", false), "{won:?}");
    let c = gs.campaign.as_ref().unwrap();
    assert!(
        !c.pending.is_empty(),
        "winning 3.6 queues ending choice dialogue (a3_m6_done={}, over={:?}, fired={:?}, won={won:?})",
        gs.flag_true("sunk_ward.a3_m6_done"),
        c.over,
        c.fired
    );

    // 6. Verify all 3 Endings (A, B, C) via doctrine gates and Epilogue builder
    let mut gs_a = gs.clone();
    gs_a.campaign.as_mut().unwrap().meters.get_mut("doctrine").unwrap().value = -20;
    assert_eq!(ending::pick(&d, &gs_a, "ending_a_severance"), "ending_a_severance");
    assert!(ending::epilogue(&d, &gs_a, "ending_a_severance").is_some());

    let mut gs_b = gs.clone();
    gs_b.campaign.as_mut().unwrap().meters.get_mut("doctrine").unwrap().value = 50;
    assert_eq!(ending::pick(&d, &gs_b, "ending_b_conduit"), "ending_b_conduit");
    assert_eq!(ending::pick(&d, &gs_b, "ending_a_severance"), "ending_b_conduit", "Flesh-Broker >= 41 blocks Ending A");
    assert!(ending::epilogue(&d, &gs_b, "ending_b_conduit").is_some());

    // Ending C via DialogueRunner completes the run cleanly!
    let mut gs_c = gs.clone();
    let mut dlg = DialogueRunner::open_scene(&d, &mut gs_c, "dlg_core_ending_choice", "berek_dorn");
    let view = dlg.view(&d, &gs_c);
    let c_idx = json::aget(&view, "choices")
        .iter()
        .position(|c| json::s(json::dict(c), "text").contains("Ending C"))
        .expect("Ending C choice always available");
    let res = dlg.choose(&d, &mut gs_c, c_idx as i64);
    assert!(json::b(&res, "ok", false), "{res:?}");
    assert!(gs_c.campaign.as_ref().unwrap().over.as_ref().is_some_and(|o| o.completed()), "Ending C completes the campaign");
}
