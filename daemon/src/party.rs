//! The party frames: each member's HP and your buffs on them (docs/buffs.md).

use std::collections::BTreeMap;

use a2tools::combat::data_storage::DataStorage;
use a2tools::entity::job_class::JobClass;
use serde::Serialize;

use crate::buffs::{Buff, Buffs, LIGHT_OF_PROTECTION};
use crate::pvp::Pvp;

const MAX_BUFFS: usize = 5;
/// A raid; the frames are for no more.
const MAX_MEMBERS: usize = 10;
/// Clock differences smaller than this are the replay's timing, not a jump.
const REPLAY_DRIFT_MS: i64 = 2_000;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Icon {
    pub icon: String,
    /// On this computer's clock; None when it has no end or we can't tell.
    pub end_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    /// 0 when the game hasn't said who they are.
    pub id: i32,
    /// Empty when unknown.
    pub name: String,
    pub job: &'static str,
    pub job_key: &'static str,
    pub is_local: bool,
    /// -1 when unknown.
    pub hp: i64,
    /// 0 when unknown.
    pub max_hp: i64,
    /// The highest HP seen, standing in for the max.
    pub max_is_approximate: bool,
    pub dead: bool,
    /// Out of sight: the HP is the last the game sent.
    pub away: bool,
    /// "on", "off" or "unknown"; only a Cleric is told "off".
    pub protection: &'static str,
    /// What covers them, Light of Protection or Undefeated Mantra; the first when "off".
    pub protection_icon: Option<Icon>,
    /// Your other buffs on them.
    pub buffs: Vec<Icon>,
}

#[derive(Serialize)]
pub struct Message<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    members: &'a [Member],
}

#[derive(Default)]
pub struct Party {
    members: Vec<Member>,
    connection: u32,
    /// A2Tools' party when the last connection closed: maybe over since.
    old_roster: Option<u64>,
    /// You play one.
    cleric: bool,
    /// What turns a replay's times into this computer's; 0 live.
    clock_shift: i64,
}

impl Party {
    /// Rebuilds the frames; true when they changed. `clock_shift`: this computer's clock less the capture's.
    pub fn update(
        &mut self,
        buffs: &Buffs,
        storage: &DataStorage,
        pvp: &Pvp,
        clock_shift: i64,
    ) -> bool {
        if (clock_shift - self.clock_shift).abs() > REPLAY_DRIFT_MS {
            self.clock_shift = clock_shift;
        }
        if buffs.connection() != self.connection {
            self.connection = buffs.connection();
            self.old_roster = Some(storage.party_generation());
        }
        self.cleric = storage.local_profile().class == Some(JobClass::Cleric);
        let members = self.build(buffs, storage, pvp);
        let changed = members != self.members;
        self.members = members;
        changed
    }

    pub fn message(&self) -> Message<'_> {
        Message {
            kind: "party",
            members: &self.members,
        }
    }

    fn build(&self, buffs: &Buffs, storage: &DataStorage, pvp: &Pvp) -> Vec<Member> {
        let profile = storage.local_profile();
        let own_name = profile.name.unwrap_or_default().trim().to_string();
        let own_class = |given: Option<JobClass>| given.or(profile.class);
        let me = buffs.me();
        let mut roster = storage.get_party_members();
        let without_you = !own_name.is_empty() && !roster.keys().any(|n| n.trim() == own_name);
        let left_over = self.old_roster == Some(storage.party_generation());
        if roster.len() < 2 || without_you || (left_over && buffs.party().next().is_none()) {
            roster.clear();
        }
        let mut members = Vec::new();
        if roster.is_empty() {
            let mut ids: Vec<i32> = buffs.party().filter(|&id| Some(id) != me).collect();
            // Alone, there's nothing to show.
            if ids.is_empty() {
                return members;
            }
            ids.sort_unstable();
            members.push(self.member(buffs, me, own_name, own_class(None), true));
            for id in ids {
                let name = storage.get_nickname(id).unwrap_or_default();
                members.push(self.member(buffs, Some(id), name, pvp.class_of(id), false));
            }
        } else {
            let mut roster: Vec<_> = roster.into_iter().collect();
            roster.sort_by(|a, b| (a.1.slot, &a.0).cmp(&(b.1.slot, &b.0)));
            for (name, listed) in roster {
                let id = storage.find_id_by_nickname(&name);
                let local = name.trim() == own_name || (id.is_some() && id == me);
                members.push(if local {
                    self.member(buffs, me, name, own_class(listed.job), true)
                } else {
                    let class = listed.job.or_else(|| pvp.class_of(id?));
                    self.member(buffs, id, name, class, false)
                });
            }
        }
        members.truncate(MAX_MEMBERS);
        members
    }

    fn member(
        &self,
        buffs: &Buffs,
        id: Option<i32>,
        name: String,
        class: Option<JobClass>,
        is_local: bool,
    ) -> Member {
        let entity = id.and_then(|id| buffs.entity(id));
        let hp = id.and_then(|id| buffs.hp_of(id));
        let dead = entity.is_some_and(|e| e.dead) || hp.is_some_and(|hp| hp.now == 0);
        let max = if is_local {
            hp.map(|_| buffs.own_max_hp())
        } else {
            hp.and_then(|hp| hp.max)
        };
        let on = entity.into_iter().flat_map(|e| e.buffs.values());
        let (covers, others): (Vec<&Buff>, Vec<&Buff>) = on.partition(|b| b.protects());
        let protection = match entity {
            Some(_) if !covers.is_empty() => "on",
            Some(e) if e.settled && !dead && self.cleric => "off",
            _ => "unknown",
        };
        let protection_icon = match protection {
            "off" => crate::icons::active_buff_icon(LIGHT_OF_PROTECTION)
                .map(|icon| Icon { icon, end_ms: None }),
            _ => self.icons(buffs, covers.into_iter()).into_iter().next(),
        };
        let mine = others
            .into_iter()
            .filter(|b| b.caster != 0 && Some(b.caster) == buffs.me());
        let mut icons = self.icons(buffs, mine);
        icons.truncate(MAX_BUFFS);
        let (job_key, job) = crate::meter::job_names(class.map_or("", |c| c.class_name()));
        Member {
            id: id.unwrap_or(0),
            name,
            job,
            job_key,
            is_local,
            hp: if dead { 0 } else { hp.map_or(-1, |hp| hp.now) },
            max_hp: max.unwrap_or(0),
            max_is_approximate: is_local,
            dead,
            away: !is_local && buffs.is_away(id),
            protection,
            protection_icon,
            buffs: icons,
        }
    }

    /// One per icon, the instance that lasts longest, in an order that doesn't shuffle as timers renew.
    fn icons<'a>(&self, buffs: &Buffs, on: impl Iterator<Item = &'a Buff>) -> Vec<Icon> {
        let mut by_icon: BTreeMap<String, Option<i64>> = BTreeMap::new();
        for buff in on {
            let Some(icon) = crate::icons::active_buff_icon(buff.abnormal) else {
                continue;
            };
            let end = buffs.ends(buff).map(|end| end + self.clock_shift);
            by_icon
                .entry(icon)
                .and_modify(|known| *known = known.zip(end).map(|(a, b)| a.max(b)))
                .or_insert(end);
        }
        by_icon
            .into_iter()
            .map(|(icon, end_ms)| Icon { icon, end_ms })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use a2tools::combat::data_storage::PartyMember;

    use super::*;
    use crate::buffs::test_frames::*;

    const ME: i32 = 6759;
    const FRIEND: i32 = 7000;
    const LIGHT_ICON: &str = "ICON_CL_SKILL_041";
    const HEAL_OVER_TIME: u32 = 170_900_001;
    const LONGER_ONE: u32 = 170_900_002;
    const NO_ICON: u32 = 170_900_003;
    const PASSIVE: u32 = 177_100_001;
    const ICONS: &str = r#"{"abnormals": {
        "174100001": {"icon": "ICON_CL_SKILL_041"}, "174100301": {"icon": "ICON_CL_SKILL_041"},
        "174100311": {"icon": "ICON_CL_SKILL_041"}, "170900001": {"icon": "ICON_CL_SKILL_009"},
        "170900002": {"icon": "ICON_CL_SKILL_009"}, "170900003": {"stacks": 1},
        "177100001": {"icon": "ICON_CL_SKILL_Passive_001"}, "170000011": {"icon": "A1"},
        "170000021": {"icon": "A2"}, "170000031": {"icon": "A3"}, "170000041": {"icon": "A4"},
        "170000051": {"icon": "A5"}, "170000061": {"icon": "A6"}}}"#;

    struct Game {
        buffs: Buffs,
        storage: DataStorage,
        pvp: Pvp,
        party: Party,
    }

    impl Game {
        fn new() -> Self {
            crate::icons::load_buffs(ICONS);
            let storage = DataStorage::new();
            storage.set_local_identity_from_game(ME.into(), Some("Ariel".into()));
            storage.note_self_profile("Ariel", Some(JobClass::Cleric), None);
            let mut game = Self {
                buffs: Buffs::default(),
                storage,
                pvp: Pvp::default(),
                party: Party::default(),
            };
            game.buffs.update(&game.storage, 0);
            game
        }

        fn roster(self, names: &[&str]) -> Self {
            let member = |(i, name): (usize, &&str)| {
                let member = PartyMember {
                    slot: i as u8 + 1,
                    job: Some(JobClass::Templar),
                    ..Default::default()
                };
                (name.to_string(), member)
            };
            let members = names.iter().enumerate().map(member).collect();
            self.storage.set_party_roster(members, true);
            self
        }

        fn see(&mut self, frame: Vec<u8>) -> &mut Self {
            self.see_at(1_000, frame)
        }

        fn see_at(&mut self, at: i64, frame: Vec<u8>) -> &mut Self {
            self.buffs.frame(&frame, at);
            self
        }

        fn members(&mut self) -> Vec<Member> {
            self.members_at(1_000)
        }

        fn members_at(&mut self, now: i64) -> Vec<Member> {
            self.buffs.update(&self.storage, now);
            self.party.update(&self.buffs, &self.storage, &self.pvp, 0);
            self.party.members.clone()
        }

        fn friend(&mut self) -> Member {
            let members = self.members();
            members.into_iter().find(|m| m.id == FRIEND).unwrap()
        }
    }

    fn names(icons: &[Icon]) -> Vec<&str> {
        icons
            .iter()
            .map(|i| i.icon.rsplit('/').next().unwrap().trim_end_matches(".png"))
            .collect()
    }

    #[test]
    fn alone_there_is_nothing() {
        let mut g = Game::new();
        g.see(self_record(ME, &[TOGGLE])).see(hp(ME, 9_000));
        assert!(g.members().is_empty());
    }

    #[test]
    fn an_open_world_party_comes_from_its_hp_records() {
        let mut g = Game::new();
        g.see(hp(ME, 9_000)).see(party_hp(FRIEND, 500, 1_000));
        let members = g.members();
        assert_eq!(members.len(), 2);
        assert!(members[0].is_local && members[0].name == "Ariel");
        assert_eq!((members[1].hp, members[1].max_hp), (500, 1_000));
        assert_eq!(members[1].name, "");
        g.see(hp(FRIEND, 400));
        assert_eq!(g.friend().hp, 400);
        // Not quite the end record.
        g.see(frame([0x13, 0x92], &[0, 0, 1]));
        assert_eq!(g.members().len(), 2);
        g.see(party_ended());
        assert!(g.members().is_empty());
    }

    #[test]
    fn whoever_left_goes_and_the_rest_stay() {
        let mut g = Game::new();
        g.see(party_hp(FRIEND, 1, 1)).see(party_hp(8_000, 1, 1));
        g.see_at(2_000, party_member_left());
        assert_eq!(g.members_at(3_000).len(), 3);
        g.see_at(4_000, party_hp(FRIEND, 1, 1));
        let ids: Vec<_> = g.members_at(32_000).iter().map(|m| m.id).collect();
        assert_eq!(ids, [ME, FRIEND]);
    }

    #[test]
    fn a_roster_from_before_does_not_hide_the_party_you_are_in() {
        let mut g = Game::new().roster(&["Ariel"]);
        g.see(party_hp(FRIEND, 1, 1));
        assert_eq!(g.friend().hp, 1);
        let mut g = Game::new().roster(&["Someone", "Else"]);
        assert!(g.members().is_empty());
        let mut g = Game::new().roster(&["Valiant", "Ariel"]);
        assert_eq!(g.members().len(), 2);
        g.buffs.forget();
        assert!(g.members().is_empty());
        g.see(party_hp(FRIEND, 1, 1));
        assert_eq!(g.members().len(), 2);
    }

    #[test]
    fn a_roster_gives_everyone_in_order() {
        let mut g = Game::new().roster(&["Valiant", "Ariel", "Lumiel"]);
        let members = g.members();
        let order: Vec<_> = members.iter().map(|m| (&*m.name, m.is_local)).collect();
        assert_eq!(
            order,
            [("Valiant", false), ("Ariel", true), ("Lumiel", false)]
        );
        assert_eq!(members[0].job_key, "TEMPLAR");
        assert_eq!((members[0].hp, members[0].max_hp), (-1, 0));
        assert!(!members[0].dead && !members[0].away);
        g.see(map_load());
        assert!(g.members()[0].away);
        g.storage.note_party_left();
        assert!(g.members().is_empty());
    }

    #[test]
    fn your_max_is_the_highest_seen() {
        let mut g = Game::new();
        g.see(party_hp(FRIEND, 1, 1));
        assert_eq!((g.members()[0].hp, g.members()[0].max_hp), (-1, 0));
        g.see(hp(ME, 9_000)).see(hp(ME, 6_000));
        let me = g.members().remove(0);
        assert_eq!((me.hp, me.max_hp), (6_000, 9_000));
        assert!(me.max_is_approximate);
    }

    #[test]
    fn a_max_that_was_passed_is_unknown_until_the_next_record() {
        let mut g = Game::new();
        g.see(party_hp(FRIEND, 1_000, 1_000)).see(hp(FRIEND, 1_200));
        assert_eq!((g.friend().hp, g.friend().max_hp), (1_200, 0));
        g.see(party_hp(FRIEND, 1_200, 1_500));
        assert_eq!(g.friend().max_hp, 1_500);
    }

    #[test]
    fn death_revival_and_going_out_of_sight() {
        let mut g = Game::new();
        g.see(party_hp(FRIEND, 800, 1_000))
            .see(spawned(FRIEND, &[TOGGLE]))
            .see(left_or_died(FRIEND, 3));
        let dead = g.friend();
        assert!(dead.dead && dead.hp == 0 && dead.protection == "unknown");
        g.see(hp(FRIEND, 300));
        assert!(!g.friend().dead);
        g.see(left_or_died(FRIEND, 7));
        assert!(g.friend().away);
        assert_eq!(g.friend().hp, 300);
        g.see(spawned(FRIEND, &[]));
        assert!(!g.friend().away);
        g.see(left_or_died(FRIEND, 3)).see(left_or_died(FRIEND, 7));
        assert!(g.friend().dead && g.friend().away);
        g.see(spawned(FRIEND, &[]));
        assert_eq!((g.friend().dead, g.friend().hp), (false, -1));
        g.see(party_hp(FRIEND, 0, 1_000));
        assert!(g.friend().dead);
    }

    #[test]
    fn protection_is_on_off_or_unknown() {
        let mut g = Game::new();
        g.see(party_hp(FRIEND, 1, 1));
        assert_eq!(g.friend().protection, "unknown");
        g.see(added(FRIEND, 1, AURA, None, ME));
        assert_eq!(g.friend().protection, "on");
        assert!(g.friend().buffs.is_empty());
        g.see(removed(FRIEND, 1));
        let off = g.friend();
        assert_eq!(off.protection, "off");
        assert!(off.protection_icon.unwrap().icon.contains(LIGHT_ICON));
        g.storage
            .note_self_profile("Ariel", Some(JobClass::Templar), None);
        assert_eq!(g.friend().protection, "unknown");
    }

    #[test]
    fn shows_your_buffs_only_once_each_with_the_time_left() {
        let mut g = Game::new();
        g.see(party_hp(FRIEND, 1, 1));
        // The server's clock is 50 s ahead.
        let timer = |length| Some((length, 51_000 + length));
        g.see(added(FRIEND, 1, HEAL_OVER_TIME, timer(8_000), ME))
            .see(added(FRIEND, 2, LONGER_ONE, timer(20_000), ME))
            .see(added(FRIEND, 3, PASSIVE, None, ME))
            .see(added(FRIEND, 4, NO_ICON, None, ME))
            .see(added(FRIEND, 5, 170_000_011, None, 7_777));
        let buffs = g.friend().buffs;
        assert_eq!(names(&buffs), ["ICON_CL_SKILL_009"]);
        assert_eq!(buffs[0].end_ms, Some(21_000));
        for n in 1..=6 {
            g.see(added(FRIEND, 10 + n, 170_000_001 + n * 10, None, ME));
        }
        assert_eq!(names(&g.friend().buffs), ["A1", "A2", "A3", "A4", "A5"]);
    }
}
