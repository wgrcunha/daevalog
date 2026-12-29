//! Turns A2Tools' combat aggregates into the compact state the overlay
//! draws: ranked players, the focused player's skills, the target's HP, the
//! fight timer and ping.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use a2tools::combat::data_storage::{DataStorage, PartyMember};
use a2tools::combat::dps_calculator::DpsCalculator;
use a2tools::combat::ping_tracker::PingTracker;
use a2tools::entity::dps_data::DpsData;
use a2tools::entity::job_class::JobClass;
use a2tools::entity::summon_resolver;
use parking_lot::Mutex;
use serde::Serialize;

use crate::dispatch::CaptureStatus;
use crate::overheal::{Estimate, Overheal};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlayerRow {
    pub id: i32,
    pub name: String,
    /// English class name, empty when unknown.
    pub job: String,
    /// Stable class key (GLADIATOR, CLERIC, ...) for colours and icons.
    pub job_key: String,
    pub dps: f64,
    pub damage: f64,
    pub share: f64,
    /// Raw healing done inside the fight, overheal included.
    pub heal: i64,
    pub hps: f64,
    /// Percent of the healing of everyone listed.
    pub heal_share: f64,
    /// Estimated share of the healing that was overheal (0 to 1), from the heals whose target's max HP is known; None without any.
    pub overheal_rate: Option<f64>,
    /// HPS without that share.
    pub effective_hps: Option<f64>,
    /// How much of `heal` the estimate is based on, 0 to 1.
    pub overheal_coverage: f64,
    pub crit_rate: f64,
    pub is_local: bool,
    /// From the party roster; 0 for players outside your party.
    pub combat_power: i64,
    /// Times they went down this fight, as saved fights count them.
    pub deaths: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SkillRow {
    pub code: i32,
    pub name: String,
    pub damage: i64,
    pub hits: i32,
    pub share: f64,
    pub dps: f64,
    pub crit_rate: f64,
    pub back_rate: f64,
    pub is_dot: bool,
    /// Icon URL on the game's CDN; None for basic attacks.
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub id: i32,
    pub name: String,
    pub is_boss: bool,
    pub max_hp: i64,
    /// -1 when the game has not sent a live HP reading.
    pub current_hp: i64,
    pub damage_taken: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OverlayState {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub capture: CaptureStatus,
    pub ping_ms: Option<i32>,
    pub target_mode: String,
    pub target: Option<Target>,
    pub battle_time_ms: i64,
    pub players: Vec<PlayerRow>,
    /// Whose skills `skills` lists: the focused player, else you.
    pub skills_of: Option<i32>,
    pub skills: Vec<SkillRow>,
    /// "elyos" or "asmodian", from your server; None until the game says.
    pub faction: Option<&'static str>,
    /// The character you're playing; None until the game says.
    pub character: Option<String>,
}

/// One player's healing inside the shown fight.
#[derive(Debug, Clone, Default)]
struct Healing {
    amount: i64,
    estimate: Estimate,
    /// From the healing skills; None when only class-less ones (potions) healed.
    job: Option<JobClass>,
}

pub struct Meter {
    pub calc: DpsCalculator,
    storage: Arc<DataStorage>,
    ping: Arc<PingTracker>,
    overheal: Arc<Mutex<Overheal>>,
    pub focus: Option<i32>,
    details_gen: i64,
    details_focus: Option<i32>,
    details_targets: Vec<i32>,
    crit_by_actor: HashMap<i32, f64>,
    skills: Vec<SkillRow>,
    heals: BTreeMap<i32, Healing>,
    /// The shown fight's first and last hit (ms), from the last details refresh.
    fight: (i64, i64),
}

impl Meter {
    pub fn new(
        calc: DpsCalculator,
        storage: Arc<DataStorage>,
        ping: Arc<PingTracker>,
        overheal: Arc<Mutex<Overheal>>,
    ) -> Self {
        Self {
            calc,
            storage,
            ping,
            overheal,
            focus: None,
            details_gen: -1,
            details_focus: None,
            details_targets: Vec::new(),
            crit_by_actor: HashMap::new(),
            skills: Vec::new(),
            heals: BTreeMap::new(),
            fight: (0, 0),
        }
    }

    pub fn state(&mut self, capture: CaptureStatus) -> OverlayState {
        let dps: DpsData = self.calc.get_dps();
        let local = dps.local_player_id.map(|id| id as i32);
        let skills_of = self
            .focus
            .filter(|id| dps.map.contains_key(id) || self.heals.contains_key(id))
            .or(local);
        let targets: Vec<i32> = if dps.detail_target_ids.is_empty() {
            (dps.target_id != 0)
                .then_some(dps.target_id)
                .into_iter()
                .collect()
        } else {
            dps.detail_target_ids.clone()
        };
        let seconds = (dps.battle_time as f64 / 1000.0).max(1.0);

        // Per-skill details are heavier than the totals: redone only when
        // there was new damage, or the focus or targets changed.
        let generation = self.storage.damage_generation();
        if generation != self.details_gen
            || skills_of != self.details_focus
            || targets != self.details_targets
        {
            self.details_gen = generation;
            self.details_focus = skills_of;
            self.refresh_details(&dps, &targets, skills_of, seconds);
            self.details_targets = targets;
        }

        // A2Tools' window for a saved fight's deaths: its hits, plus 5s for a wipe.
        // shortcut: counted under the id each death was logged with, not mapped like a saved fight's; if your own churn ids, a death can miss your row.
        let deaths = if self.fight.0 > 0 {
            self.storage
                .deaths_between(self.fight.0, self.fight.1 + 5_000)
        } else {
            Vec::new()
        };
        // The roster's, like everyone else's: the live one sinks under a boss's
        // debuffs (193K read 148.5K on Judge Urahum, 2026-11-09). Solo, the live one.
        let combat_power = |id: i32, roster: i64| match crate::own_cp::get() {
            cp if cp > 0 && roster == 0 && Some(id) == local => cp,
            _ => roster,
        };
        let mut players: Vec<PlayerRow> = dps
            .map
            .iter()
            .map(|(&id, p)| PlayerRow {
                id,
                name: if p.nickname.is_empty() {
                    format!("#{id}")
                } else {
                    p.nickname.clone()
                },
                job: job_names(&p.job).1.to_string(),
                job_key: job_names(&p.job).0.to_string(),
                dps: p.dps,
                damage: p.amount,
                share: p.damage_contribution,
                heal: 0,
                hps: 0.0,
                heal_share: 0.0,
                overheal_rate: None,
                effective_hps: None,
                overheal_coverage: 0.0,
                crit_rate: self.crit_by_actor.get(&id).copied().unwrap_or(0.0),
                is_local: Some(id) == local,
                combat_power: combat_power(id, p.combat_power),
                deaths: 0,
            })
            .collect();
        let group_fight = dps.target_is_boss || self.storage.current_dungeon_id() > 0;
        self.add_healing(&mut players, local, seconds, group_fight, combat_power);
        players.retain(|p| p.damage > 0.0 || p.heal > 0);
        for p in &mut players {
            p.deaths = deaths.iter().filter(|d| d.0 == p.id).count();
        }
        players.sort_by(|a, b| b.damage.total_cmp(&a.damage).then(a.id.cmp(&b.id)));

        let target = (dps.target_id != 0).then(|| Target {
            id: dps.target_id,
            name: dps.target_name.clone(),
            is_boss: dps.target_is_boss,
            max_hp: dps.target_max_hp,
            current_hp: dps.target_current_hp,
            damage_taken: dps.target_total_damage,
        });

        OverlayState {
            kind: "state",
            capture,
            ping_ms: self.ping.current_ping_ms(),
            target_mode: dps.target_mode.clone(),
            target,
            battle_time_ms: dps.battle_time,
            players,
            skills_of,
            skills: self.skills.clone(),
            // Filled in by the main loop, which knows your characters.
            faction: None,
            character: self.storage.local_character_name(),
        }
    }

    /// Puts each healer's total on their row, adding rows for those who dealt no damage.
    fn add_healing(
        &self,
        players: &mut Vec<PlayerRow>,
        local: Option<i32>,
        seconds: f64,
        group_fight: bool,
        combat_power: impl Fn(i32, i64) -> i64,
    ) {
        let party = self.storage.get_party_members();
        let mut estimates: HashMap<i32, Estimate> = HashMap::new();
        for (&healer, healing) in &self.heals {
            let name = self.storage.get_nickname(healer).unwrap_or_default();
            let same = |p: &&mut PlayerRow| p.id == healer || (!name.is_empty() && p.name == name);
            if let Some(row) = players.iter_mut().find(same) {
                row.heal += healing.amount;
                estimates.entry(row.id).or_default().add(healing.estimate);
                if let Some(job) = healing.job.filter(|_| row.job_key.is_empty()) {
                    let (key, name) = job_names(job.class_name());
                    (row.job_key, row.job) = (key.to_string(), name.to_string());
                }
                continue;
            }
            let mine = local.filter(|&me| {
                me == healer
                    || (!name.is_empty() && self.storage.get_nickname(me).as_ref() == Some(&name))
            });
            let member = party.get(&name);
            if mine.is_none() && is_bystander(&name, healing.job, &party, group_fight) {
                continue;
            }
            let id = mine.unwrap_or(healer);
            estimates.entry(id).or_default().add(healing.estimate);
            let job = healing.job.or(member.and_then(|m| m.job));
            let (job_key, job) = job_names(job.map_or("", |j| j.class_name()));
            players.push(PlayerRow {
                id,
                name: if name.is_empty() {
                    format!("#{id}")
                } else {
                    name
                },
                job: job.to_string(),
                job_key: job_key.to_string(),
                dps: 0.0,
                damage: 0.0,
                share: 0.0,
                heal: healing.amount,
                hps: 0.0,
                heal_share: 0.0,
                overheal_rate: None,
                effective_hps: None,
                overheal_coverage: 0.0,
                crit_rate: 0.0,
                is_local: mine.is_some(),
                combat_power: combat_power(id, member.map_or(0, |m| m.combat_power)),
                deaths: 0,
            });
        }
        let total: i64 = players.iter().map(|p| p.heal).sum();
        for p in players.iter_mut().filter(|p| p.heal > 0) {
            p.hps = p.heal as f64 / seconds;
            p.heal_share = p.heal as f64 / total as f64 * 100.0;
            let estimate = estimates.get(&p.id).copied().unwrap_or_default();
            p.overheal_rate = estimate.rate();
            p.effective_hps = p.overheal_rate.map(|rate| p.hps * (1.0 - rate));
            p.overheal_coverage = estimate.covered as f64 / p.heal as f64;
        }
    }

    /// Everyone's healing inside `windows`, under the ids damage is shown under.
    fn healing_in(
        &self,
        windows: Vec<(i64, i64)>,
        dps: &DpsData,
        targets: &[i32],
        summons: &HashMap<i32, i32>,
    ) -> BTreeMap<i32, Healing> {
        let mut heals: BTreeMap<i32, Healing> = BTreeMap::new();
        if windows.is_empty() {
            return heals;
        }
        let mut row_ids: HashMap<i32, i32> = HashMap::new();
        let snapshot = self.storage.get_heal_snapshot();
        // After the snapshot: the tracker sees a heal before A2Tools stores it.
        let mut overheal = self.overheal.lock();
        let ticks = snapshot
            .values()
            .flat_map(|s| s.values())
            .flat_map(|s| &s.ticks);
        if let Some(oldest) = ticks.map(|t| t.0).min() {
            overheal.forget_before(oldest);
        }
        for (actor, skills) in snapshot {
            let mut estimate = overheal.estimate(actor, skills.values(), &windows);
            let owner = summon_resolver::resolve(actor, summons);
            for ((code, _), skill) in skills {
                // A heal has no target, so each tick is checked once against all the windows.
                let amount: i64 = skill
                    .ticks
                    .iter()
                    .filter(|(at, _)| windows.iter().any(|(from, to)| from <= at && at <= to))
                    .map(|(_, amount)| amount)
                    .sum();
                if owner <= 0 || amount <= 0 {
                    continue;
                }
                let id = *row_ids
                    .entry(owner)
                    .or_insert_with(|| self.row_id(owner, dps, targets));
                let healing = heals.entry(id).or_default();
                healing.amount += amount;
                healing.estimate.add(std::mem::take(&mut estimate));
                healing.job = healing.job.or(JobClass::convert_from_skill(code));
            }
        }
        heals
    }

    /// The row an actor's damage is on: A2Tools folds a summon it never saw spawn into its owner.
    fn row_id(&self, actor: i32, dps: &DpsData, targets: &[i32]) -> i32 {
        let name = self.storage.get_nickname(actor);
        if dps.map.contains_key(&actor)
            || name.is_some_and(|n| dps.map.values().any(|p| p.nickname == n))
        {
            return actor;
        }
        targets
            .iter()
            .flat_map(|&t| self.calc.get_hover_details(t, Some(&[actor])).skills)
            .map(|s| s.actor_id)
            .find(|&id| id != actor)
            .unwrap_or(actor)
    }

    fn refresh_details(
        &mut self,
        dps: &DpsData,
        targets: &[i32],
        skills_of: Option<i32>,
        seconds: f64,
    ) {
        let summons = self.storage.get_summon_data();
        let mut hits: HashMap<i32, (i64, i64)> = HashMap::new();
        let mut skills: HashMap<(i32, bool), SkillRow> = HashMap::new();
        let mut windows = Vec::new();
        self.fight = (0, 0);
        for &t in targets {
            let details = self.calc.get_hover_details(t, None);
            if details.start_time > 0 {
                let end = details.start_time + details.battle_time;
                windows.push((details.start_time, end));
                self.fight = match self.fight {
                    (0, _) => (details.start_time, end),
                    (s, e) => (s.min(details.start_time), e.max(end)),
                };
            }
            for s in &details.skills {
                let owner = summon_resolver::resolve(s.actor_id, &summons);
                if !s.is_dot {
                    let e = hits.entry(owner).or_default();
                    e.0 += s.crit as i64;
                    e.1 += s.time as i64;
                }
                if Some(owner) == skills_of {
                    let row = skills
                        .entry((s.code, s.is_dot))
                        .or_insert_with(|| SkillRow {
                            code: s.code,
                            name: s.name.clone(),
                            damage: 0,
                            hits: 0,
                            share: 0.0,
                            dps: 0.0,
                            crit_rate: 0.0,
                            back_rate: 0.0,
                            is_dot: s.is_dot,
                            icon: crate::icons::icon_url(s.code),
                        });
                    row.damage += s.dmg as i64;
                    row.hits += s.time;
                    // Rates are summed as counts here and divided below.
                    row.crit_rate += s.crit as f64;
                    row.back_rate += s.back as f64;
                }
            }
        }
        self.heals = self.healing_in(windows, dps, targets, &summons);
        self.crit_by_actor = hits
            .into_iter()
            .map(|(id, (crit, total))| {
                (
                    id,
                    if total > 0 {
                        crit as f64 / total as f64
                    } else {
                        0.0
                    },
                )
            })
            .collect();
        let total: i64 = skills.values().map(|s| s.damage).sum();
        let mut rows: Vec<SkillRow> = skills
            .into_values()
            .map(|mut s| {
                let n = s.hits.max(1) as f64;
                s.crit_rate = if s.is_dot { 0.0 } else { s.crit_rate / n };
                s.back_rate = if s.is_dot { 0.0 } else { s.back_rate / n };
                s.share = if total > 0 {
                    s.damage as f64 / total as f64
                } else {
                    0.0
                };
                s.dps = s.damage as f64 / seconds;
                s
            })
            .collect();
        rows.sort_by(|a, b| b.damage.cmp(&a.damage).then(a.code.cmp(&b.code)));
        self.skills = rows;
    }
}

/// Whether a healer who dealt no damage is a passer-by; `group_fight`: a boss or an instance.
pub fn is_bystander(
    name: &str,
    job: Option<JobClass>,
    party: &HashMap<String, PartyMember>,
    group_fight: bool,
) -> bool {
    if party.contains_key(name) {
        return false;
    }
    // Open-world parties send no roster, and a member's name can be missing.
    let could_be_yours = party.is_empty() || name.is_empty();
    job.is_none() || !group_fight || !could_be_yours
}

/// A2Tools names classes in Korean; the overlay wants a key and English.
pub fn job_names(job: &str) -> (&'static str, &'static str) {
    match job {
        "검성" | "Gladiator" => ("GLADIATOR", "Gladiator"),
        "수호성" | "Templar" => ("TEMPLAR", "Templar"),
        "궁성" | "Ranger" => ("RANGER", "Ranger"),
        "살성" | "Assassin" => ("ASSASSIN", "Assassin"),
        "마도성" | "Sorcerer" => ("SORCERER", "Sorcerer"),
        "치유성" | "Cleric" => ("CLERIC", "Cleric"),
        "정령성" | "Spiritmaster" | "Elementalist" => ("ELEMENTALIST", "Spiritmaster"),
        "호법성" | "Chanter" => ("CHANTER", "Chanter"),
        "권성" | "Brawler" | "Fighter" => ("FIGHTER", "Brawler"),
        _ => ("", ""),
    }
}

/// A server's faction: its id is 1xxx for Elyos, 2xxx for Asmodian.
pub fn faction_of(server_id: u16) -> Option<&'static str> {
    match server_id {
        1000..=1999 => Some("elyos"),
        2000..=2999 => Some("asmodian"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use a2tools::clock::set_override;
    use a2tools::combat::data_storage::{DataStorage, PartyMember};
    use a2tools::combat::dps_calculator::DpsCalculator;
    use a2tools::combat::ping_tracker::PingTracker;
    use a2tools::entity::damage_packet::ParsedDamagePacket;
    use a2tools::entity::job_class::JobClass;
    use a2tools::i18n::lookup::{NpcLookup, SkillLookup};

    use super::{Meter, OverlayState, PlayerRow, faction_of};

    const BOSS: i32 = 50_000;
    const ADD: i32 = 50_001;
    const GLADIATOR: i32 = 2259;
    const CLERIC: i32 = 2260;
    const GLADIATOR_HIT: i32 = 11_010_000;
    const CLERIC_HIT: i32 = 17_010_000;
    const CLERIC_HEAL: i32 = 17_120_000;
    const POTION: i32 = 1_900_001;

    fn hit(storage: &DataStorage, actor: i32, target: i32, skill: i32, at: i64) {
        let mut p = ParsedDamagePacket::new();
        p.set_actor_id(actor);
        p.set_target_id(target);
        p.set_skill_code(skill);
        p.set_damage(500);
        p.set_timestamp(at);
        storage.append_damage(p);
    }

    /// A Gladiator (you) hits the boss from 1s to 11s; the Cleric never does.
    fn fight() -> Arc<DataStorage> {
        let storage = Arc::new(DataStorage::new());
        storage.append_nickname_authoritative(GLADIATOR, "Naicha");
        storage.append_nickname_authoritative(CLERIC, "Faffy");
        storage.set_local_player_id(Some(GLADIATOR.into()));
        storage.set_current_dungeon(600_011);
        hit(&storage, GLADIATOR, BOSS, GLADIATOR_HIT, 1_000);
        hit(&storage, GLADIATOR, BOSS, GLADIATOR_HIT, 11_000);
        storage
    }

    fn meter(storage: &Arc<DataStorage>, mode: &str) -> Meter {
        let ping = Arc::new(PingTracker::new());
        let mut calc = DpsCalculator::new(
            storage.clone(),
            Arc::new(SkillLookup::new()),
            Arc::new(NpcLookup::new()),
            ping.clone(),
        );
        calc.set_target_selection_mode(mode);
        Meter::new(calc, storage.clone(), ping, Default::default())
    }

    fn state(storage: &Arc<DataStorage>, mode: &str) -> OverlayState {
        meter(storage, mode).state(Default::default())
    }

    fn heals(state: &OverlayState) -> Vec<(i32, i64)> {
        state.players.iter().map(|p| (p.id, p.heal)).collect()
    }

    fn row(state: &OverlayState, id: i32) -> &PlayerRow {
        state.players.iter().find(|p| p.id == id).unwrap()
    }

    fn member(slot: u8, job: JobClass, combat_power: i64) -> PartyMember {
        PartyMember {
            slot,
            level: 45,
            gear_score: 1_700,
            combat_power,
            server_id: 0,
            dbid: 0,
            job: Some(job),
        }
    }

    #[test]
    fn a_server_id_names_its_faction() {
        assert_eq!(faction_of(1304), Some("elyos"));
        assert_eq!(faction_of(2014), Some("asmodian"));
        assert_eq!(faction_of(0), None);
    }

    #[test]
    fn a_healer_without_damage_has_a_row_with_their_healing() {
        let storage = fight();
        storage.append_heal(CLERIC, CLERIC_HEAL, 2_000, false, 2_000);
        storage.append_heal(CLERIC, CLERIC_HEAL, 1_000, true, 11_000);
        storage.append_heal(GLADIATOR, POTION, 1_000, false, 5_000);
        let state = state(&storage, "lastHitByMe");
        assert_eq!(heals(&state), vec![(GLADIATOR, 1_000), (CLERIC, 3_000)]);
        let cleric = row(&state, CLERIC);
        assert_eq!(
            (cleric.name.as_str(), cleric.job_key.as_str()),
            ("Faffy", "CLERIC")
        );
        assert_eq!((cleric.damage, cleric.dps, cleric.share), (0.0, 0.0, 0.0));
        assert_eq!((cleric.hps, cleric.heal_share), (300.0, 75.0));
        let you = row(&state, GLADIATOR);
        assert_eq!((you.damage, you.share, you.hps), (1_000.0, 100.0, 100.0));
    }

    #[test]
    fn heals_outside_the_fight_do_not_count() {
        let storage = fight();
        storage.append_heal(CLERIC, CLERIC_HEAL, 7_000, false, 999);
        storage.append_heal(CLERIC, CLERIC_HEAL, 100, false, 1_000);
        storage.append_heal(CLERIC, CLERIC_HEAL, 7_000, false, 11_001);
        assert_eq!(heals(&state(&storage, "lastHitByMe"))[1], (CLERIC, 100));

        let storage = fight();
        storage.append_heal(CLERIC, CLERIC_HEAL, 7_000, false, 999);
        assert_eq!(heals(&state(&storage, "lastHitByMe")), vec![(GLADIATOR, 0)]);
    }

    #[test]
    fn a_heal_after_the_last_hit_counts_from_the_next_one() {
        let storage = fight();
        let mut meter = meter(&storage, "lastHitByMe");
        meter.state(Default::default());
        storage.append_heal(CLERIC, CLERIC_HEAL, 700, false, 12_000);
        assert_eq!(
            heals(&meter.state(Default::default())),
            vec![(GLADIATOR, 0)]
        );
        hit(&storage, GLADIATOR, BOSS, GLADIATOR_HIT, 13_000);
        let state = meter.state(Default::default());
        assert_eq!(heals(&state), vec![(GLADIATOR, 0), (CLERIC, 700)]);
    }

    #[test]
    fn overlapping_targets_count_a_heal_once() {
        let storage = fight();
        hit(&storage, GLADIATOR, ADD, GLADIATOR_HIT, 6_000);
        hit(&storage, GLADIATOR, ADD, GLADIATOR_HIT, 9_000);
        // On both, on the boss only, and in the gap before a third target.
        storage.append_heal(CLERIC, CLERIC_HEAL, 100, false, 7_000);
        storage.append_heal(CLERIC, CLERIC_HEAL, 20, false, 2_000);
        storage.append_heal(CLERIC, CLERIC_HEAL, 5_000, false, 15_000);
        hit(&storage, GLADIATOR, ADD + 1, GLADIATOR_HIT, 20_000);
        assert_eq!(heals(&state(&storage, "allTargets"))[1], (CLERIC, 120));
    }

    #[test]
    fn a_summons_healing_is_its_owners() {
        let (linked, unlinked) = (70_001, 70_002);
        let storage = fight();
        hit(&storage, CLERIC, BOSS, CLERIC_HIT, 2_000);
        storage.append_summon(CLERIC, linked);
        storage.append_heal(linked, CLERIC_HEAL, 30, true, 3_000);
        // Never linked to its owner: its damage is folded into the only Cleric.
        storage.note_summon_spawn(unlinked);
        hit(&storage, unlinked, BOSS, CLERIC_HIT, 3_000);
        storage.append_heal(unlinked, CLERIC_HEAL, 4, true, 4_000);
        let state = state(&storage, "lastHitByMe");
        assert_eq!(heals(&state), vec![(GLADIATOR, 0), (CLERIC, 34)]);
        assert_eq!(row(&state, CLERIC).damage, 1_000.0);
    }

    #[test]
    fn a_healers_overheal_comes_from_the_covered_heals_only() {
        let hex = |s: &str| -> Vec<u8> {
            s.split(' ')
                .map(|b| u8::from_str_radix(b, 16).unwrap())
                .collect()
        };
        let storage = fight();
        let mut meter = meter(&storage, "lastHitByMe");
        let see = |frame: &str, at| meter.overheal.lock().frame(&hex(frame), at, &storage);
        // 88 before the Gladiator's max HP is known, then 400 on 900 of 1,000 HP.
        see("00 05 38 d3 11 09 d4 11 00 00 97 0a 66 58", 1_500);
        see("00 1b 92 d3 11 84 07 e8 07", 1_900);
        see("00 05 38 d3 11 09 d4 11 00 00 97 0a 66 90 03", 2_000);
        storage.append_heal(CLERIC, CLERIC_HEAL, 88, false, 1_500);
        storage.append_heal(CLERIC, CLERIC_HEAL, 400, false, 2_001);
        let state = meter.state(Default::default());
        let cleric = row(&state, CLERIC);
        assert_eq!((cleric.heal, cleric.hps), (488, 48.8));
        assert_eq!(cleric.overheal_rate, Some(0.75));
        assert!((cleric.effective_hps.unwrap() - 12.2).abs() < 1e-9);
        assert_eq!(cleric.overheal_coverage, 400.0 / 488.0);
    }

    #[test]
    fn without_an_estimate_there_is_no_overheal_rate() {
        let storage = fight();
        storage.append_heal(CLERIC, CLERIC_HEAL, 400, false, 2_000);
        let state = state(&storage, "lastHitByMe");
        let cleric = row(&state, CLERIC);
        assert_eq!((cleric.overheal_rate, cleric.effective_hps), (None, None));
        assert_eq!((cleric.hps, cleric.overheal_coverage), (40.0, 0.0));
    }

    #[test]
    fn passers_by_who_heal_get_no_row() {
        let (stranger, unnamed) = (3_001, 3_002);
        let storage = fight();
        storage.append_nickname_authoritative(stranger, "Passerby");
        storage.append_heal(stranger, POTION, 50, false, 2_000);
        assert_eq!(heals(&state(&storage, "lastHitByMe")), vec![(GLADIATOR, 0)]);

        storage.set_party_roster(
            vec![
                ("Naicha".into(), member(1, JobClass::Gladiator, 90_000)),
                ("Faffy".into(), member(2, JobClass::Cleric, 80_000)),
            ],
            true,
        );
        storage.hide_party_placeholders();
        for healer in [stranger, unnamed, CLERIC] {
            storage.append_heal(healer, CLERIC_HEAL, 10, false, 2_000);
        }
        let state = state(&storage, "lastHitByMe");
        let ids: Vec<_> = state.players.iter().map(|p| p.id).collect();
        assert_eq!(ids, vec![GLADIATOR, CLERIC, unnamed]);
        assert_eq!(row(&state, CLERIC).combat_power, 80_000);
    }

    #[test]
    fn a_healer_near_your_open_world_mob_gets_no_row() {
        const OPEN_WORLD_MAP: i32 = 1;
        let storage = fight();
        storage.note_map_load(OPEN_WORLD_MAP);
        assert_eq!(storage.current_dungeon_id(), 0);
        storage.append_heal(CLERIC, CLERIC_HEAL, 10, false, 2_000);
        assert_eq!(heals(&state(&storage, "lastHitByMe")), vec![(GLADIATOR, 0)]);
        hit(&storage, CLERIC, BOSS, CLERIC_HIT, 3_000);
        assert_eq!(heals(&state(&storage, "lastHitByMe"))[1], (CLERIC, 10));
    }

    #[test]
    fn a_healer_without_damage_can_be_focused() {
        let storage = fight();
        storage.append_heal(CLERIC, CLERIC_HEAL, 10, false, 2_000);
        let mut meter = meter(&storage, "lastHitByMe");
        assert_eq!(meter.state(Default::default()).skills_of, Some(GLADIATOR));
        meter.focus = Some(CLERIC);
        assert_eq!(meter.state(Default::default()).skills_of, Some(CLERIC));
    }

    #[test]
    fn a_row_counts_its_deaths_in_this_fight_only() {
        let storage = Arc::new(DataStorage::new());
        storage.append_nickname_authoritative(GLADIATOR, "Naicha");
        storage.append_nickname_authoritative(CLERIC, "Faffy");
        hit(&storage, GLADIATOR, BOSS, GLADIATOR_HIT, 1_000);
        hit(&storage, CLERIC, BOSS, GLADIATOR_HIT, 9_000);
        for (at, id, hp) in [
            (2_000, 2259, 5_000),
            (2_000, 2260, 5_000),
            (4_000, 2259, 0),
            (6_000, 2259, 2_500),
            (12_000, 2259, 0),
            (30_000, 2260, 0),
        ] {
            set_override(Some(at));
            storage.note_hp(id, hp);
        }
        set_override(None);
        storage.set_local_player_id(Some(GLADIATOR.into()));
        let state = state(&storage, "lastHitByMe");
        let deaths: Vec<_> = state.players.iter().map(|p| (p.id, p.deaths)).collect();
        // Naicha: down at 4s and again within 5s of the last hit (a wipe); Faffy's is long after.
        assert_eq!(deaths, vec![(2259, 2), (2260, 0)]);
    }
}
