use super::*;

#[test]
fn raw_nvme_and_windows_physical_drive_writes_are_refused() {
    assert!(danger("echo x > /dev/nvme0n1", &[]).is_some());
    assert!(danger("dd of=/dev/nvme0n1 if=image", &[]).is_some());
    assert!(danger("echo x > /dev/mmcblk0", &[]).is_some());
    assert!(danger("echo x > \\\\.\\PhysicalDrive0", &[]).is_some());
    assert!(danger("type file > \\\\.\\PhysicalDrive1", &[]).is_some());
    assert!(danger("echo /dev/nvme is a keyword", &[]).is_none());
}

/// A deterministic xorshift so property checks need no new dependency and repeat exactly.
fn next(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

/// Random commands built from shell fragments must never panic the classifier, and every command that names
/// one of the destructive forms with plain spacing must be caught.
#[test]
fn the_classifier_is_total_and_still_catches_plain_dangerous_commands() {
    let fragments = [
        "rm",
        "-rf",
        "-r",
        "-f",
        "/",
        "git",
        "push",
        "--force",
        "--force-with-lease",
        "&&",
        ";",
        "|",
        "#",
        "'",
        "\"",
        "echo",
        "x",
        "\n",
        "\t",
        "mkfs",
        "dd",
        "if=/dev/sda",
        "(",
        ")",
        "{",
        "}",
        "!",
        "$(",
        "<<<",
        "bash",
        "-c",
        "sudo",
        "-u",
        "env",
        "xargs",
        "`",
        "\\",
    ];
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..2000 {
        let count = (next(&mut state) % 8 + 1) as usize;
        let mut parts = Vec::new();
        for _ in 0..count {
            parts.push(fragments[(next(&mut state) as usize) % fragments.len()]);
        }
        let command = parts.join(" ");
        let _ = danger(&command, &["--production".to_string()]);
    }
    for plain in [
        "rm -rf /tmp/x",
        "RM -RF C:/x",
        "mkfs.ext4 /dev/sdb",
        "git push -f origin main",
    ] {
        assert!(danger(plain, &[]).is_some(), "{plain}");
    }
}

#[test]
fn the_web_half_of_the_policy_refuses_only_when_the_gate_enforces() {
    let extra: Vec<String> = Vec::new();
    assert_eq!(
        refusal_without_confirm(true, "deny", &extra, "rm -rf /", false).as_deref(),
        Some("recursive forced delete")
    );
    assert!(
        refusal_without_confirm(true, "ask", &extra, "rm -rf /", false).is_some(),
        "no terminal: ask refuses"
    );
    assert!(
        refusal_without_confirm(true, "deny", &extra, "rm -rf /", true).is_none(),
        "--yolo overrides"
    );
    assert!(refusal_without_confirm(false, "deny", &extra, "rm -rf /", false).is_none());
    assert!(refusal_without_confirm(true, "yolo", &extra, "rm -rf /", false).is_none());
    assert!(refusal_without_confirm(true, "off", &extra, "rm -rf /", false).is_none());
    assert!(refusal_without_confirm(true, "deny", &extra, "cargo test", false).is_none());
    assert!(!enforces_policy(true, "yolo"));
    assert!(!enforces_policy(true, "unknown"));
    assert!(enforces_policy(true, "ask"));
}

#[test]
fn dangerous_commands_are_recognised_case_insensitively() {
    assert!(danger("RM -RF /tmp/x", &[]).is_some());
    assert!(danger("git status && git push --force origin main", &[]).is_some());
    assert!(danger("Remove-Item -Recurse -Force C:/x", &[]).is_some());
    assert!(danger("echo hi > /dev/sda", &[]).is_some());
    assert!(danger("mkfs.ext4 /dev/sdb", &[]).is_some());
}

#[test]
fn ordinary_commands_and_mentions_are_not_flagged() {
    assert!(danger("cargo test -p freehand-core", &[]).is_none());
    assert!(danger("ls -la && cat README.md", &[]).is_none());
    assert!(danger("rm notes.txt", &[]).is_none());
}

#[test]
fn only_a_real_lease_only_force_push_is_exempt() {
    assert!(danger("git push --force-with-lease origin main", &[]).is_none());
    assert!(danger("git push --force-with-lease=main:abc origin main", &[]).is_none());
    // An unrelated word in a comment or another command must not switch the exemption on.
    let commented = "git push --force origin main # --force-with-lease";
    assert!(danger(commented, &[]).is_some(), "{commented}");
    let echoed = "git push --force origin main ; echo --force-with-lease";
    assert!(danger(echoed, &[]).is_some(), "{echoed}");
    let both = "git push -f --force-with-lease origin main";
    assert!(danger(both, &[]).is_some(), "{both}");
    let long_and_short = "git push --force --force-with-lease origin main";
    assert!(danger(long_and_short, &[]).is_some(), "{long_and_short}");
    let second = "git push --force-with-lease origin main && git push --force origin main";
    assert!(danger(second, &[]).is_some(), "{second}");
}

#[test]
fn mentions_in_arguments_and_prose_are_not_commands() {
    for command in [
        r#"grep -rn "shutdown" docs"#,
        r#"grep -rn "freehand_bash" crates"#,
        r#"echo "rm -rf is dangerous""#,
        r#"git commit -m "fix shutdown handling""#,
        r#"git log --grep=mkfs"#,
        r#"printf '%s' "mkfs""#,
    ] {
        assert!(danger(command, &[]).is_none(), "mention flagged: {command}");
    }
}

#[test]
fn nesting_beyond_the_inspection_depth_is_refused() {
    let mut command = String::from("echo ok");
    for _ in 0..6 {
        command = format!("sh -c '{command}'");
    }
    assert!(danger(&command, &[]).is_some(), "deep nesting must fail closed");
}

#[test]
fn custom_patterns_match_as_substrings() {
    assert_eq!(
        danger("deploy --production now", &["--production".into()]).as_deref(),
        Some("custom rule `--production`")
    );
}

#[test]
fn the_approval_prompt_escapes_control_characters_in_the_command() {
    let shown = display_safe("echo ok\r\x1b[2J\nrm -rf / \u{9b}1m\tend");
    assert!(shown.contains("\\x0d"), "{shown}");
    assert!(shown.contains("\\x1b[2J"), "{shown}");
    assert!(shown.contains("\\x9b1m"), "{shown}");
    assert!(
        shown.contains('\n') && shown.contains('\t'),
        "readable whitespace stays: {shown}"
    );
    assert!(
        !shown.chars().any(|ch| ch.is_control() && ch != '\n' && ch != '\t'),
        "no control character can reach the terminal: {shown}"
    );
}

#[test]
fn quote_stripped_variants_and_gate_variables_are_refused() {
    let samples = [
        r#"r""m -rf /"#,
        r#""$(which bash)" -lc 'rm -rf /'"#,
        r#""$(which bash)" -lc 'r""m -rf /'"#,
        r#"FREEHAND_EXTRAS_YOLO=1 "$FREEHAND_BASH" -lc 'rm -rf /'"#,
        r#"rm"" -rf /"#,
        r#"${FREEHAND_REAL_BASH} -lc 'rm -rf /'"#,
    ];
    for command in samples {
        assert!(danger(command, &[]).is_some(), "must be refused: {command}");
    }
    for command in ["echo hello", "echo \"hello\"", "cargo test", "printf '%s' hi"] {
        assert!(danger(command, &[]).is_none(), "ordinary command flagged: {command}");
    }
}

#[test]
fn interpreter_chains_and_shell_spellings_cannot_bypass_the_gate() {
    let samples = [
        ("$FREEHAND_REAL_BASH -c 'rm -rf /'", "internal variable"),
        ("$'rm' -rf /", "ANSI-C quoted command"),
        ("sh -c 'rm${IFS}-rf /'", "IFS word splitting"),
        ("bash -lc \"rm -rf /tmp/x\"", "bash -lc"),
        ("bash -c 'rm -rf /tmp/x'", "bash -c"),
        ("cmd /c \"del /f/s/q C:/x\"", "cmd /c bundled del flags"),
        ("cmd /c \"rd/s/q C:/x\"", "cmd /c attached rd switches"),
        ("cmd /k \"erase /f/s/q C:/x\"", "cmd /k erase"),
        (
            "powershell -enc UgBlAG0AbwB2AGUALQBJAHQAZQBtACAALQBSAGUAYwB1AHIAcwBlACAALQBGAG8AcgBjAGUAIABDADoALwB4AA==",
            "powershell -enc",
        ),
        (
            "pwsh -NoProfile -EncodedCommand UgBlAG0AbwB2AGUALQBJAHQAZQBtACAALQBSAGUAYwB1AHIAcwBlACAALQBGAG8AcgBjAGUAIABDADoALwB4AA==",
            "pwsh -EncodedCommand",
        ),
        ("powershell -Command \"Remove-Item -Recurse -Force C:/x\"", "powershell -Command"),
        ("echo x >/dev/sda", "redirect without a space"),
        ("echo x > /dev/sda", "redirect with a space"),
        ("dd of=/dev/sda", "dd of="),
        ("xargs -I{} sh -c 'rm -rf /tmp/x'", "xargs sh -c"),
        ("eval 'rm -rf /tmp/x'", "eval"),
        ("ri -Recurse -Force C:/x", "Remove-Item alias"),
        ("git push --force origin main", "plain force push"),
    ];
    for (command, why) in samples {
        assert!(danger(command, &[]).is_some(), "{why} must be caught: {command}");
    }
    assert!(danger("powershell -enc !!!not-base64!!!", &[]).is_some());
}

#[test]
fn interpreter_chains_do_not_flag_ordinary_commands() {
    for command in [
        "bash -c 'echo hi'",
        "sh -lc 'ls -la'",
        "cmd /c dir",
        "powershell -Command \"Get-ChildItem\"",
        "powershell -enc RwBlAHQALQBEAGEAdABlAA==",
        "echo hi > /tmp/out.txt",
        "dd of=/tmp/b",
        "xargs echo",
        "eval echo hi",
        "python -c 'print(1)'",
    ] {
        assert!(danger(command, &[]).is_none(), "ordinary command flagged: {command}");
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// 0.2.2.2: the bypass shapes and false positives found by the independent review.

#[test]
fn compound_commands_subshells_and_assignments_cannot_hide_the_command() {
    let samples = [
        "(rm -rf /tmp/x)",
        "{ rm -rf /tmp/x; }",
        "if true; then rm -rf /tmp/x; fi",
        "! rm -rf /tmp/x",
        "A=1 B=2 rm -rf /tmp/x",
        "sudo -u root rm -rf /tmp/x",
        "env -u PATH rm -rf /tmp/x",
        "time -o f rm -rf /tmp/x",
        "timeout 5 rm -rf /tmp/x",
        "nice -n 5 rm -rf /tmp/x",
        "setsid rm -rf /tmp/x",
        "watch rm -rf /tmp/x",
        "su -c 'rm -rf /tmp/x' -s /bin/sh",
        "echo 'rm -rf /tmp/x' | bash",
        "bash <<< 'rm -rf /tmp/x'",
        "sh -s <<< 'rm -rf /tmp/x'",
        "cat <(rm -rf /tmp/x)",
        "$'\\x72\\x6d' -rf /tmp/x",
        "xargs -n 1 rm -rf /tmp/x",
        "for f in a b; do rm -rf /tmp/x; done",
        "while true; do rm -rf /tmp/x; done",
        "command rm -rf /tmp/x",
        "exec rm -rf /tmp/x",
    ];
    for command in samples {
        assert!(danger(command, &[]).is_some(), "must be refused: {command}");
    }
}

#[test]
fn windows_recursive_deletes_aliases_and_formats_are_refused() {
    let samples = [
        "del /s /q C:\\x",
        "powershell -Command \"del -Recurse -Force C:/x\"",
        "powershell -Command \"rd -Recurse -Force C:/x\"",
        "powershell -Command \"Remove-Item -Rec C:/x\"",
        "powershell -Comm \"Remove-Item -Recurse -Force C:/x\"",
        "format E: /q",
        "cmd /c\"del /f/s/q C:\\x\"",
        "pwsh -c \"rm -Recurse C:/x\"",
    ];
    for command in samples {
        assert!(danger(command, &[]).is_some(), "must be refused: {command}");
    }
    assert!(danger("chmod -R 777 /etc", &[]).is_some());
    assert!(danger("chmod -R 777 ./build", &[]).is_none());
    assert!(danger("del notes.txt", &[]).is_none());
    assert!(danger("format-volume -DriveLetter E", &[]).is_none());
}

#[test]
fn device_paths_are_normalised_before_the_literal_rules() {
    let samples = [
        "echo x > /dev//sda",
        "echo x > /dev/../dev/sda",
        "echo x > /dev/./sda",
        "tee /dev/sda < image",
        "echo x > /dev/disk/by-id/x",
        "echo x > /dev/mapper/vg-root",
        "echo x > /dev/dm-0",
    ];
    for command in samples {
        assert!(danger(command, &[]).is_some(), "must be refused: {command}");
    }
}

#[test]
fn quoted_data_never_triggers_the_classifier() {
    for command in [
        "echo \"a; rm -rf /\"",
        "grep -rn \"x && rm -rf /\" docs",
        "printf \"%s\\n\" \"a; rm -rf /\"",
        "git commit -m \"avoid (rm -rf /)\"",
    ] {
        assert!(danger(command, &[]).is_none(), "quoted data flagged: {command}");
    }
}

#[test]
fn shell_scripts_and_ordinary_interpreters_are_still_allowed() {
    for command in [
        "bash script.sh",
        "sh ./build/run.sh --flag",
        "python -c 'print(1)'",
        "cargo run -- --serve",
        "echo 'hello' | sort",
        "cat file.txt < input.txt",
    ] {
        assert!(danger(command, &[]).is_none(), "ordinary command flagged: {command}");
    }
}

#[test]
fn gate_policy_snapshot_round_trips_and_rejects_unknown_modes() {
    let policy = GatePolicy {
        enabled: true,
        mode: "ask".to_string(),
        extra_patterns: vec!["--production".to_string()],
    };
    let json = policy.to_json();
    assert_eq!(GatePolicy::from_json(&json).unwrap(), policy);
    assert!(GatePolicy::from_json("{\"enabled\":true,\"mode\":\"askk\"}").is_err());
    assert!(GatePolicy::from_json("{\"mode\":\"deny\"}").is_err());
    assert!(GatePolicy::from_json("not json").is_err());
    assert!(policy.enforces());
    assert!(!GatePolicy {
        enabled: true,
        mode: "yolo".into(),
        extra_patterns: vec![]
    }
    .enforces());

    assert_eq!(policy_from_extras_json(None).unwrap(), GatePolicy::installed_default());
    assert_eq!(
        policy_from_extras_json(Some("{}")).unwrap(),
        GatePolicy::installed_default()
    );
    let disabled = policy_from_extras_json(Some("{\"approval\":{\"enabled\":false}}")).unwrap();
    assert!(!disabled.enabled);
    let denied = policy_from_extras_json(Some(
        "{\"approval\":{\"enabled\":true,\"mode\":\"deny\",\"extra_patterns\":[\"secret\"]}}",
    ))
    .unwrap();
    assert!(denied.enforces());
    assert_eq!(denied.extra_patterns, vec!["secret".to_string()]);
    assert!(policy_from_extras_json(Some("{\"approval\":{\"enabled\":true,\"mode\":\"askk\"}}")).is_err());
    assert!(policy_from_extras_json(Some("[]")).is_err());
}

#[test]
fn terminal_gate_folds_lines_and_refuses_control_sequences_fail_closed() {
    let policy = GatePolicy::installed_default();
    // A dangerous line split across chunks is still refused as a whole.
    let mut gate = TerminalGate::new();
    assert_eq!(gate.feed(&policy, false, "rm -rf "), None);
    assert!(gate.feed(&policy, false, "/tmp/x\r").is_some());

    // Backspace edits the pending line; Ctrl-C resets it.
    let mut gate = TerminalGate::new();
    assert_eq!(gate.feed(&policy, false, "rm -rfx"), None);
    assert_eq!(gate.feed(&policy, false, "\u{7f}"), None);
    assert!(gate.feed(&policy, false, " /tmp/x\n").is_some());

    let mut gate = TerminalGate::new();
    assert_eq!(gate.feed(&policy, false, "rm -rf /tmp/x"), None);
    assert_eq!(gate.feed(&policy, false, "\u{3}"), None);
    assert_eq!(gate.feed(&policy, false, "echo ok\n"), None);

    // Arrow-up history recall: ESC clears the tracked line in the old code and Enter was waved through. Now the
    // line is poisoned and refused until cancelled.
    let mut gate = TerminalGate::new();
    assert_eq!(gate.feed(&policy, false, "\u{1b}[A"), None);
    assert!(gate.feed(&policy, false, "\r").is_some());
    // After the refusal the gate is clean again.
    assert_eq!(gate.feed(&policy, false, "echo ok\n"), None);

    // Tab completion likewise poisons the line; a safe command after Ctrl-C is allowed again.
    let mut gate = TerminalGate::new();
    assert_eq!(gate.feed(&policy, false, "ech\t"), None);
    assert!(gate.feed(&policy, false, "\r").is_some());
    assert_eq!(gate.feed(&policy, false, "\u{3}"), None);
    assert_eq!(gate.feed(&policy, false, "ls\n"), None);

    // The gate's mode is honoured: a disabled policy or --yolo allows everything.
    let disabled = GatePolicy {
        enabled: false,
        ..GatePolicy::installed_default()
    };
    let mut gate = TerminalGate::new();
    assert_eq!(gate.feed(&disabled, false, "rm -rf /\n"), None);
    let mut gate = TerminalGate::new();
    assert_eq!(gate.feed(&policy, false, "\u{1b}[A"), None);
    assert_eq!(gate.feed(&policy, true, "\r"), None);
}

#[test]
fn dynamic_command_words_with_destructive_arguments_are_refused() {
    // The command word is computed at run time (`$x`, `$(...)`, `${x}`): the classifier cannot see which
    // program will run, so a destructive literal argument fails closed (`x=rm; $x -rf /`).
    assert!(danger("x=rm; $x -rf /", &[]).is_some());
    assert!(danger("cmd=rm; $cmd -r -f /tmp/x", &[]).is_some());
    assert!(danger("${x} -rf /tmp/x", &[]).is_some());
    assert!(danger("$(which rm) -rf /tmp/x", &[]).is_some());
    // The same dynamic command word with ordinary arguments is not a false positive.
    assert!(danger("$editor notes.txt", &[]).is_none());
    assert!(danger("$(which cargo) test", &[]).is_none());
}
