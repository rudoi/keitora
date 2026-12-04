//! The taskbar badge: how many worktrees of the active project need input, as a short label,
//! and that label drawn as a small icon (Windows shows a badge as the taskbar button's overlay
//! icon, which the app has to draw itself; the icon is built only on Windows and in tests).

/// The badge's label for `count` worktrees needing input: `None` clears the badge. The
/// Windows overlay icon has room for two characters, so past nine it says "9+"; the macOS Dock
/// badge (`dock`) shows the full count.
pub fn label_for(count: usize, dock: bool) -> Option<String> {
    match count {
        0 => None,
        1..=9 => Some(count.to_string()),
        _ if dock => Some(count.to_string()),
        _ => Some("9+".into()),
    }
}

/// One pixel, in the byte order of a Windows 32-bit DIB (straight alpha).
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bgra {
    pub b: u8,
    pub g: u8,
    pub r: u8,
    pub a: u8,
}

/// The badge colour: the urgent red of the app's attention marks.
#[cfg(any(windows, test))]
const DISC: (u8, u8, u8) = (220, 38, 38);
#[cfg(any(windows, test))]
const WHITE: Bgra = Bgra {
    b: 255,
    g: 255,
    r: 255,
    a: 255,
};

/// The glyphs a label uses, 3 × 5 cells, one row per byte (bit 2 is the left cell).
#[cfg(any(windows, test))]
fn glyph(c: char) -> [u8; 5] {
    match c {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        '+' => [0b000, 0b010, 0b111, 0b010, 0b000],
        _ => [0; 5],
    }
}

/// `label` drawn as a `size` × `size` icon, rows top to bottom: an anti-aliased red disc
/// filling the square, with the label in white cells scaled to fit the disc's inner square.
#[cfg(any(windows, test))]
pub fn pixels(label: &str, size: usize) -> Vec<Bgra> {
    let mut px = vec![Bgra::default(); size * size];
    let r = size as f32 / 2.0;
    let c = (size as f32 - 1.0) / 2.0;
    for y in 0..size {
        for x in 0..size {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            let cover = (r - d + 0.5).clamp(0.0, 1.0);
            if cover > 0.0 {
                px[y * size + x] = Bgra {
                    b: DISC.2,
                    g: DISC.1,
                    r: DISC.0,
                    a: (cover * 255.0).round() as u8,
                };
            }
        }
    }
    let chars: Vec<char> = label.chars().collect();
    if chars.is_empty() {
        return px;
    }
    let (w, h) = (chars.len() * 4 - 1, 5);
    // The disc's inscribed square.
    let side = (size as f32 * std::f32::consts::FRAC_1_SQRT_2).floor() as usize;
    let scale = (side / w).min(side / h).max(1);
    let x0 = size.saturating_sub(w * scale) / 2;
    let y0 = size.saturating_sub(h * scale) / 2;
    for (i, ch) in chars.iter().enumerate() {
        for (row, bits) in glyph(*ch).iter().enumerate() {
            for col in 0..3 {
                if bits & (0b100 >> col) == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let x = x0 + (i * 4 + col) * scale + dx;
                        let y = y0 + row * scale + dy;
                        if x < size && y < size {
                            px[y * size + x] = WHITE;
                        }
                    }
                }
            }
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_worktree_needing_input_clears_the_badge() {
        assert_eq!(label_for(0, false), None);
    }

    #[test]
    fn counts_up_to_nine_show_as_digits_and_more_as_nine_plus_on_the_overlay() {
        for dock in [false, true] {
            assert_eq!(label_for(0, dock), None);
            assert_eq!(label_for(1, dock).as_deref(), Some("1"));
            assert_eq!(label_for(9, dock).as_deref(), Some("9"));
        }
        assert_eq!(label_for(10, false).as_deref(), Some("9+"));
        assert_eq!(label_for(250, false).as_deref(), Some("9+"));
        // The Dock badge shows the full count.
        assert_eq!(label_for(10, true).as_deref(), Some("10"));
        assert_eq!(label_for(250, true).as_deref(), Some("250"));
    }

    fn at(px: &[Bgra], size: usize, x: usize, y: usize) -> Bgra {
        px[y * size + x]
    }

    #[test]
    fn the_icon_is_a_red_disc_with_white_text_on_a_clear_square() {
        let size = 16;
        let px = pixels("3", size);
        assert_eq!(px.len(), size * size);
        // The corners are outside the disc.
        for (x, y) in [(0, 0), (15, 0), (0, 15), (15, 15)] {
            assert_eq!(at(&px, size, x, y).a, 0, "corner {x},{y}");
        }
        // The disc's rim, left of centre at mid-height, is opaque badge red.
        let rim = at(&px, size, 2, 8);
        assert_eq!(rim.a, 255);
        assert!(rim.r > 180 && rim.g < 90 && rim.b < 90, "{rim:?}");
        // The digit draws white pixels inside the disc.
        let white = px
            .iter()
            .filter(|p| p.r == 255 && p.g == 255 && p.b == 255 && p.a == 255);
        assert!(white.count() >= 8);
    }

    #[test]
    fn a_wider_label_still_fits_inside_the_disc() {
        for size in [16, 20, 24, 32] {
            let px = pixels("9+", size);
            assert_eq!(px.len(), size * size);
            // No white pixel falls outside the disc.
            let c = (size as f32 - 1.0) / 2.0;
            for y in 0..size {
                for x in 0..size {
                    let p = at(&px, size, x, y);
                    if p.r == 255 && p.g == 255 && p.b == 255 {
                        let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
                        assert!(d <= size as f32 / 2.0, "{size}: white at {x},{y}");
                    }
                }
            }
        }
    }

    #[test]
    fn different_labels_draw_different_icons() {
        assert_ne!(pixels("1", 16), pixels("7", 16));
        assert_ne!(pixels("9", 16), pixels("9+", 16));
    }
}
