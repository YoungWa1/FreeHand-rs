//! Terminal colours: the two palettes and the rule that picks one (`style.py`).
//!
//! The **behaviour** is upstream's: `"theme": "dark" | "light"` wins; otherwise the terminal's background decides,
//! first from an OSC 11 reply when one was obtained, then from `COLORFGBG` (a background index of 7 or 15 is light),
//! and dark when nothing answers. The palette values are the source's, byte for byte.
//!
//! **Implemented (2026-12-10)**: [`paint`] turns a palette role into 24-bit SGR, and the interactive driver colours
//! the person's input, the running marker and harness rules. Syntax highlighting inside code and tool output is still
//! the recorded gap (`docs/18` L-23), not something this module pretends to have.

/// `style.PALETTES`' two names.
pub const NAMES: [&str; 2] = ["dark", "light"];
/// `style.THEMES`: what `/theme` accepts.
pub const THEMES: [&str; 3] = ["auto", "dark", "light"];

/// `style.PALETTES["dark"]`, role → hex.
pub const DARK: [(&str, &str); 25] = [
    ("accent", "#A48BFF"),
    ("link", "#0096AF"),
    ("link256", "#00AFD7"),
    ("text", "#F5F5F2"),
    ("dim", "#9C9CA1"),
    ("rule", "#55555C"),
    ("ok", "#5CC98B"),
    ("err", "#FF6B6B"),
    ("warn", "#F2B84B"),
    ("code", "#8FB6FF"),
    ("shell", "#FF4D8D"),
    ("str", "#9AD9AE"),
    ("num", "#EDC27A"),
    ("add_bg", "#14361F"),
    ("del_bg", "#451A20"),
    ("add", "#7EE2A8"),
    ("del", "#FFA8B4"),
    ("band", "#26262B"),
    ("s1", "#FFC42E"),
    ("s2", "#FF8A2A"),
    ("s3", "#FF4A4A"),
    ("s4", "#FF4D8D"),
    ("s5", "#D43DD0"),
    ("s6", "#7A4DFF"),
    ("s7", "#3A78FF"),
];

/// `style.PALETTES["light"]`, role → hex.
pub const LIGHT: [(&str, &str); 25] = [
    ("accent", "#6B3FF2"),
    ("link", "#007387"),
    ("link256", "#005F87"),
    ("text", "#0B0B0C"),
    ("dim", "#66666B"),
    ("rule", "#B4B4AE"),
    ("ok", "#1A7F37"),
    ("err", "#CF222E"),
    ("warn", "#8F5F00"),
    ("code", "#2A5FD1"),
    ("shell", "#D92A5E"),
    ("str", "#22723F"),
    ("num", "#8A5300"),
    ("add_bg", "#DCF3E0"),
    ("del_bg", "#FBE2E0"),
    ("add", "#1A7F37"),
    ("del", "#CF222E"),
    ("band", "#E9E9E4"),
    ("s1", "#D49400"),
    ("s2", "#E86A0C"),
    ("s3", "#EC3B3B"),
    ("s4", "#EC3A7C"),
    ("s5", "#C232BE"),
    ("s6", "#6B3FF2"),
    ("s7", "#2F6BF0"),
];

/// The palette named, or `None` for `auto`/an unknown name.
pub fn palette(name: &str) -> Option<&'static [(&'static str, &'static str)]> {
    match name {
        "dark" => Some(&DARK),
        "light" => Some(&LIGHT),
        _ => None,
    }
}

/// Basic syntax colour for one already-rendered code line: strings, numbers and trailing comments, plus diff markers.
///
/// This is deliberately a tokenizer, not a language grammar: the display only needs the shapes every language agrees
/// on. `None` from [`palette`] (auto, an unknown theme) leaves the line alone at the caller.
pub fn highlight(palette: &[(&str, &str)], line: &str) -> String {
    let trimmed = line.trim_start();
    // A diff: the whole line is one role, and the `+++`/`---` headers are not content (`diff` role names).
    if trimmed.starts_with('+') && !trimmed.starts_with("+++") {
        return paint(palette, "add", line);
    }
    if trimmed.starts_with('-') && !trimmed.starts_with("---") {
        return paint(palette, "del", line);
    }
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut plain = String::new();
    let mut i = 0;
    let flush = |out: &mut String, plain: &mut String| {
        if !plain.is_empty() {
            out.push_str(plain);
            plain.clear();
        }
    };
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied().unwrap_or('\0');
        if (c == '/' && next == '/') || (c == '#' && !plain.trim_start().contains('"')) {
            flush(&mut out, &mut plain);
            let rest: String = chars[i..].iter().collect();
            out.push_str(&paint(palette, "dim", &rest));
            return out;
        }
        if c == '"' || c == '\'' {
            flush(&mut out, &mut plain);
            let mut token = String::from(c);
            let mut j = i + 1;
            while j < chars.len() {
                token.push(chars[j]);
                if chars[j] == c && chars[j - 1] != '\\' {
                    j += 1;
                    break;
                }
                j += 1;
            }
            out.push_str(&paint(palette, "str", &token));
            i = j;
            continue;
        }
        if c.is_ascii_digit() && !plain.ends_with(|ch: char| ch.is_alphanumeric() || ch == '_') {
            flush(&mut out, &mut plain);
            let mut token = String::new();
            let mut j = i;
            while j < chars.len()
                && (chars[j].is_ascii_digit() || chars[j] == '.' || chars[j] == 'x' || chars[j].is_ascii_hexdigit())
            {
                token.push(chars[j]);
                j += 1;
            }
            out.push_str(&paint(palette, "num", &token));
            i = j;
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            flush(&mut out, &mut plain);
            let mut word = String::new();
            let mut j = i;
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                word.push(chars[j]);
                j += 1;
            }
            let mut k = j;
            while k < chars.len() && chars[k].is_whitespace() {
                k += 1;
            }
            let role = if KEYWORDS.contains(&word.as_str()) {
                Some("accent")
            } else if TYPES.contains(&word.as_str()) || chars.get(k) == Some(&'(') {
                Some("code")
            } else {
                None
            };
            match role {
                Some(role) => out.push_str(&paint(palette, role, &word)),
                None => out.push_str(&word),
            }
            i = j;
            continue;
        }
        plain.push(c);
        i += 1;
    }
    flush(&mut out, &mut plain);
    out
}

/// The words almost every language in a session's code blocks reserves for control flow or declarations.
const KEYWORDS: &[&str] = &[
    "as",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "crate",
    "def",
    "default",
    "defer",
    "do",
    "else",
    "enum",
    "except",
    "export",
    "extends",
    "extern",
    "false",
    "finally",
    "fn",
    "for",
    "from",
    "func",
    "function",
    "go",
    "if",
    "impl",
    "import",
    "in",
    "instanceof",
    "interface",
    "is",
    "lambda",
    "let",
    "loop",
    "match",
    "mod",
    "move",
    "mut",
    "new",
    "none",
    "not",
    "null",
    "or",
    "package",
    "pass",
    "private",
    "protected",
    "pub",
    "public",
    "raise",
    "ref",
    "return",
    "select",
    "self",
    "static",
    "struct",
    "super",
    "switch",
    "this",
    "throw",
    "trait",
    "true",
    "try",
    "type",
    "typeof",
    "unsafe",
    "use",
    "var",
    "void",
    "where",
    "while",
    "with",
    "yield",
    "and",
    "None",
    "True",
    "False",
    "Self",
];
const TYPES: &[&str] = &[
    "Arc", "BTreeMap", "Box", "Error", "HashMap", "Mutex", "Option", "Result", "String", "Vec", "Value", "bool",
    "byte", "char", "double", "f32", "f64", "float", "i8", "i16", "i32", "i64", "i128", "int", "isize", "long",
    "short", "str", "string", "u8", "u16", "u32", "u64", "u128", "usize",
];
/// One line in a palette role, as a 24-bit SGR sequence (reset at the end). An unknown role or a malformed hex
/// leaves the text alone, so a palette edit can never blank the screen.
pub fn paint(palette: &[(&str, &str)], role: &str, text: &str) -> String {
    let Some(hex) = palette.iter().find(|(name, _)| *name == role).map(|(_, hex)| *hex) else {
        return text.to_string();
    };
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() != 6 {
        return text.to_string();
    }
    let channel = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    match (channel(0), channel(2), channel(4)) {
        (Some(r), Some(g), Some(b)) => format!("\x1b[38;2;{r};{g};{b}m{text}\x1b[0m"),
        _ => text.to_string(),
    }
}

/// prompt_toolkit's colour depth environment choice (`style.colour_depth`, 0.2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorDepth {
    /// `NO_COLOR` set: no colour.
    Mono,
    /// `DEPTH_4_BIT`: the 16 ANSI colours.
    Ansi,
    /// `DEPTH_8_BIT`: the 256-colour palette (prompt_toolkit's own default).
    EightBit,
    /// `DEPTH_24_BIT`: the palette as it is.
    TrueColor,
}

/// `prompt_toolkit.output.ColorDepth.from_env`: `NO_COLOR` wins, then an exact
/// `PROMPT_TOOLKIT_COLOR_DEPTH` value; `None` lets the output decide.
pub fn colour_depth_with(get: impl Fn(&str) -> Option<String>) -> Option<ColorDepth> {
    if get("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        return Some(ColorDepth::Mono);
    }
    match get("PROMPT_TOOLKIT_COLOR_DEPTH").as_deref() {
        Some("DEPTH_1_BIT") => Some(ColorDepth::Mono),
        Some("DEPTH_4_BIT") => Some(ColorDepth::Ansi),
        Some("DEPTH_8_BIT") => Some(ColorDepth::EightBit),
        Some("DEPTH_24_BIT") => Some(ColorDepth::TrueColor),
        _ => None,
    }
}

/// `style.colour_depth`: the full screen's colour depth, with true colour when `COLORTERM` says so.
pub fn colour_depth() -> Option<ColorDepth> {
    let explicit = colour_depth_with(|name| std::env::var(name).ok());
    match explicit {
        Some(depth) => Some(depth),
        None if colourterm_true() => Some(ColorDepth::TrueColor),
        None => None,
    }
}

fn colourterm_true() -> bool {
    matches!(
        std::env::var("COLORTERM").unwrap_or_default().to_lowercase().as_str(),
        "truecolor" | "24bit"
    )
}

/// `style.true_colour`: whether the palette reaches the screen as it is.
pub fn true_colour_with(get: impl Fn(&str) -> Option<String>) -> bool {
    let named = get("COLORTERM")
        .map(|value| matches!(value.to_lowercase().as_str(), "truecolor" | "24bit"))
        .unwrap_or(false);
    if !named {
        return false;
    }
    match colour_depth_with(&get) {
        Some(ColorDepth::TrueColor) => true,
        Some(ColorDepth::Mono | ColorDepth::Ansi | ColorDepth::EightBit) => false,
        None => true,
    }
}

/// `style.true_colour` over this process's environment.
pub fn true_colour() -> bool {
    true_colour_with(|name| std::env::var(name).ok())
}

/// The role a Markdown link's words take: `link` where the terminal draws true colour, else the 256-colour
/// palette value.
pub fn link_role(true_colour: bool) -> &'static str {
    if true_colour {
        "link"
    } else {
        "link256"
    }
}

/// Like [`paint`], with an optional underline (the Markdown link's words are underlined in the link colour).
pub fn paint_styled(palette: &[(&str, &str)], role: &str, text: &str, underline: bool) -> String {
    let Some(hex) = palette.iter().find(|(name, _)| *name == role).map(|(_, hex)| *hex) else {
        return text.to_string();
    };
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() != 6 {
        return text.to_string();
    }
    let channel = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    match (channel(0), channel(2), channel(4)) {
        (Some(r), Some(g), Some(b)) => {
            let underline = if underline { ";4" } else { "" };
            format!("\x1b[38;2;{r};{g};{b}{underline}m{text}\x1b[0m")
        }
        _ => text.to_string(),
    }
}

/// `style.background_theme`: decode an OSC 11 RGB reply, or `None` when it is not one.
///
/// Each component may be 1–4 hex digits; it is scaled by `16^len - 1`, and the palette is light when the Rec. 709
/// luminance is above 0.5. The optional `OSC 11;` prefix and the `BEL`/`ST` terminator are accepted because the same
/// function reads both a startup reply and one that arrived through the input parser.
pub fn background_theme(reply: &str) -> Option<&'static str> {
    let body = reply
        .strip_prefix("\u{1b}]11;")
        .unwrap_or(reply)
        .trim_end_matches(['\u{7}', '\u{1b}', '\\'])
        .trim_end();
    let rgb = body.strip_prefix("rgb:")?;
    let mut parts = rgb.split('/');
    let red = component(parts.next()?)?;
    let green = component(parts.next()?)?;
    let blue = component(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    let luminance = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    Some(if luminance > 0.5 { "light" } else { "dark" })
}

fn component(text: &str) -> Option<f64> {
    if text.is_empty() || text.len() > 4 || !text.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(text, 16).ok()?;
    Some(value as f64 / (16u32.pow(text.len() as u32) - 1) as f64)
}

/// `style.detect`, with the OSC 11 answer injected.
///
/// `reply` is `Some` only when the caller managed to ask the terminal; this module does not open the terminal, so
/// the choice is testable and the caller owns the I/O. Without a reply, `COLORFGBG` decides; without that, dark.
pub fn detect_with(setting: Option<&str>, reply: Option<&str>) -> &'static str {
    if let Some(name) = setting.filter(|name| palette(name).is_some()) {
        return if name == "light" { "light" } else { "dark" };
    }
    if let Some(name) = reply.and_then(background_theme) {
        return name;
    }
    light_or_dark(std::env::var("COLORFGBG").ok().as_deref())
}

/// [`detect_with`] without an OSC 11 reply: the setting, `COLORFGBG`, then dark.
pub fn detect(setting: Option<&str>) -> &'static str {
    detect_with(setting, None)
}

/// `style.detect`'s `COLORFGBG` branch: the last `;`-separated field, 7/15 = light, anything else = dark.
fn light_or_dark(fgbg: Option<&str>) -> &'static str {
    match fgbg
        .and_then(|value| value.rsplit(';').next())
        .and_then(|value| value.parse::<i32>().ok())
    {
        Some(background) if background == 7 || background == 15 => "light",
        _ => "dark",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_palettes_are_the_sources() {
        assert_eq!(palette("dark").unwrap().len(), 25);
        assert_eq!(palette("light").unwrap().len(), 25);
        assert_eq!(palette("dark").unwrap()[1], ("link", "#0096AF"));
        assert_eq!(palette("dark").unwrap()[2], ("link256", "#00AFD7"));
        assert_eq!(palette("light").unwrap()[1], ("link", "#007387"));
        assert_eq!(palette("light").unwrap()[2], ("link256", "#005F87"));
        assert_eq!(palette("dark").unwrap()[0], ("accent", "#A48BFF"));
        assert_eq!(palette("light").unwrap()[0], ("accent", "#6B3FF2"));
        assert!(palette("auto").is_none());
    }

    #[test]
    fn paint_is_truecolor_with_a_reset_and_unknown_roles_pass_through() {
        assert_eq!(paint(&DARK, "accent", "x"), "\x1b[38;2;164;139;255mx\x1b[0m");
        assert_eq!(paint(&DARK, "no-such-role", "x"), "x");
        assert_eq!(paint(&[("bad", "#zzzzzz")], "bad", "x"), "x");
    }

    #[test]
    fn highlight_colours_strings_numbers_comments_and_diffs() {
        let line = highlight(&DARK, "let x = \"a\" + 12; // note");
        assert!(
            line.contains("\x1b[38;2;154;217;174m\"a\"\x1b[0m"),
            "string role: {line}"
        );
        assert!(line.contains("\x1b[38;2;237;194;122m12\x1b[0m"), "number role: {line}");
        assert!(
            line.contains("\x1b[38;2;156;156;161m// note\x1b[0m"),
            "comment role: {line}"
        );
        assert_eq!(highlight(&DARK, "+ added"), paint(&DARK, "add", "+ added"));
        assert_eq!(highlight(&DARK, "- gone"), paint(&DARK, "del", "- gone"));
        // The `+++`/`---` diff headers are not content.
        assert_eq!(highlight(&DARK, "+++ b/f.rs"), "+++ b/f.rs");
    }

    #[test]
    fn colour_depth_reads_no_color_prompt_toolkit_and_colorterm_like_style_py() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            }
        };
        assert_eq!(colour_depth_with(env(&[])), None);
        assert_eq!(colour_depth_with(env(&[("COLORTERM", "truecolor")])), None);
        assert_eq!(
            colour_depth_with(env(&[("NO_COLOR", "1"), ("COLORTERM", "truecolor")])),
            Some(ColorDepth::Mono)
        );
        assert_eq!(colour_depth_with(env(&[("NO_COLOR", "")])), None);
        assert_eq!(
            colour_depth_with(env(&[("PROMPT_TOOLKIT_COLOR_DEPTH", "DEPTH_4_BIT")])),
            Some(ColorDepth::Ansi),
            "DEPTH_4_BIT is the 16-colour ANSI depth"
        );
        assert_eq!(
            colour_depth_with(env(&[("PROMPT_TOOLKIT_COLOR_DEPTH", "DEPTH_8_BIT")])),
            Some(ColorDepth::EightBit)
        );
        assert!(!true_colour_with(env(&[
            ("COLORTERM", "truecolor"),
            ("PROMPT_TOOLKIT_COLOR_DEPTH", "DEPTH_4_BIT")
        ])));
        assert!(
            !true_colour_with(env(&[("PROMPT_TOOLKIT_COLOR_DEPTH", "DEPTH_24_BIT")])),
            "true_colour also needs COLORTERM"
        );
        assert_eq!(
            colour_depth_with(env(&[("PROMPT_TOOLKIT_COLOR_DEPTH", "TRUE_COLOR")])),
            None,
            "only the enum values from_env checks are accepted"
        );
        assert!(true_colour_with(env(&[("COLORTERM", "truecolor")])));
        assert!(true_colour_with(env(&[("COLORTERM", "24bit")])));
        assert!(!true_colour_with(env(&[("COLORTERM", "24BIT ")])));
        assert!(!true_colour_with(env(&[("COLORTERM", "truecolor"), ("NO_COLOR", "1")])));
        assert!(!true_colour_with(env(&[
            ("COLORTERM", "truecolor"),
            ("PROMPT_TOOLKIT_COLOR_DEPTH", "DEPTH_8_BIT")
        ])));
        assert!(true_colour_with(env(&[
            ("COLORTERM", "truecolor"),
            ("PROMPT_TOOLKIT_COLOR_DEPTH", "DEPTH_24_BIT")
        ])));
        assert_eq!(link_role(true), "link");
        assert_eq!(link_role(false), "link256");
        assert_eq!(paint(&DARK, "link", "x"), "\x1b[38;2;0;150;175mx\x1b[0m");
    }

    #[test]
    fn an_osc11_reply_decodes_by_luminance() {
        assert_eq!(background_theme("rgb:ffff/ffff/ffff"), Some("light"));
        assert_eq!(background_theme("rgb:0000/0000/0000"), Some("dark"));
        assert_eq!(background_theme("\u{1b}]11;rgb:ffff/ffff/ffff\u{7}"), Some("light"));
        assert_eq!(background_theme("\u{1b}]11;rgb:0000/0000/0000\u{1b}\\"), Some("dark"));
        // The boundary is 0.5: a mid grey (128/255) is just below it.
        assert_eq!(background_theme("rgb:7f7f/7f7f/7f7f"), Some("dark"));
        assert_eq!(background_theme("rgb:8080/8080/8080"), Some("light"));
        assert_eq!(background_theme("not a reply"), None);
        assert_eq!(background_theme("rgb:12/34"), None);
        assert_eq!(background_theme("rgb:zzzz/0000/0000"), None);
    }

    #[test]
    fn a_named_setting_wins_over_the_terminal() {
        assert_eq!(detect_with(Some("light"), Some("rgb:0000/0000/0000")), "light");
        assert_eq!(detect_with(Some("dark"), Some("rgb:ffff/ffff/ffff")), "dark");
        assert_eq!(detect_with(Some("auto"), Some("rgb:ffff/ffff/ffff")), "light");
    }

    #[test]
    fn colorless_terminals_fall_back_to_colorfgbg_then_dark() {
        assert_eq!(light_or_dark(Some("0;15")), "light");
        assert_eq!(light_or_dark(Some("15;7")), "light");
        assert_eq!(light_or_dark(Some("15;0")), "dark");
        assert_eq!(light_or_dark(Some("garbage")), "dark");
        assert_eq!(light_or_dark(None), "dark");
    }
}
