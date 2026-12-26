//! Content keys for the caches. FNV-1a, run twice with different offsets to
//! make a 128-bit key. It guards against accidents, not against an attacker:
//! the cache only ever holds what this machine produced.

const PRIME: u64 = 0x0000_0100_0000_01B3;
const OFFSET_A: u64 = 0xCBF2_9CE4_8422_2325;
const OFFSET_B: u64 = 0x6C62_272E_07BB_0142;

pub fn fnv1a(seed: u64, parts: &[&[u8]]) -> u64 {
    let mut hash = seed;
    for part in parts {
        // The length goes in first, so ("ab", "c") and ("a", "bc") differ.
        for byte in (part.len() as u64).to_le_bytes().iter().chain(part.iter()) {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(PRIME);
        }
    }
    hash
}

/// A 32-character hexadecimal key for the given parts, in order.
pub fn key(parts: &[&[u8]]) -> String {
    format!("{:016x}{:016x}", fnv1a(OFFSET_A, parts), fnv1a(OFFSET_B, parts))
}

pub fn checksum(data: &[u8]) -> u64 {
    fnv1a(OFFSET_A, &[data])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_depend_on_content_and_on_where_parts_split() {
        assert_eq!(key(&[b"a", b"b"]), key(&[b"a", b"b"]));
        assert_ne!(key(&[b"ab", b"c"]), key(&[b"a", b"bc"]));
        assert_ne!(key(&[b"a"]), key(&[b"b"]));
        assert_eq!(key(&[b"x"]).len(), 32);
    }
}
