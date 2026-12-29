//! The event names the interface understands, as a closed set instead of bare strings.
//!
//! Every name here is a wire name: the interface sends and prints `as_str()`, so the bytes never change. Two
//! namespaces share this table because both are compared against strings inside the crate — the agent event's
//! `type`/`kind` (`"tool_start"`, `"turn_end"`, …) and the provider stream's `event`
//! (`"response.output_text.delta"`, …). A name that is not listed is *unknown*, not an error: the caller keeps its
//! previous behaviour (`_ => None`, i.e. nothing is drawn and nothing is dropped or rewritten).

/// One known event name.
///
/// An enum rather than a newtype over `&'static str`: a misspelled variant is a compile error, and matching on it
/// makes the dispatch tables read as the protocol they implement. `#[non_exhaustive]` leaves room for a name that
/// only the other side of the wire grows later.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventKind {
    // Agent events (`type`, or `kind` on replayed events): what the turn reports.
    User,
    Delivered,
    ModelCall,
    Text,
    Reasoning,
    Stream,
    ToolStart,
    ToolOutput,
    ToolEnd,
    TurnEnd,
    Interrupt,
    Notice,
    Edit,
    Line,
    Retry,
    TransportFallback,
    TranscriptEdit,
    // Provider stream events (`stream`'s inner `event`): only the text deltas and the two endings matter.
    ResponseOutputTextDelta,
    ResponseReasoningSummaryTextDelta,
    ResponseOutputItemDone,
    ResponseCompleted,
}

impl EventKind {
    /// Every known name, for tests and for anyone who needs to enumerate the protocol.
    pub const ALL: &[EventKind] = &[
        Self::User,
        Self::Delivered,
        Self::ModelCall,
        Self::Text,
        Self::Reasoning,
        Self::Stream,
        Self::ToolStart,
        Self::ToolOutput,
        Self::ToolEnd,
        Self::TurnEnd,
        Self::Interrupt,
        Self::Notice,
        Self::Edit,
        Self::Line,
        Self::Retry,
        Self::TransportFallback,
        Self::TranscriptEdit,
        Self::ResponseOutputTextDelta,
        Self::ResponseReasoningSummaryTextDelta,
        Self::ResponseOutputItemDone,
        Self::ResponseCompleted,
    ];

    /// The wire name, byte for byte what upstream sends and what the interface prints.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Delivered => "delivered",
            Self::ModelCall => "model_call",
            Self::Text => "text",
            Self::Reasoning => "reasoning",
            Self::Stream => "stream",
            Self::ToolStart => "tool_start",
            Self::ToolOutput => "tool_output",
            Self::ToolEnd => "tool_end",
            Self::TurnEnd => "turn_end",
            Self::Interrupt => "interrupt",
            Self::Notice => "notice",
            Self::Edit => "edit",
            Self::Line => "line",
            Self::Retry => "retry",
            Self::TransportFallback => "transport_fallback",
            Self::TranscriptEdit => "transcript_edit",
            Self::ResponseOutputTextDelta => "response.output_text.delta",
            Self::ResponseReasoningSummaryTextDelta => "response.reasoning_summary_text.delta",
            Self::ResponseOutputItemDone => "response.output_item.done",
            Self::ResponseCompleted => "response.completed",
        }
    }

    /// The known name matching *name*, or `None` for a name this crate does not act on.
    /// An empty or unknown name is `None`, never a panic: unknown events are simply left alone.
    // The name is part of the requested interface; `FromStr` would need an error type nobody here uses.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(name: &str) -> Option<EventKind> {
        Some(match name {
            "user" => Self::User,
            "delivered" => Self::Delivered,
            "model_call" => Self::ModelCall,
            "text" => Self::Text,
            "reasoning" => Self::Reasoning,
            "stream" => Self::Stream,
            "tool_start" => Self::ToolStart,
            "tool_output" => Self::ToolOutput,
            "tool_end" => Self::ToolEnd,
            "turn_end" => Self::TurnEnd,
            "interrupt" => Self::Interrupt,
            "notice" => Self::Notice,
            "edit" => Self::Edit,
            "line" => Self::Line,
            "retry" => Self::Retry,
            "transport_fallback" => Self::TransportFallback,
            "transcript_edit" => Self::TranscriptEdit,
            "response.output_text.delta" => Self::ResponseOutputTextDelta,
            "response.reasoning_summary_text.delta" => Self::ResponseReasoningSummaryTextDelta,
            "response.output_item.done" => Self::ResponseOutputItemDone,
            "response.completed" => Self::ResponseCompleted,
            _ => return None,
        })
    }
}

/// Whether *name* is one of the known event names (`EventKind::from_str(name).is_some()`).
pub fn is_known(name: &str) -> bool {
    EventKind::from_str(name).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_round_trips() {
        for kind in EventKind::ALL {
            assert_eq!(EventKind::from_str(kind.as_str()), Some(*kind));
            assert!(is_known(kind.as_str()));
        }
    }

    #[test]
    fn unknown_names_are_unknown() {
        assert_eq!(EventKind::from_str(""), None);
        assert_eq!(EventKind::from_str("Response.Completed"), None);
        assert!(!is_known("something_new"));
    }
}
