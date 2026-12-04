//! A project's identity hue in the rail (`src/lib/projectHue.ts`): a stable hash of its
//! registry key onto a fixed set of OKLCH hue angles that steer clear of the status colours.

/// OKLCH hue angles (degrees) a project can get, in the gaps between the status hues.
pub const PROJECT_HUES: [u16; 9] = [10, 30, 50, 120, 210, 290, 310, 330, 350];

/// 32-bit FNV-1a over the UTF-16 code units of `s` (what JS `charCodeAt` walks).
pub fn fnv1a_utf16(s: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for unit in s.encode_utf16() {
        h ^= u32::from(unit);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// The identity hue (degrees) for the project with registry key `key`.
pub fn project_hue(key: &str) -> u16 {
    PROJECT_HUES[(fnv1a_utf16(key) % PROJECT_HUES.len() as u32) as usize]
}

/// The monogram for `key`: its first letter or number, uppercased; `?` if none.
///
/// `char::is_alphabetic` is slightly wider than JS `\p{L}` (it also takes letter-like
/// marks); keys are project names, where the two agree.
pub fn project_monogram(key: &str) -> String {
    key.chars()
        .find(|c| c.is_alphabetic() || c.is_numeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn hue_is_stable_and_always_a_palette_hue() {
        for key in ["keitora", "my-game", "backend", "", "日本"] {
            let h = project_hue(key);
            assert_eq!(project_hue(key), h);
            assert!(PROJECT_HUES.contains(&h));
        }
    }

    #[test]
    fn hue_spreads_different_keys_across_several_hues() {
        let hues: HashSet<u16> = (0..40)
            .map(|i| project_hue(&format!("project-{i}")))
            .collect();
        assert!(hues.len() > 5);
    }

    #[test]
    fn fnv1a_matches_reference_vectors() {
        // Published FNV-1a 32-bit vectors (ASCII, where UTF-16 units equal bytes).
        assert_eq!(fnv1a_utf16(""), 0x811c_9dc5);
        assert_eq!(fnv1a_utf16("a"), 0xe40c_292c);
        assert_eq!(fnv1a_utf16("foobar"), 0xbf9c_f968);
        // Outside the BMP: two surrogate units, not one code point and not four bytes.
        let mut h: u32 = 0x811c_9dc5;
        for unit in [0xd83d_u32, 0xde00] {
            h ^= unit;
            h = h.wrapping_mul(0x0100_0193);
        }
        assert_eq!(fnv1a_utf16("\u{1F600}"), h);
    }

    #[test]
    fn monogram_is_the_first_letter_or_digit_uppercased() {
        assert_eq!(project_monogram("keitora"), "K");
        assert_eq!(project_monogram("_proj"), "P");
        assert_eq!(project_monogram("2fast"), "2");
        assert_eq!(project_monogram("élan"), "É");
    }

    #[test]
    fn monogram_falls_back_to_question_mark() {
        assert_eq!(project_monogram(""), "?");
        assert_eq!(project_monogram("--"), "?");
    }
}
