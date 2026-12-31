//! `impl App` — menu responsibilities.

use super::*;

impl App {
    /// The menu rows: `/` commands (Freehand's own, then the skills by name), or `@` files when the word before the
    /// cursor starts with `@`. In the middle of a message only skills complete (`tui.InputArea._suggest`).
    ///
    /// `(insert, label, description)`, as `tui.InputArea.play_slam.tick` builds them: a folder inserts `@dir/` without a trailing
    /// space so the menu stays open inside it; a file inserts `@path ` and closes.
    pub(super) fn visible_menu(&self) -> Vec<(String, String, String)> {
        let skills = self.session.skills();
        let skill_rows: Vec<(String, String, String)> = skills
            .iter()
            .map(|skill| {
                let name = format!("/{}", skill.name.to_lowercase());
                let about = if skill.description.is_empty() {
                    "a skill".to_string()
                } else {
                    skill.description.chars().take(200).collect()
                };
                (name.clone(), name, format!("{about} (skill)"))
            })
            .collect();
        let before = &self.input[..self.byte_at(self.cursor)];
        if before.starts_with('/') && !before.contains(' ') && !before.contains('\n') {
            let table = command_table();
            let tail = &before[1..];
            let mut all: Vec<(String, String)> = table
                .iter()
                .map(|(name, about)| ((*name).to_string(), (*about).to_string()))
                .collect();
            for (name, about) in self.session.message_commands() {
                if !all.iter().any(|(seen, _)| *seen == name) {
                    all.push((name, about));
                }
            }
            for (insert, _, desc) in &skill_rows {
                if !all.iter().any(|(seen, _)| seen == insert) {
                    all.push((insert.clone(), desc.clone()));
                }
            }
            let mut rows: Vec<(String, String, String)> = Vec::new();
            for (name, about) in &all {
                if name.starts_with(before) {
                    rows.push((name.clone(), name.clone(), about.clone()));
                }
            }
            if !tail.is_empty() {
                for (name, about) in &all {
                    let body = name.get(1..).unwrap_or("");
                    if body.contains(tail) && !rows.iter().any(|(seen, _, _)| seen == name) {
                        rows.push((name.clone(), name.clone(), about.clone()));
                    }
                }
            }
            return rows;
        }
        let word = if before.chars().next_back().is_some_and(|ch| !ch.is_whitespace()) {
            before.split_whitespace().next_back().unwrap_or("")
        } else {
            ""
        };
        if word.starts_with('/') && before.len() > word.len() && !before.starts_with('!') {
            // In the middle of a message only skills complete, and one already named is not offered again.
            let visible = input::prose(before);
            if !visible.ends_with(word) {
                return Vec::new();
            }
            let prior = &visible[..visible.len() - word.len()];
            let named: Vec<String> = input::inline_names(prior);
            let lower = word.to_lowercase();
            let inner = lower.get(1..).unwrap_or("");
            let mut starts: Vec<(String, String, String)> = Vec::new();
            let mut inside: Vec<(String, String, String)> = Vec::new();
            for (insert, label, desc) in &skill_rows {
                if named.iter().any(|name| format!("/{name}") == *insert) {
                    continue;
                }
                if insert.starts_with(&lower) {
                    starts.push((insert.clone(), label.clone(), desc.clone()));
                } else if !inner.is_empty() && insert.get(1..).unwrap_or("").contains(inner) {
                    inside.push((insert.clone(), label.clone(), desc.clone()));
                }
            }
            starts.extend(inside);
            return starts;
        }
        if !word.starts_with('@') {
            return Vec::new();
        }
        self.sync_files();
        let mut slot = self.files.borrow_mut();
        let Some(index) = slot.as_mut() else {
            return Vec::new();
        };
        index
            .matches(&word[1..], 30)
            .into_iter()
            .map(|path| {
                let folder = path.ends_with('/');
                let insert = format!("@{}{}", path, if folder { "" } else { " " });
                let desc = if folder { "folder".to_string() } else { String::new() };
                (insert, path, desc)
            })
            .collect()
    }

    /// Rebuild the index when the session's folder changed (`/new`, `/resume`, `/fork`).
    pub(super) fn sync_files(&self) {
        let root = self.session.files_root();
        let mut slot = self.files.borrow_mut();
        let same = match (slot.as_ref(), root.as_ref()) {
            (Some(index), Some(root)) => index.root() == root,
            (None, None) => true,
            _ => false,
        };
        if !same {
            *slot = root.map(crate::files::FileIndex::new);
        }
    }

    pub(super) fn menu_visible(&self) -> bool {
        !self.menu_dismissed && !self.help_open && !self.visible_menu().is_empty()
    }

    /// The command the selected row stands for; `None` for an `@file` row, which only completes.
    pub(super) fn selected_menu_name(&self) -> Option<String> {
        if !self.menu_visible() {
            return None;
        }
        let items = self.visible_menu();
        let (insert, _, _) = items.get(self.menu_selected.min(items.len().saturating_sub(1)))?;
        insert.starts_with('/').then(|| insert.clone())
    }

    pub(super) fn complete(&mut self, space: bool) {
        let items = self.visible_menu();
        let Some((insert, _, _)) = items
            .get(self.menu_selected.min(items.len().saturating_sub(1)))
            .cloned()
        else {
            return;
        };
        let at = self.byte_at(self.cursor);
        let before = &self.input[..at];
        let token_start = before
            .rfind(char::is_whitespace)
            .map(|index| index + before[index..].chars().next().map_or(1, char::len_utf8))
            .unwrap_or(0);
        if insert.starts_with('@') {
            // `tui.InputArea._accept_menu`: replace the word before the cursor, not the whole input; a folder keeps the menu.
            self.input.replace_range(token_start..at, &insert);
            self.cursor = self.input[..token_start + insert.len()].chars().count();
            self.menu_dismissed = !insert.ends_with('/');
            self.menu_selected = 0;
            return;
        }
        let mut name = insert;
        if space {
            let after = &self.input[at..];
            if !name.ends_with('/') && !after.starts_with(char::is_whitespace) {
                name.push(' ');
            }
        }
        self.input.replace_range(token_start..at, &name);
        self.cursor = self.input[..token_start + name.len()].chars().count();
        self.menu_dismissed = true;
        self.menu_selected = 0;
    }

    // ---- small state ------------------------------------------------------------------------------------------- //

    pub(super) fn flash(&mut self, text: impl Into<String>) {
        self.flash = Some((text.into(), Instant::now()));
    }

    pub(super) fn current_flash(&self) -> Option<String> {
        self.flash
            .as_ref()
            .filter(|(_, at)| at.elapsed() < FLASH_WINDOW)
            .map(|(text, _)| text.clone())
    }

    pub(super) fn notice(&mut self, text: &str) {
        self.log.push(vec![format!("  {text}")]);
    }
}
