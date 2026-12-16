//! `brand.py`: the script-f mark, the name and the slogan in the terminal's own palette.
//!
//! The mark is the ribbon's centre line in braille cells; each cell takes one of the palette's eight spectrum
//! stops, in the same left-tip-to-right-tip order as the source's `ALONG` map.

use crate::theme::paint;

const MARK: [&str; 6] = ["   ⢰⠋⢳", "   ⢸ ⡼", "   ⣼⠞⠁", "⣠⠴⠚⣇⣠⠤⠖⠒⠂", " ⡴⢋⡇", " ⢧⡼"];
const ALONG: [&str; 6] = ["   eca", "   g 7", "   i55", "123wwxyzz", " tvv", " ro"];
const SCALE: &str = "0123456789abcdefghijklmnopqrstuvwxyz";
const WIDTH: usize = 11;

pub const NAME: &str = "Freehand";
pub const SLOGAN: &str = "Give the model a freehand!";

/// The welcome rows: mark on the left, name/version/slogan and *lines* beside it (`brand.banner`).
pub fn banner(palette: &[(&'static str, &'static str)], version: &str, lines: &[String]) -> Vec<String> {
    let beside = {
        let mut rows = vec![
            String::new(),
            format!("\x1b[1m{NAME}\x1b[0m  \x1b[2mv{version}\x1b[0m"),
            paint(palette, "dim", SLOGAN),
            String::new(),
        ];
        rows.extend(lines.iter().cloned());
        rows
    };
    let height = MARK.len().max(beside.len());
    let mut out = Vec::new();
    for index in 0..height {
        let mut left = String::new();
        if index < MARK.len() {
            let cells = MARK[index];
            let along = ALONG[index];
            for (ch, at) in cells.chars().zip(along.chars()) {
                if ch == ' ' {
                    left.push(' ');
                    continue;
                }
                let stop = SCALE.find(at).map(|at| at * 8 / (SCALE.len() - 1)).unwrap_or(0);
                let key = ["s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8"][stop.min(7)];
                left.push_str(&paint(palette, key, &ch.to_string()));
            }
            for _ in cells.chars().count()..WIDTH {
                left.push(' ');
            }
        } else {
            left.push_str(&" ".repeat(WIDTH));
        }
        let right = beside.get(index).map(String::as_str).unwrap_or("");
        if right.is_empty() {
            out.push(format!("  {left}"));
        } else {
            out.push(format!("  {left}   {right}"));
        }
    }
    out
}
