//! Tracks what players have on and their HP, for the party frames and the Light of Protection alert (docs/buffs.md).

use std::collections::{HashMap, HashSet, VecDeque};

use a2tools::capture::abnormal::{self, Applied, Record};
use a2tools::capture::stream_processor::read_varint;
use a2tools::combat::data_storage::DataStorage;
use a2tools::entity::job_class::JobClass;
use serde::Serialize;

/// How long the buff has to be gone, so a recast or a map load's refresh shows nothing.
const MISSING_MS: i64 = 3_000;
/// In a fight for this long after your last hit on a monster, or its last on you.
const FIGHT_MS: i64 = 10_000;
/// A timer this far past its end was lost, not renewed.
const LAPSED_MS: i64 = 2_000;
/// Adds the clock difference is taken from.
/// After someone leaves the party, how long the rest have to send their HP again.
const LEFT_PARTY_MS: i64 = 30_000;
const CLOCK_SAMPLES: usize = 32;
/// Players can get ids under 100.
const ENTITY_IDS: std::ops::RangeInclusive<i32> = 1..=9_999_999;
const MAX_PLAYER_HP: i64 = 50_000_000;

const PLAYER_SPAWN: [u8; 2] = [0x45, 0x36];
const SELF_RECORD: [u8; 2] = [0x33, 0x36];
const OWN_STATS: [u8; 2] = [0x4A, 0x36];
const MAP_LOAD: [u8; 2] = [0x21, 0x36];
const LEFT_OR_DIED: [u8; 2] = [0x42, 0x36];
const HIT: [u8; 2] = [0x04, 0x38];
const PARTY_HP: [u8; 2] = [0x1B, 0x92];
const PARTY_MEMBER_LEFT: [u8; 2] = [0x1F, 0x92];
/// An open-world party ended, or a dungeon or raid one.
const PARTY_ENDED: [[u8; 2]; 2] = [[0x13, 0x92], [0x1D, 0x97]];

pub const LIGHT_OF_PROTECTION: u32 = 174_100_001;

/// Light of Protection: six specializations, each as the caster's toggle (..01) and the aura it gives (..11).
pub fn is_light_of_protection(abnormal: u32) -> bool {
    is_aura(abnormal, 174_100_000)
}

/// The Chanter's Undefeated Mantra, which Light of Protection doesn't stack with.
fn is_undefeated_mantra(abnormal: u32) -> bool {
    is_aura(abnormal, 181_900_000)
}

fn is_aura(abnormal: u32, first: u32) -> bool {
    abnormal
        .checked_sub(first)
        .is_some_and(|n| n < 600 && matches!(n % 100, 1 | 11))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Buff {
    pub abnormal: u32,
    pub caster: i32,
    /// On the server's clock; None when it never ends.
    pub end_ms: Option<i64>,
}

impl Buff {
    pub fn protects(&self) -> bool {
        is_light_of_protection(self.abnormal) || is_undefeated_mantra(self.abnormal)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hp {
    pub now: i64,
    /// Only a party record says it.
    pub max: Option<i64>,
}

#[derive(Debug, Default)]
pub struct Entity {
    pub buffs: HashMap<i32, Buff>,
    /// The game has said whether Light of Protection is on.
    pub settled: bool,
    pub dead: bool,
    /// Spawned as a player, so kept when they die.
    player: bool,
    /// Since when it has been settled as off.
    missing_since: Option<i64>,
}

impl Entity {
    // shortcut: whether the Mantra takes Light of Protection off isn't known, so it counts too.
    fn protected(&self) -> bool {
        self.buffs.values().any(Buff::protects)
    }

    fn set(&mut self, a: &Applied) {
        self.settled |= is_light_of_protection(a.abnormal);
        self.buffs.insert(
            a.instance,
            Buff {
                abnormal: a.abnormal,
                caster: a.caster,
                end_ms: a.end_ms,
            },
        );
    }

    fn die(&mut self) {
        self.dead = true;
        self.buffs.clear();
        self.missing_since = None;
    }

    fn update_missing(&mut self, now: i64) {
        if !self.settled || self.dead || self.protected() {
            self.missing_since = None;
        } else {
            self.missing_since.get_or_insert(now);
        }
    }
}

#[derive(Default)]
pub struct Buffs {
    entities: HashMap<i32, Entity>,
    hps: HashMap<i32, Hp>,
    /// The highest HP seen on you: the game never says your max.
    own_max_hp: i64,
    own_name: Option<String>,
    /// Who the game has sent party HP for, never you, and when it last did.
    party: HashMap<i32, i64>,
    /// When someone left the party; the game doesn't say who.
    member_left_ms: Option<i64>,
    /// Goes up when the game's connection closes.
    connection: u32,
    /// Everyone in sight was sent again, so anyone we don't have is out of it.
    seen_map_load: bool,
    left: HashSet<i32>,
    me: Option<i32>,
    /// Who A2Tools said you are at the last `update`; it hears of a new id after we do.
    told_me: Option<i32>,
    /// Who you hit, or were hit by, since the last `update`.
    traded_hits: HashSet<i32>,
    fought_ms: Option<i64>,
    /// Our clock less the server's at the latest adds; the smallest had the least delay.
    clock_gaps: VecDeque<i64>,
    /// Capture time of the last frame, the only clock a replay has.
    pub last_frame_ms: i64,
    message: Message,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Message {
    #[serde(rename = "type")]
    kind: &'static str,
    /// Your Light of Protection is off where you'd want it on.
    pub missing: bool,
    /// It's known to be on.
    on: bool,
}

impl Default for Message {
    fn default() -> Self {
        Self {
            kind: "protection",
            missing: false,
            on: false,
        }
    }
}

impl Buffs {
    /// One game frame.
    pub fn frame(&mut self, packet: &[u8], now: i64) {
        self.last_frame_ms = now;
        let at = read_varint(packet, 0).length;
        if at <= 0 {
            return;
        }
        let at = at as usize;
        let Some(opcode) = packet.get(at..at + 2) else {
            return;
        };
        let opcode = [opcode[0], opcode[1]];
        let mut body = Reader {
            data: packet,
            at: at + 2,
        };
        match opcode {
            abnormal::ADDED | abnormal::CHANGED | abnormal::REMOVED => {
                if let Some(record) = abnormal::parse(packet) {
                    self.apply(record, now);
                }
            }
            PLAYER_SPAWN | SELF_RECORD => {
                let Some(id) = body.id() else { return };
                if opcode == SELF_RECORD {
                    self.me = Some(id);
                }
                // The game reuses ids, so nothing from before a spawn holds.
                let spawned = Entity {
                    player: true,
                    ..Entity::default()
                };
                self.entities.insert(id, spawned);
                self.left.remove(&id);
                let known = self.me == Some(id) || self.party.contains_key(&id);
                // Someone dead may have revived out of sight; if not, a record says so next.
                self.hps.retain(|&i, hp| i != id || (known && hp.now > 0));
                if let Some(record) = abnormal::parse(packet) {
                    self.apply(record, now);
                }
            }
            OWN_STATS => self.me = body.id().or(self.me),
            MAP_LOAD => {
                let me = self.me;
                self.entities.retain(|&id, _| Some(id) == me);
                self.hps.retain(|&id, _| Some(id) == me);
                self.party.clear();
                self.left.clear();
                self.seen_map_load = true;
                for own in self.entities.values_mut() {
                    own.missing_since = None;
                    own.update_missing(now);
                }
            }
            LEFT_OR_DIED => self.left_or_died(&mut body),
            HIT => self.hit(&mut body),
            PARTY_HP => self.party_hp(&mut body, now),
            PARTY_MEMBER_LEFT => self.member_left_ms = Some(now),
            op if PARTY_ENDED.contains(&op) && packet[at + 2..] == [0, 0] => self.party.clear(),
            _ => {}
        }
        for (id, hp) in hp_records(packet) {
            self.hp(id, hp, now);
        }
    }

    fn apply(&mut self, record: Record, now: i64) {
        let id = match record {
            Record::Added(a) => {
                if let (Some(length), Some(end)) = (a.length_ms, a.end_ms) {
                    self.clock_gaps.push_back(now - (end - length));
                    if self.clock_gaps.len() > CLOCK_SAMPLES {
                        self.clock_gaps.pop_front();
                    }
                }
                self.entities.entry(a.entity).or_default().set(&a);
                a.entity
            }
            Record::Changed(a) => {
                self.entities.entry(a.entity).or_default().set(&a);
                a.entity
            }
            Record::Removed { entity, list } => {
                if let Some(e) = self.entities.get_mut(&entity) {
                    for r in list {
                        e.buffs.remove(&r.instance);
                    }
                }
                entity
            }
            Record::Listed { entity, list, .. } => {
                let e = self.entities.entry(entity).or_default();
                for a in &list {
                    e.set(a);
                }
                e.settled = true;
                entity
            }
            Record::Stats { .. } => return,
        };
        if let Some(e) = self.entities.get_mut(&id) {
            e.update_missing(now);
        }
    }

    /// `42 36  id varint, 0 varint, flag varint`: 1 came into view dead, 3 died, 7 left.
    fn left_or_died(&mut self, body: &mut Reader) {
        let (Some(id), Some(_), Some(flag)) = (body.id(), body.varint(), body.varint()) else {
            return;
        };
        match flag {
            1 | 3 => {
                if let Some(hp) = self.hps.get_mut(&id) {
                    hp.now = 0;
                }
                let known = self.me == Some(id) || self.party.contains_key(&id);
                match self.entities.get_mut(&id) {
                    Some(e) if e.player || known => e.die(),
                    _ => {
                        self.entities.remove(&id);
                    }
                }
            }
            7 => {
                self.entities.remove(&id);
                if self.party.contains_key(&id) {
                    self.left.insert(id);
                } else {
                    self.hps.remove(&id);
                }
            }
            _ => {}
        }
    }

    /// `04 38  target varint, switch varint, flag varint, actor varint, ...`
    fn hit(&mut self, body: &mut Reader) {
        let target = body.id();
        let (Some(_), Some(_), actor) = (body.varint(), body.varint(), body.id()) else {
            return;
        };
        if self.me.is_none() || target == actor {
            return;
        }
        if target == self.me {
            self.traded_hits.extend(actor);
        } else if actor == self.me {
            self.traded_hits.extend(target);
        }
    }

    /// `1b 92  id varint, HP varint, max HP varint`
    fn party_hp(&mut self, body: &mut Reader, now: i64) {
        let (Some(id), Some(hp), Some(max)) = (body.id(), body.varint(), body.varint()) else {
            return;
        };
        let (hp, max) = (i64::from(hp), i64::from(max));
        if !(1..=MAX_PLAYER_HP).contains(&max) || !(0..=max).contains(&hp) || self.me == Some(id) {
            return;
        }
        self.party.insert(id, now);
        self.hps.insert(
            id,
            Hp {
                now: hp,
                max: Some(max),
            },
        );
        self.hp(id, hp, now);
    }

    fn hp(&mut self, id: i32, hp: i64, now: i64) {
        if self.me == Some(id) {
            self.own_max_hp = self.own_max_hp.max(hp);
        }
        if let Some(known) = self.hps.get_mut(&id) {
            // Above the last stated max, it was raised to what we don't know.
            known.max = known.max.filter(|&max| hp <= max);
            known.now = hp;
        } else if self.me == Some(id) || self.entities.get(&id).is_some_and(|e| e.player) {
            self.hps.insert(id, Hp { now: hp, max: None });
        }
        let Some(e) = self.entities.get_mut(&id) else {
            return;
        };
        if hp == 0 {
            e.die();
        } else if e.dead {
            e.dead = false;
            e.update_missing(now);
        }
    }

    /// Buffs whose timer ran out with no record of it. If it was the last Light of Protection, we lost track of it.
    fn drop_lapsed(&mut self, now: i64) {
        let Some(gap) = self.clock_gap() else { return };
        for e in self.entities.values_mut() {
            let was_protected = e.protected();
            e.buffs
                .retain(|_, b| b.end_ms.is_none_or(|end| end + gap + LAPSED_MS > now));
            if was_protected && !e.protected() {
                e.settled = false;
            }
        }
    }

    /// The game closed its connection: its ids mean nothing in the next one.
    pub fn forget(&mut self) {
        *self = Self {
            last_frame_ms: self.last_frame_ms,
            message: self.message,
            connection: self.connection + 1,
            ..Self::default()
        };
    }

    fn clock_gap(&self) -> Option<i64> {
        self.clock_gaps.iter().min().copied()
    }

    /// When a buff ends on our clock; None when it doesn't or we can't tell.
    pub fn ends(&self, buff: &Buff) -> Option<i64> {
        Some(buff.end_ms? + self.clock_gap()?)
    }

    pub fn me(&self) -> Option<i32> {
        self.me
    }

    pub fn party(&self) -> impl Iterator<Item = i32> {
        self.party.keys().copied()
    }

    pub fn connection(&self) -> u32 {
        self.connection
    }

    pub fn entity(&self, id: i32) -> Option<&Entity> {
        self.entities.get(&id)
    }

    pub fn hp_of(&self, id: i32) -> Option<Hp> {
        self.hps.get(&id).copied()
    }

    pub fn own_max_hp(&self) -> i64 {
        self.own_max_hp
    }

    /// None stands for someone whose id the game hasn't given.
    pub fn is_away(&self, id: Option<i32>) -> bool {
        id.is_some_and(|id| self.left.contains(&id))
            || (self.seen_map_load && id.is_none_or(|id| !self.entities.contains_key(&id)))
    }

    /// Takes who you are and where; true when the message changed.
    pub fn update(&mut self, storage: &DataStorage, now: i64) -> bool {
        let told_me = storage.local_player_id().map(|id| id as i32);
        if self.me.is_none() || told_me != self.told_me {
            self.me = told_me.or(self.me);
        }
        self.told_me = told_me;
        if let Some(name) = storage.local_character_name()
            && self.own_name.as_ref() != Some(&name)
        {
            // Another character's max; a first name is the one already playing.
            if self.own_name.replace(name).is_some() {
                self.own_max_hp = self.me.and_then(|me| self.hp_of(me)).map_or(0, |hp| hp.now);
            }
        }
        self.drop_lapsed(now);
        if let Some(left) = self
            .member_left_ms
            .filter(|left| now - left >= LEFT_PARTY_MS)
        {
            self.party.retain(|_, last| *last > left);
            self.member_left_ms = None;
        }
        let is_monster = |id: &i32| storage.is_mob(*id) || storage.is_damage_target(*id);
        if self.traded_hits.drain().any(|id| is_monster(&id)) {
            self.fought_ms = Some(now);
        }
        let cleric = storage.local_profile().class == Some(JobClass::Cleric);
        let wanted = storage.current_dungeon_id() > 0
            || self.fought_ms.is_some_and(|at| now - at < FIGHT_MS);
        let own = self.me.and_then(|me| self.entities.get(&me));
        let missing_since = own.and_then(|own| own.missing_since);
        let before = self.message;
        self.message.on = own.is_some_and(Entity::protected);
        self.message.missing =
            cleric && wanted && missing_since.is_some_and(|since| now - since >= MISSING_MS);
        self.message != before
    }

    pub fn message(&self) -> Message {
        self.message
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn varint(&mut self) -> Option<i32> {
        let v = read_varint(self.data, self.at);
        if v.length <= 0 {
            return None;
        }
        self.at += v.length as usize;
        Some(v.value)
    }

    fn id(&mut self) -> Option<i32> {
        self.varint().filter(|id| ENTITY_IDS.contains(id))
    }
}

/// Every `8d  id varint, 02 01 00, HP u32, 00 00 00 00` in a frame: anyone's HP, yours included.
fn hp_records(packet: &[u8]) -> Vec<(i32, i64)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = packet[at..].iter().position(|&b| b == 0x8D) {
        at += found + 1;
        let mut r = Reader { data: packet, at };
        let Some(id) = r.id() else { continue };
        if let Some(&[0x02, 0x01, 0x00, a, b, c, d, 0x00, 0x00, 0x00, 0x00]) =
            packet.get(r.at..r.at + 11)
        {
            let hp = u32::from_le_bytes([a, b, c, d]).into();
            if hp <= MAX_PLAYER_HP {
                out.push((id, hp));
            }
            at = r.at + 11;
        }
    }
    out
}

#[cfg(test)]
pub mod test_frames {
    use super::*;

    /// 2100-01-01 in Korea: the end of a buff that never ends.
    const NEVER: i64 = 4_102_412_400_000;
    pub const TOGGLE: u32 = 174_100_301;
    pub const AURA: u32 = 174_100_311;

    pub fn varint(mut n: u32) -> Vec<u8> {
        let mut out = Vec::new();
        while n >= 0x80 {
            out.push(n as u8 | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
        out
    }

    pub fn frame(opcode: [u8; 2], body: &[u8]) -> Vec<u8> {
        let mut f = varint(body.len() as u32 + 6);
        f.extend(opcode);
        f.extend(body);
        f
    }

    /// An entry from its flags on. `timer`: length and end, on the server's clock.
    fn entry(instance: u32, abnormal: u32, timer: Option<(i64, i64)>, caster: i32) -> Vec<u8> {
        let (length, end) = timer.unwrap_or((-1, NEVER));
        let mut b = vec![0x13];
        b.extend(varint(instance));
        b.extend(abnormal.to_le_bytes());
        b.extend(length.to_le_bytes());
        b.extend(end.to_le_bytes());
        b.extend(varint(caster as u32));
        b.push(20);
        b.extend((abnormal / 10).to_le_bytes());
        b.push(0);
        for v in [100.0f32, 200.0, 300.0] {
            b.extend(v.to_le_bytes());
        }
        b
    }

    pub fn added(
        id: i32,
        instance: u32,
        abnormal: u32,
        timer: Option<(i64, i64)>,
        caster: i32,
    ) -> Vec<u8> {
        let mut b = varint(id as u32);
        b.push(1);
        b.extend(entry(instance, abnormal, timer, caster));
        frame(abnormal::ADDED, &b)
    }

    pub fn changed(
        id: i32,
        instance: u32,
        abnormal: u32,
        timer: Option<(i64, i64)>,
        caster: i32,
    ) -> Vec<u8> {
        let mut b = varint(id as u32);
        b.extend(entry(instance, abnormal, timer, caster));
        frame(abnormal::CHANGED, &b)
    }

    pub fn removed(id: i32, instance: u32) -> Vec<u8> {
        let mut b = varint(id as u32);
        b.extend([1, 2]);
        b.extend(varint(instance));
        b.push(1);
        frame(abnormal::REMOVED, &b)
    }

    /// A self record (`33 36`) or player spawn (`45 36`) with these endless abnormals on.
    pub fn listed(opcode: [u8; 2], id: i32, abnormals: &[u32]) -> Vec<u8> {
        let mut b = varint(id as u32);
        b.extend([0xAA; 8]);
        b.push(abnormals.len() as u8);
        for (i, &a) in abnormals.iter().enumerate() {
            b.extend(entry(i as u32 + 1, a, None, id));
        }
        b.push(0x0F);
        frame(opcode, &b)
    }

    pub fn self_record(id: i32, abnormals: &[u32]) -> Vec<u8> {
        listed(SELF_RECORD, id, abnormals)
    }

    pub fn left_or_died(id: i32, flag: u8) -> Vec<u8> {
        let mut b = varint(id as u32);
        b.extend([0, flag]);
        frame(LEFT_OR_DIED, &b)
    }

    pub fn hp(id: i32, hp: u32) -> Vec<u8> {
        let mut b = vec![0x8D];
        b.extend(varint(id as u32));
        b.extend([2, 1, 0]);
        b.extend(hp.to_le_bytes());
        b.extend([0; 4]);
        frame([0x00, 0x36], &b)
    }

    pub fn party_hp(id: i32, hp: u32, max: u32) -> Vec<u8> {
        let body = [varint(id as u32), varint(hp), varint(max)].concat();
        frame(PARTY_HP, &body)
    }

    pub fn spawned(id: i32, abnormals: &[u32]) -> Vec<u8> {
        listed(PLAYER_SPAWN, id, abnormals)
    }

    pub fn party_ended() -> Vec<u8> {
        frame(PARTY_ENDED[0], &[0, 0])
    }

    pub fn party_member_left() -> Vec<u8> {
        frame(PARTY_MEMBER_LEFT, &[3])
    }

    pub fn hit(target: i32, actor: i32) -> Vec<u8> {
        let mut b = varint(target as u32);
        b.extend([5, 0]);
        b.extend(varint(actor as u32));
        b.extend(17_010_000u32.to_le_bytes());
        frame(HIT, &b)
    }

    pub fn map_load() -> Vec<u8> {
        frame(MAP_LOAD, &[0; 28])
    }
}

#[cfg(test)]
mod tests {
    use super::test_frames::*;
    use super::*;

    const ME: i32 = 6759;
    const MOB: i32 = 50_000;
    const PASSIVE: u32 = 177_100_001;
    const MANTRA: u32 = 181_900_011;
    const DUNGEON: i32 = 600_011;
    const OPEN_WORLD_MAP: i32 = 1;

    struct Game {
        buffs: Buffs,
        storage: DataStorage,
    }

    impl Game {
        fn new(class: JobClass) -> Self {
            let storage = DataStorage::new();
            storage.set_local_identity_from_game(ME.into(), Some("Ariel".into()));
            storage.note_self_profile("Ariel", Some(class), None);
            storage.set_current_dungeon(DUNGEON);
            Self {
                buffs: Buffs::default(),
                storage,
            }
        }

        fn see(&mut self, at: i64, frame: Vec<u8>) -> &mut Self {
            self.buffs.frame(&frame, at);
            self
        }

        fn missing(&mut self, at: i64) -> bool {
            self.buffs.update(&self.storage, at);
            self.buffs.message().missing
        }
    }

    fn cleric() -> Game {
        Game::new(JobClass::Cleric)
    }

    #[test]
    fn knows_the_buffs_ids_from_its_neighbours() {
        let game = (1..=5)
            .flat_map(|s| [s * 100 + 1, s * 100 + 11])
            .chain([1, 11]);
        for n in game {
            assert!(is_light_of_protection(174_100_000 + n));
            assert!(is_undefeated_mantra(181_900_000 + n));
        }
        // Light of Regeneration, which Spanish calls "Luz de protección"; Earth's Blessing; Yustiel's Power.
        for other in [170_900_001, 174_000_571, 174_200_001, 174_100_002] {
            assert!(!is_light_of_protection(other));
        }
    }

    #[test]
    fn a_self_record_without_it_alerts_after_a_moment() {
        let mut g = cleric();
        g.see(0, self_record(ME, &[PASSIVE]));
        assert!(!g.missing(2_999));
        assert!(g.missing(3_000));
        g.see(4_000, added(ME, 9, TOGGLE, None, ME));
        assert!(!g.missing(4_000));
        g.see(5_000, removed(ME, 9));
        assert!(!g.missing(5_000));
        assert!(g.missing(8_000));
    }

    #[test]
    fn unknown_is_not_missing() {
        let mut g = cleric();
        assert!(!g.missing(60_000));
        // Another buff says nothing about this one, and a list that doesn't read says nothing at all.
        g.see(60_000, added(ME, 3, PASSIVE, None, ME));
        assert!(!g.missing(120_000));
        g.see(120_000, frame(SELF_RECORD, &varint(ME as u32)));
        assert!(!g.missing(180_000));
        // Seen going off, it's known.
        g.see(180_000, added(ME, 9, AURA, None, ME));
        g.see(181_000, removed(ME, 9));
        assert!(g.missing(184_000));
        // A new id of yours starts unknown.
        g.storage.set_local_player_id(Some(7_000));
        assert!(!g.missing(190_000));
    }

    #[test]
    fn a_recast_does_not_flicker() {
        let mut g = cleric();
        g.see(0, self_record(ME, &[PASSIVE, TOGGLE]));
        g.see(10_000, removed(ME, 2));
        assert!(!g.missing(10_200));
        g.see(12_500, added(ME, 3, TOGGLE, None, ME));
        assert!(!g.missing(20_000));
        // The number is reused by something else: the buff went without a record.
        g.see(20_000, added(ME, 3, PASSIVE, None, ME));
        assert!(g.missing(23_000));
    }

    #[test]
    fn another_clerics_buff_or_a_chanters_mantra_covers_you() {
        let mut g = cleric();
        g.see(0, self_record(ME, &[PASSIVE]));
        g.see(100, added(ME, 5, AURA, None, 7_777));
        assert!(!g.missing(10_000));
        g.see(10_000, removed(ME, 5));
        g.see(10_100, added(ME, 6, MANTRA, None, 8_888));
        assert!(!g.missing(20_000));
        g.see(20_000, removed(ME, 6));
        assert!(!g.missing(20_000));
        assert!(g.missing(23_000));
    }

    #[test]
    fn dead_is_quiet_and_revived_without_it_alerts() {
        for death in [left_or_died(ME, 3), hp(ME, 0)] {
            let mut g = cleric();
            g.see(0, self_record(ME, &[PASSIVE, TOGGLE]));
            g.see(1_000, death);
            assert!(!g.missing(60_000));
            g.see(60_000, hp(ME, 4_000));
            assert!(!g.missing(62_000));
            assert!(g.missing(63_000));
        }
    }

    #[test]
    fn a_map_load_keeps_what_you_have_on_and_starts_the_wait_over() {
        let mut g = cleric();
        g.see(0, self_record(ME, &[PASSIVE, TOGGLE]));
        g.see(100, map_load());
        assert!(!g.missing(10_000));
        g.see(10_000, self_record(ME, &[PASSIVE]));
        assert!(g.missing(13_000));
        g.see(14_000, map_load());
        assert!(!g.missing(14_000));
        assert!(g.missing(17_000));
    }

    #[test]
    fn only_a_cleric_is_told() {
        let mut g = Game::new(JobClass::Chanter);
        g.see(0, self_record(ME, &[PASSIVE]));
        assert!(!g.missing(10_000));
    }

    #[test]
    fn in_the_open_world_only_a_fight_alerts() {
        let mut g = cleric();
        g.storage.note_map_load(OPEN_WORLD_MAP);
        g.see(0, self_record(ME, &[PASSIVE]));
        assert!(!g.missing(10_000));
        // Healing someone comes as a hit too.
        g.see(10_000, hit(8_000, ME));
        assert!(!g.missing(10_000));
        g.storage.append_mob(MOB, 2_000_001);
        g.see(11_000, hit(MOB, ME));
        assert!(g.missing(11_000));
        assert!(!g.missing(21_000));
        g.see(22_000, hit(ME, MOB));
        assert!(g.missing(22_000));
    }

    #[test]
    fn a_timer_is_read_on_the_servers_clock() {
        const SERVER: i64 = 1_791_349_110_000;
        // Our clock is an hour ahead.
        let ours = SERVER + 3_600_000;
        let mut g = cleric();
        g.see(ours, self_record(ME, &[PASSIVE]));
        let timer = |at: i64| Some((10_000, at + 10_000));
        g.see(ours + 60, added(ME, 5, AURA, timer(SERVER), 7_777));
        assert!(!g.missing(ours + 9_000));
        g.see(
            ours + 9_000,
            changed(ME, 5, AURA, timer(SERVER + 9_000), 7_777),
        );
        assert!(!g.missing(ours + 18_000));
        // Its end never came: we no longer know.
        assert!(!g.missing(ours + 60_000));
        g.see(ours + 60_000, self_record(ME, &[PASSIVE]));
        assert!(g.missing(ours + 63_000));
    }

    #[test]
    fn closing_the_game_forgets_everything() {
        let mut g = cleric();
        g.see(0, self_record(ME, &[PASSIVE]));
        assert!(g.missing(3_000));
        g.buffs.forget();
        assert!(!g.missing(10_000));
        // The next connection's records count, even before a tick.
        g.see(10_000, self_record(ME, &[PASSIVE]));
        assert!(g.missing(13_000));
    }

    #[test]
    fn a_new_id_holds_before_a2tools_hears_of_it() {
        const NEW_ID: i32 = 57;
        let mut g = cleric();
        g.see(0, self_record(ME, &[PASSIVE, TOGGLE]));
        assert!(!g.missing(100));
        g.see(200, self_record(NEW_ID, &[PASSIVE]));
        assert!(!g.missing(300));
        g.see(400, map_load());
        g.storage.set_local_player_id(Some(NEW_ID.into()));
        assert!(!g.missing(500));
        assert!(g.missing(3_400));
    }

    #[test]
    fn says_when_it_is_on_apart_from_when_to_alert() {
        let mut g = cleric();
        g.storage.note_map_load(OPEN_WORLD_MAP);
        g.see(0, self_record(ME, &[PASSIVE]));
        g.missing(10_000);
        assert!(!g.buffs.message().on);
        g.see(10_000, added(ME, 9, TOGGLE, None, ME));
        g.missing(10_000);
        assert!(g.buffs.message().on);
    }

    #[test]
    fn dead_monsters_are_not_kept() {
        let mut g = cleric();
        g.see(0, added(MOB, 1, PASSIVE, None, ME));
        g.see(1, left_or_died(MOB, 3));
        g.see(2, left_or_died(MOB + 1, 3));
        assert!(g.buffs.entities.is_empty());
    }
}
