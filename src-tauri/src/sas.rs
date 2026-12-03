//! Short Authentication String: 4 emoji derived from both endpoint ids.
//!
//! The QUIC/TLS handshake already proves each side holds the private key for the id it presents.
//! What it cannot prove is that the id you *pasted* is really your colleague's — someone could have
//! swapped it in the chat you used to exchange ids. Both users read their emoji aloud; if they match,
//! each side is talking to the key the other side really owns.

const EMOJI: [&str; 64] = [
    "🐶", "🐱", "🦊", "🐻", "🐼", "🐨", "🐯", "🦁", "🐮", "🐷", "🐸", "🐵", "🐔", "🐧", "🐦", "🦉",
    "🐴", "🦄", "🐝", "🐛", "🦋", "🐌", "🐞", "🐢", "🐍", "🐙", "🦀", "🐬", "🐳", "🦈", "🐊", "🦒",
    "🌵", "🌲", "🌴", "🍀", "🍁", "🍄", "🌻", "🌙", "⭐", "🔥", "🌈", "❄️", "☂️", "⚓", "🚀", "🚲",
    "🍎", "🍌", "🍇", "🍓", "🍒", "🍍", "🥕", "🌽", "🍕", "🎈", "🎁", "🔑", "🔔", "⚽", "🎸", "📚",
];

pub fn sas(a: &[u8; 32], b: &[u8; 32]) -> Vec<String> {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    let mut h = blake3::Hasher::new_derive_key("goget 2026 sas v1");
    h.update(lo);
    h.update(hi);
    let out = h.finalize();
    let x = u32::from_be_bytes(out.as_bytes()[..4].try_into().unwrap());
    (0..4)
        .map(|i| EMOJI[((x >> (26 - i * 6)) & 63) as usize].to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symmetric_and_distinct() {
        let a = [1u8; 32];
        let b = [2u8; 32];
        let c = [3u8; 32];
        assert_eq!(sas(&a, &b), sas(&b, &a));
        assert_ne!(sas(&a, &b), sas(&a, &c));
        assert_eq!(sas(&a, &b).len(), 4);
    }
}
