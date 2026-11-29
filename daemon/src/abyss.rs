//! Your abyss points. The game states them as kina was (found in our own
//! capture, 2026-11-29, against 230,802 then 230,850 points, and 3,723,512 then
//! 3,723,560 of a 4,500,000 limit, as the game's currency tooltip shows them):
//!
//! ```text
//! AB FF  points toward the limit: u64, then the limit u64
//! 1B 56  item stack: ..., item type u32 at body 11 (abyss points: 23 33 70 37), count u64 at body 15
//! 11 56  your bag, at login: <instance u64> <item u32> <count u64> ... (see cubes.rs)
//! ```

use std::sync::atomic::{AtomicI64, Ordering};

use a2tools::capture::stream_processor::read_varint;

const ABYSS_POINTS: [u8; 4] = [0x23, 0x33, 0x70, 0x37];

static BALANCE: AtomicI64 = AtomicI64::new(-1);
static PROGRESS: AtomicI64 = AtomicI64::new(-1);
static LIMIT: AtomicI64 = AtomicI64::new(-1);

/// Your last stated abyss points; -1 before any.
pub fn get() -> i64 {
    BALANCE.load(Ordering::Relaxed)
}

/// Points counted toward the limit, and the limit; -1 before the game states them.
pub fn progress() -> (i64, i64) {
    (PROGRESS.load(Ordering::Relaxed), LIMIT.load(Ordering::Relaxed))
}

/// One game frame: `<length varint> <type, 2 bytes> <body>`.
pub fn frame(packet: &[u8]) {
    match read(packet) {
        Some(Abyss::Balance(p)) => BALANCE.store(p, Ordering::Relaxed),
        Some(Abyss::Progress(p, limit)) => {
            PROGRESS.store(p, Ordering::Relaxed);
            LIMIT.store(limit, Ordering::Relaxed);
        }
        None => {}
    }
}

#[derive(Debug, PartialEq)]
enum Abyss {
    Balance(i64),
    Progress(i64, i64),
}

fn u64_at(body: &[u8], at: usize) -> Option<i64> {
    i64::try_from(u64::from_le_bytes(body.get(at..at + 8)?.try_into().ok()?)).ok()
}

fn read(packet: &[u8]) -> Option<Abyss> {
    let at = read_varint(packet, 0).length;
    if at <= 0 {
        return None;
    }
    let at = at as usize;
    let body = packet.get(at + 2..)?;
    match packet.get(at..at + 2)? {
        [0xAB, 0xFF] if body.len() == 16 => {
            let (p, limit) = (u64_at(body, 0)?, u64_at(body, 8)?);
            (limit > 0 && p <= limit).then_some(Abyss::Progress(p, limit))
        }
        [0x1B, 0x56] if body.get(11..15)? == ABYSS_POINTS => Some(Abyss::Balance(u64_at(body, 15)?)),
        // The bag: the points' item id, then its count; an id can turn up by chance, a real balance is below 100 billion.
        [0x11, 0x56] => body
            .windows(4)
            .enumerate()
            .filter(|(_, w)| *w == ABYSS_POINTS)
            .find_map(|(i, _)| u64_at(body, i + 4).filter(|p| *p < 100_000_000_000))
            .map(Abyss::Balance),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    #[test]
    fn reads_abyss_points_and_skips_other_stacks() {
        // Real bytes from the capture; the length varint is the parser's own.
        let points = hex(
            "2F 1B 56 01 01 00 3A D6 03 00 00 4B 00 00 23 33 70 37 C2 85 03 00 00 00 00 00 01 02 00 00 00 00 00 00 00 00 00 00 00 00 00 0B 00 00",
        );
        assert_eq!(read(&points), Some(Abyss::Balance(230_850)));
        assert_eq!(
            read(&hex(
                "16 AB FF 28 D1 38 00 00 00 00 00 20 AA 44 00 00 00 00 00"
            )),
            Some(Abyss::Progress(3_723_560, 4_500_000))
        );
        // Kina's stack is not abyss points.
        let kina = hex(
            "2B 1B 56 01 01 00 3E 35 08 00 00 6C 02 00 3F 33 70 37 4B F5 4A 00 00 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 0B 00 00",
        );
        assert_eq!(read(&kina), None);
        assert_eq!(read(&hex("2B 1B 56 01 01 00")), None);
    }
}
