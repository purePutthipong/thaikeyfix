//! Thai Kedmanee <-> US English keyboard-position mapping.
//!
//! This does NOT translate meaning. It remaps each character by its physical
//! key position, the way a "wrong keyboard layout" fixer works. If you type
//! Thai while the US layout is active you get gibberish like "l;ylfu" instead
//! of "สวัสดี"; running it through `convert` swaps it back (and vice-versa).
//!
//! The table is taken from Microsoft's official KBDTH0 (Thai Kedmanee) layout
//! definition, covering both the unshifted and shifted character on each key.

/// (english_char, thai_char) for every printable key, unshifted then shifted.
const PAIRS: &[(char, char)] = &[
    // ----- number row (unshifted) -----
    ('`', '_'), ('1', 'ๅ'), ('2', '/'), ('3', '-'), ('4', 'ภ'),
    ('5', 'ถ'), ('6', 'ุ'), ('7', 'ึ'), ('8', 'ค'), ('9', 'ต'),
    ('0', 'จ'), ('-', 'ข'), ('=', 'ช'),
    // ----- number row (shifted) -----
    ('~', '%'), ('!', '+'), ('@', '๑'), ('#', '๒'), ('$', '๓'),
    ('%', '๔'), ('^', 'ู'), ('&', '฿'), ('*', '๕'), ('(', '๖'),
    (')', '๗'), ('_', '๘'), ('+', '๙'),
    // ----- top row (unshifted) -----
    ('q', 'ๆ'), ('w', 'ไ'), ('e', 'ำ'), ('r', 'พ'), ('t', 'ะ'),
    ('y', 'ั'), ('u', 'ี'), ('i', 'ร'), ('o', 'น'), ('p', 'ย'),
    ('[', 'บ'), (']', 'ล'), ('\\', 'ฃ'),
    // ----- top row (shifted) -----
    ('Q', '๐'), ('W', '"'), ('E', 'ฎ'), ('R', 'ฑ'), ('T', 'ธ'),
    ('Y', 'ํ'), ('U', '๊'), ('I', 'ณ'), ('O', 'ฯ'), ('P', 'ญ'),
    ('{', 'ฐ'), ('}', ','), ('|', 'ฅ'),
    // ----- home row (unshifted) -----
    ('a', 'ฟ'), ('s', 'ห'), ('d', 'ก'), ('f', 'ด'), ('g', 'เ'),
    ('h', '้'), ('j', '่'), ('k', 'า'), ('l', 'ส'), (';', 'ว'),
    ('\'', 'ง'),
    // ----- home row (shifted) -----
    ('A', 'ฤ'), ('S', 'ฆ'), ('D', 'ฏ'), ('F', 'โ'), ('G', 'ฌ'),
    ('H', '็'), ('J', '๋'), ('K', 'ษ'), ('L', 'ศ'), (':', 'ซ'),
    ('"', '.'),
    // ----- bottom row (unshifted) -----
    ('z', 'ผ'), ('x', 'ป'), ('c', 'แ'), ('v', 'อ'), ('b', 'ิ'),
    ('n', 'ื'), ('m', 'ท'), (',', 'ม'), ('.', 'ใ'), ('/', 'ฝ'),
    // ----- bottom row (shifted) -----
    ('Z', '('), ('X', ')'), ('C', 'ฉ'), ('V', 'ฮ'), ('B', 'ฺ'),
    ('N', '์'), ('M', '?'), ('<', 'ฒ'), ('>', 'ฬ'), ('?', 'ฦ'),
];

/// True if `c` is in the Thai Unicode block.
pub fn is_thai(c: char) -> bool {
    ('\u{0E00}'..='\u{0E7F}').contains(&c)
}

/// Convert a selection between layouts.
///
/// Direction is auto-detected: if the text contains any Thai characters it is
/// treated as Thai-typed-on-English and mapped Thai -> English; otherwise it is
/// mapped English -> Thai. Characters not on the keyboard map (spaces,
/// newlines, unmapped symbols) pass through unchanged.
pub fn convert(text: &str) -> String {
    let has_thai = text.chars().any(is_thai);
    if has_thai {
        // Thai -> English
        text.chars()
            .map(|c| {
                PAIRS
                    .iter()
                    .find(|(_, th)| *th == c)
                    .map(|(en, _)| *en)
                    .unwrap_or(c)
            })
            .collect()
    } else {
        // English -> Thai
        text.chars()
            .map(|c| {
                PAIRS
                    .iter()
                    .find(|(en, _)| *en == c)
                    .map(|(_, th)| *th)
                    .unwrap_or(c)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_to_thai_sawasdee() {
        // What you get typing สวัสดี with the US layout left active:
        assert_eq!(convert("l;ylfu"), "สวัสดี");
    }

    #[test]
    fn thai_to_english_recovers_original() {
        // Typing "hello" with the Thai layout active produces these glyphs;
        // converting them back must restore "hello".
        let garbled = convert("hello"); // english -> thai
        assert!(garbled.chars().any(is_thai));
        assert_eq!(convert(&garbled), "hello"); // thai -> english
    }

    #[test]
    fn passthrough_keeps_spaces_and_unknowns() {
        // Space is preserved; direction is english->thai here.
        let out = convert("a a");
        assert_eq!(out, "ฟ ฟ");
    }

    #[test]
    fn table_is_a_bijection() {
        // No duplicate English inputs and no duplicate Thai outputs, so the
        // reverse lookup is unambiguous.
        for i in 0..PAIRS.len() {
            for j in (i + 1)..PAIRS.len() {
                assert_ne!(PAIRS[i].0, PAIRS[j].0, "duplicate english key");
                assert_ne!(PAIRS[i].1, PAIRS[j].1, "duplicate thai key");
            }
        }
    }
}
