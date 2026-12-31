//! `impl App` — question_ui responsibilities.

use super::*;

impl App {
    /// The modal question as rows under the history (`tui.picker_body`, `tui.picker_body`): title, subtitle,
    /// the window of choices around the selection, and the one-line key hint.
    pub(super) fn question_lines(&self) -> Vec<String> {
        let Some(asking) = self.asking.as_ref() else {
            return Vec::new();
        };
        let mut out = vec![format!(" {}", asking.question.title())];
        match &asking.question {
            Question::Select {
                subtitle,
                filterable,
                tabs,
                empty,
                ..
            } => {
                // Several lists: the one in view on a band, or what the search across them all covers
                // (`picker_body(tabs=)`).
                let searching = !asking.filter.trim().is_empty();
                if let Some(tabs) = tabs {
                    if searching {
                        out.push(format!("   {}", tabs.across));
                    } else {
                        out.push(format!(
                            " {}",
                            crate::layout::tab_line(&tabs.names, asking.tab, self.layout.width)
                        ));
                    }
                }
                // `subtitle` is one per list (and one more for the search) when there are tabs.
                let about = match tabs {
                    Some(tabs) => tabs.subtitle(asking.tab, searching),
                    None => subtitle.clone(),
                };
                for line in about.lines().filter(|line| !line.trim().is_empty()) {
                    out.push(format!(" {line}"));
                }
                let matches = self.question_matches();
                let total = matches.len();
                // The selected row stays in view; at most `PICKER_ROWS` rows are drawn (`tui.PICKER_ROWS`).
                let start = asking
                    .selected
                    .saturating_sub(PICKER_ROWS / 2)
                    .min(total.saturating_sub(PICKER_ROWS));
                let stop = (start + PICKER_ROWS).min(total);
                for (offset, index) in matches[start..stop].iter().enumerate() {
                    let choice = &asking.question.choices()[*index];
                    let mark = if start + offset == asking.selected {
                        " ❯ "
                    } else {
                        "   "
                    };
                    let detail = if choice.detail.is_empty() {
                        String::new()
                    } else {
                        format!("  {}", choice.detail)
                    };
                    out.push(format!("{mark}{}{detail}", choice.label));
                }
                if total == 0 {
                    // `empty` is said of a list without rows (`select(empty=)`), else upstream's own sentence.
                    out.push(format!(
                        "   {}",
                        if empty.is_empty() {
                            "nothing matches".to_string()
                        } else {
                            empty.clone()
                        }
                    ));
                }
                if total > PICKER_ROWS {
                    out.push(format!("   {} of {} · ↑↓ for more", asking.selected + 1, total));
                }
                if *filterable && !asking.filter.is_empty() {
                    out.push(format!(" ⌕ {}", asking.filter));
                }
                let mut hint = "   ↑↓ choose · enter select · esc cancel".to_string();
                if tabs.is_some() {
                    hint.push_str(" · ←→ connection");
                }
                if *filterable {
                    hint.push_str(if searching {
                        ""
                    } else if tabs.is_some() {
                        " · type to search all"
                    } else {
                        " · type to filter"
                    });
                }
                out.push(hint);
            }
            Question::Secret { detail, .. } => {
                if !detail.is_empty() {
                    out.push(format!(" {detail}"));
                }
                // Only dots: a key is never shown (`PasswordProcessor(char="•")`, `tui.select.shown`).
                out.push(format!(" › {}", "•".repeat(asking.filter.chars().count())));
                out.push("   enter save · esc cancel".to_string());
            }
            Question::Text { detail, .. } => {
                if !detail.is_empty() {
                    out.push(format!(" {detail}"));
                }
                out.push(format!(" › {}", asking.filter));
                out.push("   enter save · esc cancel".to_string());
            }
        }
        out
    }

    // ---- the keys ---------------------------------------------------------------------------------------------- //

    /// Open a modal question (`tui.select` / `tui.secret`); the keys go to it until it is answered.
    pub(super) fn ask(&mut self, question: Question) {
        let initial = match &question {
            Question::Select { choices, initial, .. } => (*initial).min(choices.len().saturating_sub(1)),
            Question::Secret { .. } => 0,
            Question::Text { .. } => 0,
        };
        let filter = match &question {
            Question::Text { initial, .. } => initial.clone(),
            _ => String::new(),
        };
        // `state["tab"] = tab if tabs else 0`: the list in view when the rows are several lists.
        let (tab, lists) = match &question {
            Question::Select { tabs: Some(tabs), .. } => (tabs.start.min(tabs.names.len() - 1), tabs.names.len()),
            _ => (0, 0),
        };
        self.asking = Some(Asking {
            question,
            selected: initial,
            filter,
            tab,
            left: vec![None; lists],
        });
    }

    /// Whether a modal question is open; the driver draws it and sends keys to [`App::key`] as usual.
    pub fn asking(&self) -> Option<&Asking> {
        self.asking.as_ref()
    }

    /// The row indices still listed after the typed filter (`tui.select`'s `shown`).
    ///
    /// With tabs the rows of the list in view are shown while nothing is typed, and a query searches every list at
    /// once — on the label, the detail, and the name of the list the row is in.
    pub fn question_matches(&self) -> Vec<usize> {
        let Some(asking) = self.asking.as_ref() else {
            return Vec::new();
        };
        let Question::Select {
            choices,
            filterable,
            tabs,
            ..
        } = &asking.question
        else {
            return Vec::new();
        };
        let needle = asking.filter.to_lowercase();
        let searching = !needle.trim().is_empty();
        choices
            .iter()
            .enumerate()
            .filter(|(index, choice)| {
                if !*filterable {
                    return true;
                }
                if !searching {
                    // `if tabs and not q: found = [i for i in range(len(rows)) if here(i)]`
                    return tabs
                        .as_ref()
                        .is_none_or(|tabs| tabs.of.get(*index) == Some(&asking.tab));
                }
                if choice.label.to_lowercase().contains(&needle) || choice.detail.to_lowercase().contains(&needle) {
                    return true;
                }
                // `q in tabs[tab_of[i]].lower()`: a query names a list, and every model of it is found.
                tabs.as_ref().is_some_and(|tabs| {
                    tabs.of
                        .get(*index)
                        .and_then(|at| tabs.names.get(*at))
                        .is_some_and(|name| name.to_lowercase().contains(&needle))
                })
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// Move to another of the picker's lists (`tui.select`'s `turn`): Left/Right or Tab.
    ///
    /// Each list remembers where it was left, the query is dropped (it was a search of every list, and this is one of
    /// them), and the row goes back to where that list was.
    pub(super) fn question_turn(&mut self, step: isize) {
        let Some(asking) = self.asking.as_mut() else {
            return;
        };
        let lists = match &asking.question {
            Question::Select { tabs: Some(tabs), .. } => tabs.names.len(),
            _ => 0,
        };
        if lists == 0 {
            return;
        }
        if asking.filter.is_empty() {
            if let Some(slot) = asking.left.get_mut(asking.tab) {
                *slot = Some(asking.selected);
            }
        }
        asking.filter.clear();
        asking.tab = ((asking.tab as isize + step).rem_euclid(lists as isize)) as usize;
        let remembered = asking.left.get(asking.tab).copied().flatten();
        let first = self.question_matches().first().copied().unwrap_or(0);
        if let Some(asking) = self.asking.as_mut() {
            asking.selected = remembered.unwrap_or(first);
        }
        self.question_clamp();
    }

    /// Keep the selected row inside the list in view: `state["at"]` may point at a row of another list after a
    /// search of all of them was dropped (`tui.select`'s `backspace`).
    pub(super) fn question_clamp(&mut self) {
        let matches = self.question_matches();
        let Some(asking) = self.asking.as_mut() else {
            return;
        };
        if !matches.is_empty() && asking.selected >= matches.len() {
            asking.selected = matches.len() - 1;
        }
    }

    // ---- the model's own questions (`request_user_input`, `questions.py`) --------------------------------------- //

    /// Hand the interface the box the runtime asks its questions through
    /// (`ui.Interactive.question_boxes[session_dir]`, `Agent.user_input`). Without one the interface still shows the
    /// question, and answering it has nothing to hand the answer to.
    pub fn attach_questions(&mut self, questions: Arc<freehand_agent::questions::Questions>) {
        self.questions = Some(questions);
    }

    /// Hand the answer to a question programmatically, as a test or a non-terminal driver does.
    ///
    /// Returns whether a question was open; the command then runs on with the answer queued.
    pub fn answer(&mut self, answer: Answer) -> bool {
        if self.asking.take().is_none() {
            return false;
        }
        if let Some(interaction) = self.interaction.as_ref() {
            interaction.answer(answer);
        }
        self.run_command();
        true
    }

    /// Keys while a modal question is open: up/down move, Enter picks, Esc cancels, typing filters (`tui.select.move`).
    pub(super) fn question_key(&mut self, action: Action) -> Option<i32> {
        match action {
            Action::Insert(text) | Action::Paste(text) => self.question_type(&text),
            Action::Backspace => {
                if let Some(asking) = self.asking.as_mut() {
                    asking.filter.pop();
                    asking.selected = 0;
                }
                // Back in one list after a search of every one of them: the row goes back to where that list was
                // left (`if idx and state["at"] not in idx: state["at"] = left.get(state["tab"], idx[0])`).
                let empty = self.asking.as_ref().is_some_and(|asking| asking.filter.is_empty());
                let remembered = self
                    .asking
                    .as_ref()
                    .and_then(|asking| asking.left.get(asking.tab).copied().flatten());
                if empty {
                    if let (Some(at), Some(asking)) = (remembered, self.asking.as_mut()) {
                        asking.selected = at;
                    }
                }
                self.question_clamp();
            }
            Action::HistoryPrev | Action::MenuPrev | Action::PageUp | Action::HelpPrev => {
                self.question_move(-1, 1);
            }
            Action::HistoryNext | Action::MenuNext | Action::PageDown | Action::HelpNext => {
                self.question_move(1, 1);
            }
            // ←/→ and Tab walk the picker's lists (`tui.select`'s own bindings), when it has more than one.
            Action::NextList => self.question_turn(1),
            Action::PrevList => self.question_turn(-1),
            Action::Submit | Action::MenuCompleteAndSubmit => self.question_choose(),
            // Esc, Ctrl-C and Ctrl-D give the question up (`tui.select.offered`, `tui.select`).
            Action::ArmEsc { .. }
            | Action::Interrupt
            | Action::ArmCtrlC
            | Action::ArmCtrlD
            | Action::Quit
            | Action::CloseMenu
            | Action::CloseHelp => {
                self.answer(Answer::Cancelled);
            }
            _ => {}
        }
        None
    }

    pub(super) fn question_type(&mut self, text: &str) {
        let Some(asking) = self.asking.as_mut() else { return };
        match &asking.question {
            Question::Secret { .. } => {
                // A key's whitespace is dropped, as `tui.secret` does.
                asking
                    .filter
                    .push_str(&text.chars().filter(|ch| !ch.is_whitespace()).collect::<String>());
            }
            Question::Text { .. } => asking.filter.push_str(text),
            Question::Select { filterable: false, .. } => {}
            Question::Select { .. } => {
                asking.filter.push_str(text);
                asking.selected = 0;
            }
        }
    }

    pub(super) fn question_move(&mut self, direction: isize, step: usize) {
        let matches = self.question_matches().len();
        let Some(asking) = self.asking.as_mut() else { return };
        if matches == 0 {
            return;
        }
        let delta = direction * step as isize;
        asking.selected = (asking.selected as isize + delta).clamp(0, matches as isize - 1) as usize;
    }

    pub(super) fn question_choose(&mut self) {
        let answer = {
            let Some(asking) = self.asking.as_ref() else { return };
            match &asking.question {
                Question::Secret { .. } | Question::Text { .. } => Answer::Text(asking.filter.clone()),
                Question::Select { .. } => {
                    let matches = self.question_matches();
                    let Some(index) = matches.get(asking.selected.min(matches.len().saturating_sub(1))) else {
                        return;
                    };
                    Answer::Picked(*index)
                }
            }
        };
        self.answer(answer);
    }
}
