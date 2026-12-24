use super::*;
use crate::theme::DARK;

fn sgr(hex: &str) -> String {
    let hex = hex.trim_start_matches('#');
    let r = u8::from_str_radix(&hex[0..2], 16).unwrap();
    let g = u8::from_str_radix(&hex[2..4], 16).unwrap();
    let b = u8::from_str_radix(&hex[4..6], 16).unwrap();
    format!("\x1b[38;2;{r};{g};{b}m")
}

fn role_hex(role: &str) -> &'static str {
    DARK.iter().find(|(name, _)| *name == role).expect("dark role").1
}

#[test]
fn block_roles_use_the_palette_and_fences_toggle_highlighting() {
    let mut fence = false;
    let painted = painted_line(&DARK, " ● bash echo hi", &mut fence);
    assert!(painted.starts_with(&sgr(role_hex("dim"))), "{painted:?}");
    let user = painted_line(&DARK, " › fix it", &mut fence);
    assert!(user.starts_with(&sgr(role_hex("accent"))), "{user:?}");
    let gutter = painted_line(&DARK, " │ output", &mut fence);
    assert!(gutter.starts_with(&sgr(role_hex("dim"))), "{gutter:?}");
    let elbow = painted_line(&DARK, " ╰─ … +2 lines", &mut fence);
    assert!(elbow.starts_with(&sgr(role_hex("dim"))), "{elbow:?}");
    let exit_ok = painted_line(&DARK, " ╰─ bash  [exit 0, 0.1s]", &mut fence);
    assert!(exit_ok.starts_with(&sgr(role_hex("ok"))), "{exit_ok:?}");
    let exit_bad = painted_line(&DARK, " ╰─ bash  [exit 2, 0.1s]", &mut fence);
    assert!(exit_bad.starts_with(&sgr(role_hex("err"))), "{exit_bad:?}");
    let killed = painted_line(&DARK, " │ [killed after 5s timeout]", &mut fence);
    assert!(killed.starts_with(&sgr(role_hex("err"))), "{killed:?}");
    let stopped = painted_line(&DARK, " ╰─ bash [stopped]", &mut fence);
    assert!(stopped.starts_with(&sgr(role_hex("warn"))), "{stopped:?}");

    let opener = painted_line(&DARK, "```rust", &mut fence);
    assert!(opener.starts_with(&sgr(role_hex("rule"))), "{opener:?}");
    assert!(fence, "the opener flips the fence state");
    let code = painted_line(&DARK, "fn main() { let x = 1; }", &mut fence);
    assert!(
        code.contains(&sgr(role_hex("accent"))),
        "keywords take the accent colour: {code:?}"
    );
    assert!(
        code.contains(&sgr(role_hex("num"))),
        "numbers take the num colour: {code:?}"
    );
    let closer = painted_line(&DARK, "```", &mut fence);
    assert!(closer.starts_with(&sgr(role_hex("rule"))), "{closer:?}");
    assert!(!fence, "the closer flips it back");
    let text = painted_line(&DARK, "plain answer", &mut fence);
    assert!(text.starts_with(&sgr(role_hex("text"))), "{text:?}");
}
