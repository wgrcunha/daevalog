//! Estimates each heal's overheal by following players' HP (packets and assumptions: docs/overheal.md).

use std::collections::HashMap;

use a2tools::capture::stream_processor::read_varint;
use a2tools::combat::data_storage::{DataStorage, HealSkillData};
use a2tools::entity::skill_group::restores_resource;
use tracing::trace;

/// A2Tools stamps a heal just after we see its frame; live, the clock can move in between.
const SAME_HEAL_MS: i64 = 250;
const ENTITY_IDS: std::ops::RangeInclusive<i32> = 100..=9_999_999;
const MAX_PLAYER_HP: i32 = 50_000_000;
/// Item ids of theostones, which would read as monster skills.
const THEOSTONES: std::ops::RangeInclusive<i32> = 3_000_000..=3_099_999;
const MONSTER_SKILLS: std::ops::RangeInclusive<i32> = 1_000_000..=9_999_999;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Event {
    Reading {
        id: i32,
        hp: i64,
        max: Option<i64>,
    },
    Heal {
        healer: i32,
        target: i32,
        amount: i64,
    },
    Damage {
        target: i32,
        amount: i64,
    },
    Spawn {
        id: i32,
        faction: u8,
    },
    Gone(i32),
}

#[derive(Debug, Clone, Copy)]
struct Hp {
    now: i64,
    max: Option<i64>,
    at: i64,
}

#[derive(Debug, Clone, Copy)]
struct Heal {
    at: i64,
    /// None when the target's max HP isn't known.
    overheal: Option<i64>,
}

/// How much of some healing the estimate covers, and the overheal in it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Estimate {
    pub covered: i64,
    pub overheal: i64,
}

impl Estimate {
    pub fn add(&mut self, other: Estimate) {
        self.covered += other.covered;
        self.overheal += other.overheal;
    }

    /// Overheal over covered healing; None when nothing was covered.
    pub fn rate(self) -> Option<f64> {
        (self.covered > 0).then_some(self.overheal as f64 / self.covered as f64)
    }
}

#[derive(Default)]
pub struct Overheal {
    hp: HashMap<i32, Hp>,
    factions: HashMap<i32, u8>,
    /// By healer and raw amount, in the order they came.
    heals: HashMap<(i32, i64), Vec<Heal>>,
}

impl Overheal {
    /// One game frame, before A2Tools books it.
    pub fn frame(&mut self, packet: &[u8], now: i64, storage: &DataStorage) {
        for event in events(packet) {
            self.apply(event, now, storage);
        }
    }

    fn apply(&mut self, event: Event, now: i64, storage: &DataStorage) {
        let zone_reset = storage.last_zone_reset_ms();
        match event {
            Event::Reading { id, hp, max } => {
                let known = self.fresh(id, zone_reset);
                trace!("{now} {event:?}, tracked {known:?}");
                // HP above the last known max: it was raised, to what we don't know.
                let max = max.or(known.and_then(|k| k.max).filter(|&max| max >= hp));
                self.hp.insert(
                    id,
                    Hp {
                        now: hp,
                        max,
                        at: now,
                    },
                );
            }
            Event::Damage { target, amount } => {
                if let Some(hp) = self.hp.get_mut(&target) {
                    hp.now = (hp.now - amount).max(0);
                    trace!("{now} {event:?}, now {hp:?}");
                }
            }
            Event::Heal {
                healer,
                target,
                amount,
            } => {
                if self.are_enemies(healer, target) {
                    return self.apply(Event::Damage { target, amount }, now, storage);
                }
                let known = self.fresh(target, zone_reset);
                if known.is_none_or(|k| k.max.is_none()) && !storage.is_known_player(target) {
                    // A hit on a monster: only players are healed.
                    return;
                }
                let overheal = known.and_then(|k| {
                    let missing = (k.max? - k.now).max(0);
                    Some((amount - missing).max(0))
                });
                trace!("{now} {event:?}, tracked {known:?}, overheal {overheal:?}");
                if let Some(hp) = self.hp.get_mut(&target) {
                    hp.now += amount - overheal.unwrap_or(0);
                }
                let heals = self.heals.entry((healer, amount)).or_default();
                heals.push(Heal { at: now, overheal });
            }
            Event::Spawn { id, faction } => {
                self.factions.insert(id, faction);
            }
            Event::Gone(id) => {
                self.hp.remove(&id);
                self.factions.remove(&id);
            }
        }
    }

    /// A hit between players of both factions looks like a heal otherwise.
    fn are_enemies(&self, a: i32, b: i32) -> bool {
        let faction = |id| self.factions.get(&id);
        faction(a).zip(faction(b)).is_some_and(|(a, b)| a != b)
    }

    /// What we know of `id`, unless it's from before the last zone change.
    fn fresh(&mut self, id: i32, zone_reset: i64) -> Option<Hp> {
        if self.hp.get(&id).is_some_and(|hp| hp.at < zone_reset) {
            self.hp.remove(&id);
        }
        self.hp.get(&id).copied()
    }

    /// Forgets heals older than `oldest`, the first one A2Tools still has.
    pub fn forget_before(&mut self, oldest: i64) {
        self.heals.retain(|_, heals| {
            heals.retain(|h| h.at + SAME_HEAL_MS >= oldest);
            !heals.is_empty()
        });
    }

    /// The estimate for `healer`'s heals as A2Tools stored them, inside `windows`.
    pub fn estimate<'a>(
        &self,
        healer: i32,
        skills: impl IntoIterator<Item = &'a HealSkillData>,
        windows: &[(i64, i64)],
    ) -> Estimate {
        let mut ticks: Vec<(i64, i64)> = skills
            .into_iter()
            .flat_map(|s| s.ticks.iter().copied())
            .collect();
        ticks.sort_unstable();
        let mut taken: HashMap<i64, usize> = HashMap::new();
        let mut estimate = Estimate::default();
        for (at, amount) in ticks {
            let Some(heals) = self.heals.get(&(healer, amount)) else {
                continue;
            };
            let next = taken.entry(amount).or_default();
            while heals.get(*next).is_some_and(|h| h.at + SAME_HEAL_MS < at) {
                *next += 1;
            }
            let Some(heal) = heals.get(*next).filter(|h| h.at <= at) else {
                continue;
            };
            *next += 1;
            let inside = windows.iter().any(|(from, to)| (from..=to).contains(&&at));
            if let Some(overheal) = heal.overheal.filter(|_| inside) {
                estimate.covered += amount;
                estimate.overheal += overheal;
            }
        }
        estimate
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn varint(&mut self) -> Option<i32> {
        let v = read_varint(self.data, self.at);
        if v.length <= 0 || v.value < 0 {
            return None;
        }
        self.at += v.length as usize;
        Some(v.value)
    }

    fn id(&mut self) -> Option<i32> {
        self.varint().filter(|id| ENTITY_IDS.contains(id))
    }

    fn u8(&mut self) -> Option<u8> {
        let v = *self.data.get(self.at)?;
        self.at += 1;
        Some(v)
    }

    fn u32(&mut self) -> Option<u32> {
        let v = self.data.get(self.at..self.at + 4)?;
        self.at += 4;
        Some(u32::from_le_bytes(v.try_into().ok()?))
    }

    fn rest(&self) -> &[u8] {
        self.data.get(self.at..).unwrap_or_default()
    }
}

fn events(packet: &[u8]) -> Vec<Event> {
    let mut r = Reader {
        data: packet,
        at: 0,
    };
    if r.varint().is_none() {
        return Vec::new();
    }
    let Some(opcode) = packet.get(r.at..r.at + 2) else {
        return Vec::new();
    };
    r.at += 2;
    let mut out = match opcode {
        [0x1B, 0x92] => party_hp(&mut r).into_iter().collect(),
        [0x05, 0x38] => tick(&mut r).into_iter().collect(),
        [0x04, 0x38] => hits(&mut r),
        [0x42, 0x36] => gone(&mut r).into_iter().collect(),
        _ => Vec::new(),
    };
    out.extend(hp_records(packet));
    let spawns = crate::pvp::factions(packet).into_iter();
    out.extend(spawns.map(|(id, faction)| Event::Spawn { id, faction }));
    out
}

fn party_hp(r: &mut Reader) -> Option<Event> {
    let (id, hp, max) = (r.id()?, r.varint()?, r.varint()?);
    (1..=MAX_PLAYER_HP)
        .contains(&max)
        .then_some(Event::Reading {
            id,
            hp: hp.into(),
            max: Some(max.into()),
        })
}

fn hp_records(packet: &[u8]) -> Vec<Event> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = packet[at..].iter().position(|&b| b == 0x8D) {
        at += found + 1;
        let mut r = Reader { data: packet, at };
        if let Some(event) = hp_record(&mut r) {
            out.push(event);
            at = r.at;
        }
    }
    out
}

fn hp_record(r: &mut Reader) -> Option<Event> {
    let id = r.id()?;
    if [r.u8()?, r.u8()?, r.u8()?] != [0x02, 0x01, 0x00] {
        return None;
    }
    let hp = r.u32()?;
    (r.u32()? == 0 && hp <= MAX_PLAYER_HP as u32).then_some(Event::Reading {
        id,
        hp: hp.into(),
        max: None,
    })
}

fn tick(r: &mut Reader) -> Option<Event> {
    let target = r.id()?;
    let effect = r.u8()?;
    let healer = r.varint()?;
    r.varint()?;
    let skill = (r.u32()? / 100) as i32;
    let amount = i64::from(r.varint()?);
    if amount == 0 || restores_resource(skill) {
        return None;
    }
    match effect {
        0x01 | 0x09 | 0x0B => Some(Event::Heal {
            healer,
            target,
            amount,
        }),
        0x02 | 0x0A => Some(Event::Damage { target, amount }),
        _ => None,
    }
}

/// `42 36  id varint, 0 varint, flag varint`: flag 7 is an entity leaving.
fn gone(r: &mut Reader) -> Option<Event> {
    let id = r.id()?;
    r.varint()?;
    (r.varint()? == 7).then_some(Event::Gone(id))
}

/// A `04 38` frame's records: the first, then any chained by `01 00`.
fn hits(r: &mut Reader) -> Vec<Event> {
    let mut out = Vec::new();
    loop {
        if r.rest().starts_with(&[0x01, 0x00]) {
            r.at += 2;
        } else if !out.is_empty() {
            break;
        }
        match hit(r) {
            Some(Some(event)) => out.push(event),
            Some(None) if r.rest().starts_with(&[0x01, 0x00]) => {}
            _ => break,
        }
    }
    out
}

/// One `04 38` record; `Some(None)` when it read fine but moved no HP.
fn hit(r: &mut Reader) -> Option<Option<Event>> {
    let target = r.id()?;
    let switch = r.varint()?;
    r.varint()?;
    let actor = r.id()?;
    let skill = r.u32()? as i32;
    r.u8()?;
    r.varint()?;
    // The game's plotter (`flags, HP varint, angle`) sits inside this stretch when bit 0x02 is set.
    let stretch = match switch & 0x0F {
        4 => 8,
        5 => 12,
        6 => 10,
        7 => 14,
        _ => return None,
    };
    if switch & 0x02 != 0 {
        r.u8()?;
        r.varint()?;
        r.at += stretch - 2;
    } else {
        r.at += stretch;
    }
    let (first, mut amount) = (r.varint()?, r.varint()?);
    if first == 0 {
        amount = r.varint()?;
    }
    if switch & 0x0F == 4 && !r.rest().starts_with(&[0x01, 0x00]) {
        r.varint()?;
    }
    if switch & 0x20 != 0 {
        for _ in 0..r.varint()? {
            r.varint()?;
        }
    }
    let amount = i64::from(amount);
    let by_monster = MONSTER_SKILLS.contains(&skill) && !THEOSTONES.contains(&skill);
    if amount == 0 || restores_resource(skill) || (by_monster && actor == target) {
        return Some(None);
    }
    Some(Some(if by_monster {
        Event::Damage { target, amount }
    } else {
        Event::Heal {
            healer: actor,
            target,
            amount,
        }
    }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use a2tools::capture::stream_processor::StreamProcessor;
    use a2tools::i18n::lookup::{NpcLookup, SkillLookup};

    use super::*;

    const HEALER: i32 = 2260;
    const MATE: i32 = 2259;
    const SPIRIT: i32 = 61_001;
    const MONSTER: i32 = 47_573;
    const HEAL: i32 = 17_120_000;
    const HOT: u8 = 0x0B;
    const INSTANT: u8 = 0x09;
    const POISON: u8 = 0x02;
    const ALWAYS: [(i64, i64); 1] = [(0, i64::MAX)];

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn varint(mut v: i32) -> Vec<u8> {
        let mut out = Vec::new();
        while v >= 0x80 {
            out.push(v as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
        out
    }

    /// The length varint counts three bytes more than the frame has.
    fn framed(body: &[u8]) -> Vec<u8> {
        let mut out = vec![(body.len() + 4) as u8];
        assert!(out[0] < 0x80);
        out.extend(body);
        out
    }

    fn party_hp(id: i32, hp: i32, max: i32) -> Vec<u8> {
        framed(&[vec![0x1B, 0x92], varint(id), varint(hp), varint(max)].concat())
    }

    fn live_hp(id: i32, hp: u32) -> Vec<u8> {
        let (id, hp) = (varint(id), hp.to_le_bytes());
        framed(&[&[0x00, 0x8D], &id[..], &[2, 1, 0], &hp, &[0; 4]].concat())
    }

    fn tick(target: i32, effect: u8, actor: i32, skill: i32, amount: i32) -> Vec<u8> {
        let skill = (skill as u32 * 100).to_le_bytes().to_vec();
        let (target, actor) = (varint(target), varint(actor));
        let body = [
            vec![0x05, 0x38],
            target,
            vec![effect],
            actor,
            vec![0],
            skill,
        ];
        framed(&[body.concat(), varint(amount)].concat())
    }

    /// A direct `04 38` record in the layout of a real one (switch 4).
    fn direct(target: i32, actor: i32, skill: i32, amount: i32) -> Vec<u8> {
        let mut body = [vec![0x04, 0x38], varint(target), vec![4, 0], varint(actor)].concat();
        body.extend(skill.to_le_bytes());
        body.extend(hex("5d 02 109aa06501000000 dc51"));
        body.extend(varint(amount));
        body.extend(hex("01 0100"));
        framed(&body)
    }

    /// The tracker and A2Tools' parser on the same frames.
    struct Game {
        storage: Arc<DataStorage>,
        parser: StreamProcessor,
        tracker: Overheal,
        now: i64,
    }

    impl Game {
        fn new() -> Self {
            let storage = Arc::new(DataStorage::new());
            for id in [HEALER, MATE] {
                let mut p = a2tools::entity::damage_packet::ParsedDamagePacket::new();
                p.set_actor_id(id);
                p.set_target_id(MONSTER);
                p.set_skill_code(17_010_000);
                p.set_damage(1);
                p.set_timestamp(1);
                storage.append_damage(p);
            }
            storage.append_mob(MONSTER, 2_980_040);
            let parser = StreamProcessor::new(
                storage.clone(),
                Arc::new(SkillLookup::new()),
                Arc::new(NpcLookup::new()),
            );
            Self {
                storage,
                parser,
                tracker: Overheal::default(),
                now: 1_000,
            }
        }

        fn send(&mut self, frame: Vec<u8>) {
            self.now += 1_000;
            self.tracker.frame(&frame, self.now, &self.storage);
            // Live, A2Tools stamps the heal a moment later.
            self.parser.set_override_timestamp(Some(self.now + 2));
            assert_eq!(self.parser.consume_stream(&frame), frame.len());
        }

        /// Raw healing as A2Tools has it, then the covered part and its overheal.
        fn healing(&self, healer: i32) -> (i64, i64, i64) {
            let snapshot = self.storage.get_heal_snapshot();
            let Some(skills) = snapshot.get(&healer) else {
                return (0, 0, 0);
            };
            let raw = skills.values().map(|s| s.total_heal).sum();
            let e = self.tracker.estimate(healer, skills.values(), &ALWAYS);
            (raw, e.covered, e.overheal)
        }
    }

    #[test]
    fn a_heal_that_fits_has_no_overheal() {
        let mut g = Game::new();
        g.send(party_hp(MATE, 5_000, 10_000));
        g.send(tick(MATE, INSTANT, HEALER, HEAL, 3_000));
        assert_eq!(g.healing(HEALER), (3_000, 3_000, 0));
    }

    #[test]
    fn a_heal_past_max_hp_overheals_by_the_rest() {
        let mut g = Game::new();
        g.send(party_hp(MATE, 9_000, 10_000));
        g.send(direct(MATE, HEALER, HEAL, 3_000));
        assert_eq!(g.healing(HEALER), (3_000, 3_000, 2_000));
    }

    #[test]
    fn a_heal_on_someone_at_full_hp_is_all_overheal() {
        let mut g = Game::new();
        g.send(party_hp(MATE, 10_000, 10_000));
        g.send(direct(MATE, HEALER, HEAL, 3_000));
        assert_eq!(g.healing(HEALER), (3_000, 3_000, 3_000));
    }

    #[test]
    fn heals_in_a_row_fill_the_same_gap_once() {
        let mut g = Game::new();
        g.send(party_hp(MATE, 8_000, 10_000));
        g.send(direct(MATE, HEALER, HEAL, 1_500));
        g.send(direct(MATE, HEALER, HEAL, 1_500));
        assert_eq!(g.healing(HEALER), (3_000, 3_000, 1_000));
        for _ in 0..3 {
            g.send(tick(MATE, HOT, HEALER, HEAL, 200));
        }
        assert_eq!(g.healing(HEALER), (3_600, 3_600, 1_600));
    }

    #[test]
    fn hot_ticks_fill_up_to_max_hp() {
        let mut g = Game::new();
        g.send(party_hp(MATE, 9_500, 10_000));
        for _ in 0..4 {
            g.send(tick(MATE, HOT, HEALER, HEAL, 200));
        }
        assert_eq!(g.healing(HEALER), (800, 800, 300));
    }

    #[test]
    fn damage_between_readings_makes_room() {
        let mut g = Game::new();
        g.send(party_hp(MATE, 10_000, 10_000));
        g.send(direct(MATE, MONSTER, 1_607_550, 1_258));
        g.send(tick(MATE, POISON, MONSTER, 1_200_012, 42));
        g.send(direct(MATE, HEALER, HEAL, 2_000));
        assert_eq!(g.healing(HEALER), (2_000, 2_000, 700));
    }

    #[test]
    fn a_reading_from_the_game_wins_over_the_tracked_hp() {
        let mut g = Game::new();
        g.send(party_hp(MATE, 10_000, 10_000));
        g.send(live_hp(MATE, 4_000));
        g.send(direct(MATE, HEALER, HEAL, 5_000));
        assert_eq!(g.healing(HEALER), (5_000, 5_000, 0));
        // Same max HP, now 9,000 of it.
        g.send(direct(MATE, HEALER, HEAL, 5_000));
        assert_eq!(g.healing(HEALER), (10_000, 10_000, 4_000));
    }

    #[test]
    fn without_max_hp_a_heal_is_unknown() {
        let mut g = Game::new();
        g.send(direct(MATE, HEALER, HEAL, 700));
        g.send(live_hp(MATE, 9_000));
        g.send(direct(MATE, HEALER, HEAL, 700));
        assert_eq!(g.healing(HEALER), (1_400, 0, 0));
        g.send(party_hp(MATE, 10_000, 10_000));
        g.send(direct(MATE, HEALER, HEAL, 700));
        assert_eq!(g.healing(HEALER), (2_100, 700, 700));
    }

    #[test]
    fn hp_above_the_known_max_makes_the_max_unknown() {
        let mut g = Game::new();
        g.send(party_hp(MATE, 9_000, 10_000));
        g.send(live_hp(MATE, 11_000));
        g.send(direct(MATE, HEALER, HEAL, 2_000));
        assert_eq!(g.healing(HEALER), (2_000, 0, 0));
    }

    #[test]
    fn an_enemy_players_hit_is_damage() {
        let mut g = Game::new();
        let foe = 3_001;
        g.send(party_hp(MATE, 10_000, 10_000));
        for (id, faction) in [(MATE, 2), (foe, 1)] {
            let spawn = Event::Spawn { id, faction };
            g.tracker.apply(spawn, g.now, &g.storage);
        }
        g.send(direct(MATE, foe, 11_010_000, 4_000));
        g.send(direct(MATE, HEALER, HEAL, 4_500));
        assert_eq!(g.healing(foe), (4_000, 0, 0));
        assert_eq!(g.healing(HEALER), (4_500, 4_500, 500));
    }

    #[test]
    fn a_theostone_is_not_a_monsters_hit() {
        let frame = direct(MATE, HEALER, 3_000_017, 800);
        assert!(matches!(
            events(&frame)[..],
            [Event::Heal { amount: 800, .. }]
        ));
    }

    #[test]
    fn someone_who_left_is_unknown_until_the_next_reading() {
        let mut g = Game::new();
        g.send(party_hp(MATE, 9_000, 10_000));
        g.send(framed(
            &[vec![0x42, 0x36], varint(MATE), vec![0, 7]].concat(),
        ));
        g.send(direct(MATE, HEALER, HEAL, 700));
        assert_eq!(g.healing(HEALER), (700, 0, 0));
    }

    #[test]
    fn a_summons_heals_are_estimated_under_its_own_id() {
        let mut g = Game::new();
        g.storage.append_summon(HEALER, SPIRIT);
        g.send(party_hp(MATE, 9_900, 10_000));
        g.send(tick(MATE, HOT, SPIRIT, HEAL, 300));
        assert_eq!(g.healing(SPIRIT), (300, 300, 200));
        assert_eq!(g.healing(HEALER), (0, 0, 0));
    }

    #[test]
    fn mp_restores_are_not_heals() {
        // Real records, from A2Tools' `mp_restores_are_not_healing`.
        for record in [
            "994f0400ca8203323f0301060293af446501000000ac52140100",
            "e3150400e315877af0005302c7dcef5d01000000865d1e0100",
        ] {
            let frame = framed(&[hex("0438"), hex(record)].concat());
            assert_eq!(events(&frame), vec![], "{record}");
        }
    }

    #[test]
    fn real_records_read_as_a2tools_reads_them() {
        let read = |record: &str| events(&framed(&hex(record)));
        assert_eq!(
            read("0538b12701b127b601032c530bb739"),
            vec![Event::Heal {
                healer: 5041,
                target: 5041,
                amount: 7_351
            }]
        );
        assert_eq!(
            read("0438D14B0600D5F3027E871800020202000243ED940901000000904EEA090100"),
            vec![Event::Damage {
                target: 9681,
                amount: 1_258
            }]
        );
        // Regeneration with a two-byte HP in the plotter.
        assert_eq!(
            read("0438ed080600f0ef04bab51200010220b10102b3fc4e0701000000904ef9060100"),
            vec![Event::Damage {
                target: 1133,
                amount: 889
            }]
        );
    }

    #[test]
    fn heals_outside_the_windows_do_not_count_and_old_ones_are_forgotten() {
        let mut g = Game::new();
        g.send(party_hp(MATE, 10_000, 10_000));
        g.send(direct(MATE, HEALER, HEAL, 500));
        g.send(direct(MATE, HEALER, HEAL, 500));
        let last = g.now;
        let snapshot = g.storage.get_heal_snapshot();
        let skills = || snapshot[&HEALER].values();
        let only_last = [(last, last + 10)];
        let one = Estimate {
            covered: 500,
            overheal: 500,
        };
        assert_eq!(g.tracker.estimate(HEALER, skills(), &only_last), one);
        g.tracker.forget_before(last);
        assert_eq!(g.tracker.estimate(HEALER, skills(), &ALWAYS), one);
    }
}
