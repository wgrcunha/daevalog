# Buff tracking

`daemon/src/buffs.rs` follows what each player in sight has on. A2Tools decodes the records; their layouts are in its `capture/abnormal.rs`.

## Light of Protection

The buff is abnormal 174100001 to 174100511, 12 ids: six specializations, each with one id ending in 01 and one ending in 11. Both carry the skill's own icon and name, where a side effect like "Benevolence: Recovery" gets its own. The Chanter's mantras are numbered the same way, and all of these are toggles that spread to people nearby. So we read 01 as the caster's toggle and 11 as the aura, and either one counts as having the buff.

The game's Spanish text calls Light of Regeneration (1709xxxxx) "Luz de protección". It's a different skill and isn't counted.

The game's tooltip says Light of Protection doesn't stack with the damage boost of Undefeated Mantra (181900001 to 181900511): the higher skill level wins. We don't know whether the loser is taken off or just stops counting, so the Mantra on you also counts as covered.

## When the alert shows

You play a Cleric, the game has said the buff is off, it has been off for 3 seconds, and you're either in a dungeon or raid or traded hits with a monster in the last 10 seconds. PvP outside those doesn't count, because a heal on another player comes as the same record as a hit.

These settle whether it's on:

- your self record (`33 36`, at each map load), which lists everything you have on
- the buff itself going on, changing or going off

Until one of them arrives there's no alert, and the same goes for a list that doesn't read or a timer that ran out with no record of it. Closing the game forgets everything.

## Times

A buff's end is on the server's clock. A buff that was just added started now, so each one gives the difference between the two clocks. We use the smallest of the last 32, the one with the least network delay.

## Party frames

`daemon/src/party.rs` puts the frames together from the tracker and A2Tools' party roster, and sends them when something changed, at most every 200 ms. Nothing is sent to the game.

Who's in the party comes from the roster, which dungeon and raid parties get. In the open world it comes from the party HP records (`1b 92`), and a member whose name and class the meter hasn't seen shows as "Party member". The frames go away on the game's record of the party's end (`13 92` or `1d 97`). When one member of an open-world party leaves, the game's record (`1f 92`) doesn't give an id we can match, so whoever sends no HP in the next 30 seconds goes; someone still there comes back with their next HP record. After a reconnect, the old roster only counts once a member's HP arrives.

- HP: `1b 92` gives a member's HP and max, `8d` the current HP of anyone in sight, you included. Your max is never sent, so it's the highest HP seen since the meter started, or since you changed character, and its percent has a ~. When a member's HP goes over the max we know, the max is unknown until the next `1b 92`.
- Away: the game said they went out of sight, or they weren't sent again after a map load. The HP shown is the last one received.
- Light of Protection: on, off or unknown, by the same rules as the alert. Undefeated Mantra counts as on and shows its own icon. Off only shows while you play a Cleric.
- Your other buffs: the ones you cast that come from an active skill and have an icon, one per icon, up to five.

Debuffs aren't shown. The game tables we have say nothing about which abnormals are harmful.

On a desktop PC, building the frames for 10 members with 20 buffs each took about 26 µs, plus 4 µs to write the message, five times a second. The tracker took under 0.1 µs per record.

## Assumptions to check against a recording

- Death takes the buff off. If the game keeps it on without a record, the alert shows by mistake after you're revived. Closing it hides it until the buff has been back.
- A `33 36` list always names the toggle when it's on.
- Reviving sends an HP record (`8d`). Without one you stay dead to the meter, and it stays quiet, until the next map load.
- The party's HP records keep coming for members who are out of sight. If they don't, the HP of an away member is old.
- `13 92` and `1d 97` come every time a party ends. Without one, the last party stays on the frames until the next one.
