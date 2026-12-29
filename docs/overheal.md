# Overheal estimate

The game sends a heal's raw amount and never what it restored. `daemon/src/overheal.rs` keeps each player's HP between the game's readings, and for every heal takes

    overheal = max(0, heal - (max HP - HP before the heal))

## Packets

    1b 92  id varint, HP varint, max HP varint                    your party, not you
    .. 8d  id varint, 02 01 00, HP u32, 00 00 00 00               anyone in range, no max HP
    05 38  target varint, effect u8, actor varint, ? varint, skill * 100 u32, amount varint
    04 38  target varint, switch varint, flag varint, actor varint, skill u32, ..., amount

The layouts come from A2Tools' `stream_processor.rs`. A reading always replaces the tracked HP; heals and damage move it in between.

## What counts as unknown

Heals on someone whose max HP hasn't arrived are left out of the estimate. That includes every heal on you. The same goes for heals A2Tools books that we can't match to a frame, and for those of a summon whose id was reused mid-fight. OH % is overheal over the healing that is covered, and Eff. HPS is HPS × (1 - OH %), so it assumes the uncovered healing overheals at the same rate. The overlay shows the coverage.

## Assumptions to check against a capture

- A reading sent after a heal already includes it. If the game sends the reading first, the estimate is too high.
- `1b 92` arrives whenever a party member's max HP changes.
- Shields, life steal and Regeneration aren't tracked, so HP is off until the next reading.

To check them, replay a recording and read every step:

    RUST_LOG=aion2_meterd::overheal=trace target/release/aion2-meterd --pcap FILE --socket /tmp/replay.sock

Set `XDG_DATA_HOME` to an empty folder first, or the replayed fights are saved to your history.
