//! The [`Action`] enum: every decision a key press can ask the interface for.

/// What a key press asks the interface to do.
///
/// The variant is the *decision*, not the side effect: the caller still owns the buffer, the log, the host and the
/// clock. Compared with the stub this replaces, `Command`, `Cancel`, `ScrollUp` and `ScrollDown` are gone (nothing
/// upstream produced them) and the entries below were added so each upstream binding has its own assertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// A printable character goes into the message (prompt_toolkit's own insertion binding).
    Insert(String),
    /// A bracketed paste whose line endings [`bracketed_paste`] already normalised.
    Paste(String),
    /// A line break: `Alt-Enter`, `Ctrl-J`, `Shift-Enter`, `Ctrl-Enter`, or a `\` before `Enter`
    /// (`tui.InputArea._bindings.token_operator.apply`, `tui.InputArea._bindings._`).
    Newline,
    /// Send the message (`tui.InputArea._bindings.token_operator.apply`).
    Submit,
    Backspace,
    Delete,
    /// Backspace/Delete next to a paste or image placeholder takes it out whole (`tui.InputArea._bindings.token_operator.apply`).
    DeletePlaceholder {
        before: bool,
    },
    MoveLeft,
    MoveRight,
    WordLeft,
    WordRight,
    /// Ctrl-W (`prompt_toolkit`'s word delete): remove the word before the cursor.
    DeleteWord,
    /// Ctrl-_ / Ctrl-Z on Windows: undo the last edit (`prompt_toolkit`'s own undo binding).
    Undo,
    Redo,
    /// vi NORMAL/INSERT transitions and token-aware operators (`tui.InputArea.edit_in_editor.edit`).
    ViNormal,
    ViInsert,
    ViAppend,
    ViPendingD,
    ViRegister,
    ViDeleteWord,
    ViDeleteChar,
    ViPutAfter,
    ViPutBefore,
    MoveHome,
    MoveEnd,
    SelectLeft,
    SelectRight,
    SelectHome,
    SelectEnd,
    /// Ctrl-C with a selection: copy it (otherwise Ctrl-C is cancel/clear).
    CopySelection,
    /// Ctrl-X: cut the input selection.
    CutSelection,
    HistoryPrev,
    HistoryNext,
    /// Ctrl-R: search what was already sent (`tui.ScreenLog.search`).
    HistorySearch,
    /// Up on an empty input while messages are queued: take the last one back (`tui.ScreenLog.search`).
    TakeBack,
    MenuPrev,
    MenuNext,
    /// Tab, or Enter on an `@file` row: complete, do not send (`tui.ScreenLog.search`).
    MenuComplete,
    /// Enter on `/command`: complete and send (`tui.ScreenLog.search`).
    MenuCompleteAndSubmit,
    /// Enter on a command that takes an argument (`/rename`): complete and add a space (`tui.ScreenLog.search`).
    MenuCompleteWithSpace,
    /// Esc Esc / Ctrl-C on what is typed (`clear_input`, `tui.ScreenLog.search`).
    ClearInput,
    /// Esc Esc on an empty input: back to the start (`tui.ScreenLog.search`).
    Rewind,
    /// First Esc: remember the time and flash "Esc again to …" (`tui.ScreenLog.search`).
    ArmEsc {
        clear: bool,
    },
    /// Stop the turn (`tui.ScreenLog.search`, `tui.ScreenLog.search`).
    Interrupt,
    /// First Ctrl-C: remember the time and flash "Press Ctrl-C again to quit" (`tui.ScreenLog.search`).
    ArmCtrlC,
    /// Leave: the upstream `EOFError` (`tui.ScreenLog.search`, `tui.ScreenLog.search`).
    Quit,
    /// Ctrl-D while the model works and the 3 s window has passed: flash and remember (`tui.ScreenLog.search`).
    ArmCtrlD,
    /// Ctrl-F: start the screen search (`tui.ScreenLog.search`).
    StartSearch,
    /// Esc in the search box (`tui.ScreenLog.search`).
    EndSearch,
    SearchOlder,
    SearchNewer,
    ToggleHelp,
    HelpPrev,
    HelpNext,
    CloseMenu,
    CloseHelp,
    /// Ctrl-G, or Ctrl-X Ctrl-E (`tui.InputArea._bindings._`).
    EditInEditor,
    /// Ctrl-X: the first half of `Ctrl-X Ctrl-E`; the event loop waits for the second key.
    BeginCtrlX,
    /// Ctrl-V (`tui.InputArea._bindings._`).
    PasteImage,
    /// Alt-P (`tui.InputArea._bindings._`).
    ModelPicker,
    /// Ctrl-O on the full screen: flip the global `expanded` (`ui.Interactive.activity`).
    Fold,
    /// Ctrl-O inline: print the last command's whole output (`ui.Interactive.activity`).
    PrintLastCommand,
    /// Ctrl-L (`tui.Host.activity`).
    Redraw,
    PageUp,
    PageDown,
    /// End / Ctrl-End while scrolled: back to the newest output (`tui.Host.activity`).
    ScrollBottom,
    /// Alt-Up / Ctrl-Up (`tui.Host.activity`).
    JumpPrevMessage,
    /// Alt-Down / Ctrl-Down (`tui.Host.activity`).
    JumpNextMessage,
    /// Ctrl-Z where `SIGTSTP` exists (`tui.Host.activity`).
    Suspend,
    /// Say this in the footer hint (`tui.Host.activity`, `tui.Host.activity`).
    Flash(&'static str),
    /// The answer key while nothing is answering: open the first pending question (0.2.2).
    OpenQuestion,
    /// The answer key while answering: leave the dialog for the draft, keeping the card (`_leave_question`, 0.2.2).
    CloseQuestion,
    /// Esc or F3 while answering: give the whole request up (`_reply(None)`, 0.2.2).
    SkipQuestion,
    /// Enter in the answer box: take this answer, or send them all (`tui.InputArea._bindings`).
    AnswerConfirm,
    /// Up in the answer box: the option before the typed one (`tui.InputArea._bindings`).
    AnswerPrev,
    /// Down in the answer box: the option after the typed one (`tui.InputArea._bindings`).
    AnswerNext,
    /// Tab or Right in a picker with several lists: the next list (`tui.select`).
    NextList,
    /// Shift-Tab or Left in a picker with several lists: the list before (`tui.select`).
    PrevList,
}
