//! Opt-in progress communication: reminders ride existing model requests, they never start a turn of their own.
//!
//! Ported from `runtime/progress.py` (52 lines). [`Reminder`] is a per-turn state machine queried once per model
//! call: it counts consecutive replies that carried no text and asks the model to say something when either the
//! count or the silence grows past a bound. The clock is injectable as `time.monotonic` is upstream — `Instant`,
//! not `SystemTime`, because an NTP jump must not fabricate or swallow a reminder.

use std::sync::Arc;
use std::time::{Duration, Instant};

/// `progress.PROMPT`: appended to the system prompt by `load_prompt` when `cfg["progress_updates"]` is `true`.
///
/// The leading and trailing newline are part of the text (`"""` block quoting upstream) and the line breaks are
/// the ones the prompt file itself has; the model reads this verbatim.
pub const PROMPT: &str = "
## Progress updates
Before your first tool call, state in one sentence what you are about to do. While working, give short updates at
key moments: when you find something, change direction, or hit a blocker. Brief is good; silent is not. One sentence
per update is almost always enough. Use the person's language.
Share useful findings, decisions and next steps, not your internal deliberation. Group related operations into one
update rather than narrating each tool call. Do not invent progress or repeat an update when nothing has changed.
Before a lengthy operation, briefly say what you are doing and why. If work remains, include your update with the
next tool call in the same response: a reply without a tool call ends your turn. Finish with the result, not a promise
to keep working.
";

/// `progress.REMINDER`: the harness note a reminder turns into. It is spliced into the transcript as a provider
/// note, so it must stay one paragraph, word for word.
pub const REMINDER: &str =
    "[harness] The user hasn't heard from you in a while. As you continue, keep them updated when there's \
     something to tell: a finding, a change of plan, or a blocker. One short sentence is enough; don't narrate \
     internal deliberation or invent progress. If work remains, include the update with your next tool call in the \
     same response.";

/// `SILENT_RESPONSES`: consecutive text-less replies that trigger a reminder.
pub const SILENT_RESPONSES: u32 = 5;
/// `SILENT_SECONDS`: seconds without a text-bearing reply that trigger one.
pub const SILENT_SECONDS: u64 = 60;
/// `MAX_REMINDERS`: how many a single silence allows before a substantive reply resets the budget.
pub const MAX_REMINDERS: u32 = 3;

/// `time.monotonic`: injectable so a test can move time without sleeping.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// One user turn's silence budget. Tool output and reasoning are not user-facing progress reports.
pub struct Reminder {
    clock: Clock,
    /// `self.since`: when the last text-bearing reply arrived (or the last reminder re-armed).
    since: Instant,
    /// `self.silent`: consecutive replies without text since then.
    silent: u32,
    /// `self.sent`: reminders emitted since the last text-bearing reply.
    sent: u32,
}

impl Reminder {
    /// `Reminder(clock=None)`: with no injected clock, monotonic time is read directly.
    pub fn new(clock: Option<Clock>) -> Self {
        let clock = clock.unwrap_or_else(|| Arc::new(Instant::now));
        let since = clock();
        Self {
            clock,
            since,
            silent: 0,
            sent: 0,
        }
    }

    /// How many reminders have been emitted in this silence; `progress_reminder.count` journals it.
    pub fn sent(&self) -> u32 {
        self.sent
    }

    /// `observe(text)`: a reply with any non-whitespace text resets all three counters together — including
    /// `sent`, so a later silence gets the full budget again.
    pub fn observe(&mut self, text: &str) {
        if text.trim().is_empty() {
            self.silent += 1;
            return;
        }
        self.since = (self.clock)();
        self.silent = 0;
        self.sent = 0;
    }

    /// `note()`: the reminder to send now, if either bound is passed.
    ///
    /// The check is `silent >= SILENT_RESPONSES or elapsed >= SILENT_SECONDS`, and an all-quiet turn still needs at
    /// least one text-less reply: `not self.silent` short-circuits before the time check, exactly as upstream does.
    /// Re-arming from *this* reminder rather than the original update is what keeps time-based reminders from
    /// piling up.
    pub fn note(&mut self) -> Option<&'static str> {
        if self.silent == 0 || self.sent >= MAX_REMINDERS {
            return None;
        }
        let elapsed = (self.clock)().saturating_duration_since(self.since);
        if self.silent < SILENT_RESPONSES && elapsed < Duration::from_secs(SILENT_SECONDS) {
            return None;
        }
        self.sent += 1;
        self.silent = 0;
        self.since = (self.clock)();
        Some(REMINDER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A manual monotonic clock: `advance` moves it, and cloning the handle shares the time.
    fn clock() -> (Arc<Mutex<Instant>>, Clock, impl Fn(f64)) {
        let now = Arc::new(Mutex::new(Instant::now()));
        let read = Arc::clone(&now);
        let clock: Clock = Arc::new(move || *read.lock().unwrap());
        let advance = {
            let now = Arc::clone(&now);
            move |seconds: f64| {
                let mut current = now.lock().unwrap();
                *current += Duration::from_secs_f64(seconds);
            }
        };
        (now, clock, advance)
    }

    #[test]
    fn five_silent_responses_ask_for_an_update_and_rearm() {
        let (_now, clock, advance) = clock();
        let mut reminder = Reminder::new(Some(clock));

        // Four text-less replies are not enough; the fifth makes the count bound fire.
        for _ in 0..(SILENT_RESPONSES - 1) {
            reminder.observe("");
        }
        assert_eq!(reminder.note(), None, "4 silent replies are below SILENT_RESPONSES");
        reminder.observe("   ");
        assert_eq!(reminder.note(), Some(REMINDER));
        assert_eq!(reminder.sent(), 1);
        // Re-armed: the very next check has no silence to report.
        assert_eq!(reminder.note(), None);

        // The next reminder needs another full count: one short of it is still quiet.
        for _ in 0..(SILENT_RESPONSES - 1) {
            reminder.observe("");
        }
        advance(0.0);
        assert_eq!(reminder.note(), None, "the count starts again from zero");
        reminder.observe("");
        assert_eq!(reminder.note(), Some(REMINDER));
    }

    #[test]
    fn a_minute_of_silence_after_one_textless_reply_is_enough() {
        let (_now, clock, advance) = clock();
        let mut reminder = Reminder::new(Some(clock));
        reminder.observe("");
        advance(59.9);
        assert_eq!(reminder.note(), None, "just under SILENT_SECONDS is still quiet");
        advance(0.2);
        assert_eq!(reminder.note(), Some(REMINDER));
        assert_eq!(reminder.sent(), 1);
    }

    #[test]
    fn no_reminder_without_a_textless_reply_even_after_a_long_wait() {
        let (_now, clock, advance) = clock();
        let mut reminder = Reminder::new(Some(clock));
        advance(600.0);
        assert_eq!(
            reminder.note(),
            None,
            "`not self.silent` short-circuits the time bound upstream"
        );
    }

    #[test]
    fn a_text_bearing_reply_resets_the_silence_and_the_reminder_budget() {
        let (_now, clock, _advance) = clock();
        let mut reminder = Reminder::new(Some(clock));
        for _ in 0..SILENT_RESPONSES {
            reminder.observe("");
        }
        assert!(reminder.note().is_some());
        reminder.observe(" I found the bug ");
        assert_eq!(reminder.sent(), 0, "substantive output clears the budget");
        for _ in 0..(SILENT_RESPONSES - 1) {
            reminder.observe("");
        }
        assert_eq!(reminder.note(), None);
        // A text-less reply cannot fire once the budget is spent: three reminders per silence is the cap.
        let mut reminder = Reminder::new(None);
        for _ in 0..SILENT_RESPONSES {
            reminder.observe("");
        }
        assert!(reminder.note().is_some());
        reminder.observe("");
        assert!(reminder.note().is_none(), "the re-arm zeroed `silent` too");
    }

    #[test]
    fn at_most_three_reminders_per_silence() {
        let (_now, clock, _advance) = clock();
        let mut reminder = Reminder::new(Some(clock));
        let mut fired = 0;
        for _ in 0..(SILENT_RESPONSES * 5) {
            reminder.observe("");
            if reminder.note().is_some() {
                fired += 1;
            }
        }
        assert_eq!(fired, MAX_REMINDERS, "MAX_REMINDERS caps a run of silent replies");
    }
}
