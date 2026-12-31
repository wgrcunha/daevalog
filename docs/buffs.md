# Buff tracking

`daemon/src/buffs.rs` follows what each player in sight has on. A2Tools decodes the records; their layouts are in its `capture/abnormal.rs`.

## Light of Protection

The buff is abnormal 174100001 to 174100511, 12 ids: six specializations, each with one id ending in 01 and one ending in 11. Both carry the skill's own icon and name, where a side effect like "Benevolence: Recovery" gets its own. The Chanter's mantras are numbered the same way, and all of these are toggles that spread to people nearby. So we read 01 as the caster's toggle and 11 as the aura, and either one counts as having the buff.

The game's Spanish text calls Light of Regeneration (1709xxxxx) "Luz de protección". It's a different skill and isn't counted.

The game's tooltip says Light of Protection doesn't stack with the damage boost of Undefeated Mantra (181900001 to 181900511): the higher skill level wins. We don't know whether the loser is taken off or just stops counting, so the Mantra on you also keeps the alert quiet.

## When the alert shows

You play a Cleric, the game has said the buff is off, it has been off for 3 seconds, and you're either in an instance or traded hits with a monster in the last 10 seconds. PvP outside an instance doesn't count, because a heal on another player comes as the same record as a hit.

These settle whether it's on:

- your self record (`33 36`, at each map load), which lists everything you have on
- the buff itself going on, changing or going off

Until one of them arrives there's no alert, and the same goes for a list that doesn't read or a timer that ran out with no record of it. Closing the game forgets everything.

## Times

A buff's end is on the server's clock. A buff that was just added started now, so each one gives the difference between the two clocks. We use the smallest of the last 32, the one with the least network delay.

## Assumptions to check against a recording

- Death takes the buff off. If the game keeps it on without a record, the alert shows by mistake after you're revived. Closing it hides it until the buff has been back.
- A `33 36` list always names the toggle when it's on.
- Reviving sends an HP record (`8d`). Without one you stay dead to the meter, and it stays quiet, until the next map load.
