//! The console-fence state machine of `session.export_markdown`.
//!
//! The expected line order below is the one upstream `session.export_markdown` printed for this journal in a sandbox
//! (`FREEHAND_HOME` pointed at a temporary home, journal written by hand): a `bash` call followed by an assistant
//! message closes the fence, the matching result reopens it when it arrives after other events, and an interrupt
//! closes a call that never got its result.

use freehand_session::console::{ConsoleFence, CONSOLE, FENCE};

/// What an exporter built on the flag would write, for one event: the state-machine lines, then the event's own.
fn event(fence: &mut ConsoleFence, kind: &str, tool: &str, out: &mut Vec<String>) {
    out.extend(fence.before(kind).map(str::to_string));
    match (kind, tool) {
        ("tool_call", "bash") => out.push(fence.opened().to_string()),
        ("tool_result", "bash") => {
            if let Some(opening) = fence.closed_by_result() {
                out.push(opening.to_string());
            }
            out.push(FENCE.to_string());
            out.push(String::new());
        }
        _ => out.push(format!("<{kind}>")),
    }
}

#[test]
fn a_console_is_closed_before_the_events_upstream_closes_it_for() {
    let mut fence = ConsoleFence::new();
    let mut out = Vec::new();
    event(&mut fence, "user", "", &mut out);
    event(&mut fence, "tool_call", "bash", &mut out); // opens
    event(&mut fence, "assistant", "", &mut out); // closes first
    event(&mut fence, "tool_result", "bash", &mut out); // was closed: reopen
    event(&mut fence, "tool_call", "bash", &mut out); // opens again
    event(&mut fence, "tool_result", "bash", &mut out); // already open: no second opening
    event(&mut fence, "user", "", &mut out);
    event(&mut fence, "tool_call", "bash", &mut out); // opens and never gets a result
    event(&mut fence, "interrupt", "", &mut out); // closes first
    out.extend(fence.finish().map(str::to_string));

    assert_eq!(
        out,
        vec![
            "<user>".to_string(),
            CONSOLE.to_string(), // bash call 1 opens
            FENCE.to_string(),   // assistant closes it first
            String::new(),
            "<assistant>".to_string(),
            CONSOLE.to_string(), // result 1 has to reopen it
            FENCE.to_string(),
            String::new(),
            CONSOLE.to_string(), // bash call 2 opens
            FENCE.to_string(),   // result 2 closes it, no second opening
            String::new(),
            "<user>".to_string(),
            CONSOLE.to_string(), // bash call 3 opens
            FENCE.to_string(),   // interrupt closes it first
            String::new(),
            "<interrupt>".to_string(),
        ]
    );
}

#[test]
fn a_console_left_open_at_the_end_is_closed_once() {
    let mut fence = ConsoleFence::new();
    assert_eq!(fence.before("user").count(), 0);
    assert_eq!(fence.opened(), CONSOLE);
    assert!(fence.is_open());
    assert_eq!(fence.finish().collect::<Vec<_>>(), vec![FENCE, ""]);
    assert!(!fence.is_open());
    assert_eq!(fence.finish().count(), 0, "closing twice would add a stray fence");
    // Only the kinds upstream names break out of a console; a tool result is handled by `closed_by_result`.
    assert_eq!(fence.opened(), CONSOLE);
    assert_eq!(fence.before("tool_result").count(), 0);
    assert_eq!(fence.before("assistant").collect::<Vec<_>>(), vec![FENCE, ""]);
    // A result with no console open has to open one before its body is written.
    assert_eq!(fence.closed_by_result(), Some(CONSOLE));
    assert_eq!(fence.closed_by_result(), Some(CONSOLE));
    assert!(!fence.is_open(), "a result always closes the console");
}
