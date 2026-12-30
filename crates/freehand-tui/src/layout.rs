//! Where things sit on the screen: the footer, the menu, the help and the stage.
//!
//! Ported from `tui.py`'s layout (`tui.InputBuffer.cut_tokens`) and `meter.py`. `A-M5-06` compares the rendered lines with the
//! golden files in `tests/fixtures/layout/`, which `gen_layout_fixtures.py` exports from the upstream code itself.
//!
//! Only characters and cells are decided here: colour is `render.rs`'s business, so every function returns plain
//! text. Widths are terminal cells (`unicode-width`), never `char` counts — the footer and the menu hold CJK, arrows
//! and `…`, and a `ljust` on characters would shift every row beside them.

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Rows of the menu before it scrolls (`tui.select.every`).
pub const MENU_ROWS: usize = 8;
/// A context bar shorter than this is replaced by a percentage (`tui.select.every`).
pub const BAR_MIN: usize = 8;
/// Rows the stage takes while a slam plays (`meter.STAGE_ROWS`).
pub const STAGE_ROWS: usize = 4;

// ---- the slam's clock, in frames of a 30 fps clock (`meter.STAGE_ROWS`) ----------------------------------------- //
const TRAVEL: usize = 10;
const WAIT: usize = 60;
const ARM: usize = 16;
const GO: usize = 30;
const HIT: usize = 44;
const END: usize = 90;
const HOLD: usize = 45;
const FPS: f64 = 30.0;
const PULSE: f64 = 1.2;
/// The slam's clock rate in frames per second (`meter.FPS`).
pub const SLAM_FPS: f64 = FPS;
/// Total frames a slam runs (`meter.TOTAL = 2 * TRAVEL + WAIT + END + HOLD`).
pub const SLAM_TOTAL: f64 = (2 * TRAVEL + WAIT + END + HOLD) as f64;

/// `tui.SHORTCUTS`: the help screen's keys, filled down the columns so related keys stay together.
pub const SHORTCUTS: [(&str, &str); 18] = [
    ("/", "commands"),
    ("@", "mention a file"),
    ("!", "shell command"),
    ("enter", "send"),
    ("alt+enter", "new line"),
    ("↑ ↓", "history"),
    ("ctrl+r", "search history"),
    ("ctrl+g", "edit in $EDITOR"),
    ("alt+p", "switch model"),
    ("esc", "stop the model"),
    ("esc esc", "rewind, or clear"),
    ("ctrl+o", "command output"),
    ("ctrl+v", "paste an image"),
    ("pgup pgdn", "scroll"),
    ("ctrl+f", "search"),
    ("alt+↑ ↓", "your messages"),
    ("ctrl+l", "redraw"),
    ("ctrl+d", "quit"),
];

const PARTS: [char; 9] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];

/// The three bar styles `meter.KINDS` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BarKind {
    /// A thin line.
    Line,
    /// A longer thin line: the default (`ui.Interactive.footer_parts`).
    #[default]
    Wide,
    /// A solid bar in eighths of a cell.
    Block,
}

impl BarKind {
    /// `meter.KINDS`: "line", "wide", "block"; anything else is the wide default.
    pub fn parse(name: &str) -> Self {
        match name {
            "line" => BarKind::Line,
            "block" => BarKind::Block,
            _ => BarKind::Wide,
        }
    }

    /// The name `meter.KINDS` (and `tui.py`'s `bar_kind`) uses.
    pub fn name(self) -> &'static str {
        match self {
            BarKind::Line => "line",
            BarKind::Wide => "wide",
            BarKind::Block => "block",
        }
    }
}

/// The parts of the screen that are not the log.
#[derive(Debug, Default, Clone, Copy)]
pub struct Layout {
    pub width: usize,
    pub height: usize,
}

/// The footer's hint: what to say when nothing is being flashed (`tui.InputArea._help`).
#[derive(Debug, Clone)]
pub struct Hint {
    text: String,
    /// A search's count is never given up, as a flash is never given up (`tui.InputArea._help`).
    search: bool,
}

impl Default for Hint {
    fn default() -> Self {
        Hint::shortcuts()
    }
}

impl Hint {
    pub fn shortcuts() -> Self {
        Hint {
            text: "? for shortcuts".to_string(),
            search: false,
        }
    }

    pub fn busy() -> Self {
        Hint {
            text: "enter queues a message".to_string(),
            search: false,
        }
    }

    pub fn shell() -> Self {
        Hint {
            text: "! shell · the model sees the output · !! keeps it private".to_string(),
            search: false,
        }
    }

    /// vim's normal mode: typing goes back to the message with i or a.
    pub fn normal() -> Self {
        Hint {
            text: "-- NORMAL -- · i or a to type".to_string(),
            search: false,
        }
    }

    /// A question's dialog is open: the answer key returns to the message (`tui.InputArea._hints`, 0.2.2).
    pub fn answering_key(label: &str) -> Self {
        Hint {
            text: format!("{label} returns to your message"),
            search: false,
        }
    }

    /// The 0.2.1 wording, kept for callers that still ask for it.
    pub fn answering() -> Self {
        Hint {
            text: "esc returns to your message".to_string(),
            search: false,
        }
    }

    /// Ctrl-F: what the search has found so far. `typed` is false before the first key.
    pub fn finding(typed: bool, which: usize, count: usize) -> Self {
        let got = if !typed {
            "type to search".to_string()
        } else if count == 0 {
            "no match".to_string()
        } else {
            format!("{which} of {count}")
        };
        Hint {
            text: format!("{got} · enter/n older · N newer · esc close"),
            search: true,
        }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// True while Ctrl-F's query is open.
    pub fn is_search(&self) -> bool {
        self.search
    }
}

/// What the footer draws (`tui.InputArea._help`): the model and a hint on the left, context and cost on the right.
#[derive(Debug, Clone, Default)]
pub struct FooterState {
    /// `cfg["model"]`.
    pub model: String,
    /// `cfg["reasoning_effort"]`.
    pub effort: String,
    /// The share of the context window in use; `None` before the first request (`ui.cost_text`).
    pub level: Option<f64>,
    /// `footer_parts`' tail: cost pieces, " · " separated (`ui.footer_parts`).
    pub tail: String,
    pub hint: Hint,
    /// A flash takes the hint's place and is never given up.
    pub flash: Option<String>,
    pub kind: BarKind,
    /// A slam is on the stage, so the footer's bar keeps its place empty (`tui.InputArea.flash`).
    pub staging: bool,
}

impl FooterState {
    pub fn new(model: impl Into<String>, effort: impl Into<String>) -> Self {
        FooterState {
            model: model.into(),
            effort: effort.into(),
            ..FooterState::default()
        }
    }

    /// "model · effort", what `footer_parts` puts before the bar (`ui.footer_parts`).
    pub fn head(&self) -> String {
        format!("{} · {}", self.model, self.effort)
    }
}

/// The help screen's page, as `tui.ask.head` decides it.
#[derive(Debug, Clone, Default)]
pub struct HelpView {
    pub lines: Vec<String>,
    pub page: usize,
    pub pages: usize,
    pub paged: bool,
}

/// One context edit, from the share in use before it to the share after (`meter.Slam.__init__`).
#[derive(Debug, Clone)]
pub struct Slam {
    /// Shares of the window, 0..1.
    pub before: f64,
    pub after: f64,
    /// e.g. "48.2K → ≈9.6K tokens (-80%)".
    pub note: String,
    /// True when the model edited its own context.
    pub by_model: bool,
}

impl Slam {
    /// Whether the animation has finished (`meter.Slam.done`).
    pub fn done(&self, frame: f64) -> bool {
        frame >= SLAM_TOTAL
    }

    pub fn new(before: f64, after: f64, note: impl Into<String>) -> Self {
        Slam {
            before: before.clamp(0.0, 1.0),
            after: after.clamp(0.0, 1.0),
            note: note.into(),
            by_model: true,
        }
    }

    pub fn by_user(before: f64, after: f64, note: impl Into<String>) -> Self {
        Slam {
            by_model: false,
            ..Slam::new(before, after, note)
        }
    }

    fn doing(&self) -> &'static str {
        if self.by_model {
            "The model is editing its own context"
        } else {
            "Loading your edited context"
        }
    }

    fn done_label(&self) -> &'static str {
        if self.by_model {
            "The model edited its own context"
        } else {
            "You edited the context"
        }
    }

    /// Where the bar ends at slam frame `f`, in percent (`meter.bar`).
    pub fn edge(&self, f: f64) -> f64 {
        let a = self.before * 100.0;
        let b = self.after * 100.0;
        if f < ARM as f64 {
            return a;
        }
        let pull = 2.5_f64.min((100.0 - a) / 2.0);
        if f < GO as f64 {
            return a + pull * (1.0 - (1.0 - (f - ARM as f64) / (GO - ARM) as f64).powi(3));
        }
        if f < HIT as f64 {
            return a + pull + (b - a - pull) * ((f - GO as f64) / (HIT - GO) as f64).powi(4);
        }
        let t = f - HIT as f64;
        (b + 2.6 * (-t / 5.0).exp() * (t * 0.8).sin()).max(0.0)
    }

    /// The result line held on the stage, cell for cell what the scrollback prints after it (`meter.stage`).
    pub fn line(&self) -> String {
        let mut out = format!(" ◆ {}", self.done_label());
        if !self.note.is_empty() {
            out.push_str(" · ");
            out.push_str(&self.note);
        }
        out
    }
}

impl Layout {
    pub fn new(width: usize, height: usize) -> Self {
        Layout { width, height }
    }

    /// The status line under the input: meter, model, effort, hints (`tui.InputArea._help`).
    pub fn footer(&self, state: &FooterState) -> String {
        self.compose(state).0
    }

    /// Where the bar sits in the footer: (column, cells), which the stage travels from and back to
    /// (`tui.cells`, `meter.footer`).
    pub fn footer_origin(&self, state: &FooterState) -> (usize, usize) {
        self.compose(state).1
    }

    fn compose(&self, state: &FooterState) -> (String, (usize, usize)) {
        let width = self.width;
        let head = state.head();
        let finding = state.hint.is_search();
        // A flash takes the hint's place; while a search runs its count is the hint (`tui.ScreenLog.search`).
        let flashing = state.flash.is_some() && !finding;
        let hint = if flashing {
            state.flash.clone().unwrap_or_default()
        } else {
            state.hint.as_str().to_string()
        };
        let keep = state.flash.is_some() || finding;

        let pieces: Vec<&str> = state.tail.split(" · ").filter(|t| !t.is_empty()).collect();
        let cost: Vec<&str> = pieces.iter().copied().filter(|t| t.contains('$')).collect();
        let other: Vec<&str> = pieces.iter().copied().filter(|t| !t.contains('$')).collect();
        let nominal = if state.level.is_some() {
            self.bar_width(state.kind)
        } else {
            0
        };

        // The five give-ups, in order: shorten the bar, drop the bar, drop the cost, drop the hint, drop the rest of
        // the right side (`tui.InputArea._hints`).
        let plan = [
            (true, true, true, true),
            (false, true, true, true),
            (false, false, true, true),
            (false, false, keep, true),
            (false, false, keep, false),
        ];
        let mut chosen: Option<(String, String, usize, String)> = None;
        let mut last = (String::new(), String::new(), 0usize, String::new());
        for (bar, with_cost, with_hint, with_box) in plan {
            let n0 = if bar { nominal } else { 0 };
            let built = self.build(state, &head, &hint, &cost, &other, n0, with_cost, with_hint, with_box);
            let over = (cw(&built.0) + cw(&built.1)) as i64 + 2 - width as i64;
            if over > 0 {
                let shrunk = built.2 as i64 - over;
                if shrunk >= BAR_MIN as i64 {
                    let again = self.build(
                        state,
                        &head,
                        &hint,
                        &cost,
                        &other,
                        shrunk as usize,
                        with_cost,
                        with_hint,
                        with_box,
                    );
                    last = again;
                    chosen = Some(last.clone());
                    break;
                }
            }
            last = built;
            if over <= 0 {
                chosen = Some(last.clone());
                break;
            }
        }

        let (left, right, n, label) = match chosen {
            Some(value) => value,
            None => {
                let left = if keep {
                    format!("  {hint}")
                } else {
                    format!("  {}", fit(&head, width.saturating_sub(4).max(1)))
                };
                (left, String::new(), last.2, last.3)
            }
        };
        let fill = (width as i64 - cw(&left) as i64 - cw(&right) as i64).max(0) as usize;
        let text = format!("{left}{}{right}", " ".repeat(fill));
        let col = (width as i64 - cw(&right) as i64).max(0) as usize + cw(&label);
        (text, (col, if n == 0 { 12 } else { n }))
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        &self,
        state: &FooterState,
        head: &str,
        hint: &str,
        cost: &[&str],
        other: &[&str],
        n: usize,
        with_cost: bool,
        with_hint: bool,
        with_box: bool,
    ) -> (String, String, usize, String) {
        let level = state.level.unwrap_or(0.0);
        // With no room for a bar the label says the percentage instead (`tui.InputArea._footer.build`).
        let label = if n > 0 {
            "context ".to_string()
        } else if state.level.is_some() {
            format!("{}% context", py_round(level * 100.0))
        } else {
            String::new()
        };
        let mut right = String::new();
        right.push_str(&label);
        if n > 0 {
            if state.staging {
                // The bar is up on the stage: its place here stays empty (`tui.InputArea._footer.build`).
                right.push_str(&" ".repeat(n + 1 + 4));
            } else {
                right.push_str(&bar_text(level * 100.0, n, state.kind));
                right.push(' ');
                right.push_str(&format!("{:>3}%", py_round(level * 100.0)));
            }
        }
        if with_cost {
            for text in cost {
                add_piece(&mut right, text);
            }
        }
        if with_box {
            for text in other {
                add_piece(&mut right, text);
            }
        }
        right.push_str("  ");
        let mut left = format!("  {head}");
        if with_hint {
            left.push_str("   ");
            left.push_str(hint);
        }
        (left, right, n, label)
    }

    /// `meter.bar_width`: how many cells the footer's bar gets; 0 when the footer is too narrow for one.
    pub fn bar_width(&self, kind: BarKind) -> usize {
        if self.width < 72 {
            return 0;
        }
        if kind == BarKind::Wide {
            if self.width < 90 {
                16
            } else if self.width < 100 {
                24
            } else if self.width < 140 {
                40
            } else {
                48
            }
        } else if self.width < 90 {
            12
        } else if self.width < 100 {
            16
        } else if self.width < 140 {
            24
        } else {
            32
        }
    }

    /// The commands or files that match what is typed (`tui.InputArea.play_slam.tick`, `tui.InputArea._layout.prefix`).
    ///
    /// `/` prefixes match at the start, then anywhere in the name; the list keeps the order `commands` has, so the
    /// menu does not shuffle between keystrokes.
    pub fn suggest(prefix: &str, commands: &[(&str, &str)]) -> Vec<(String, String)> {
        if !prefix.starts_with('/') || prefix.contains(' ') || prefix.contains('\n') {
            return Vec::new();
        }
        let tail = &prefix[1..];
        let mut out: Vec<(String, String)> = Vec::new();
        for (name, about) in commands {
            if name.starts_with(prefix) {
                out.push(((*name).to_string(), (*about).to_string()));
            }
        }
        if !tail.is_empty() {
            for (name, about) in commands {
                let body = name.get(1..).unwrap_or("");
                if body.contains(tail) && !out.iter().any(|(seen, _)| seen == name) {
                    out.push(((*name).to_string(), (*about).to_string()));
                }
            }
        }
        out
    }

    /// The menu shown while a slash command is being typed (`tui.select.shown`).
    ///
    /// `selected` is the row Enter takes: it is marked and in the accent. The window scrolls with it; the label
    /// column is as wide as the longest name of the *whole* list, so descriptions do not shift while it scrolls.
    pub fn menu(&self, prefix: &str, commands: &[(&str, &str)], selected: usize) -> Vec<String> {
        let items: Vec<(String, String, String)> = Self::suggest(prefix, commands)
            .into_iter()
            .map(|(insert, about)| (insert.clone(), insert, about))
            .collect();
        self.menu_rows(&items, selected)
    }

    /// The menu for rows that are already chosen: `(insert, label, description)`.
    ///
    /// A command's three fields are the same word twice plus its help; an `@file` row inserts `@path ` (a folder
    /// without the space, so the menu stays open inside it) while its label is the path alone — `tui.InputArea.play_slam.tick`.
    pub fn menu_rows(&self, items: &[(String, String, String)], selected: usize) -> Vec<String> {
        if items.is_empty() {
            return Vec::new();
        }
        let at = selected.min(items.len() - 1);
        let start = ((at as i64 - (MENU_ROWS / 2) as i64).min(items.len() as i64 - MENU_ROWS as i64)).max(0) as usize;
        let rows = &items[start..(start + MENU_ROWS).min(items.len())];
        let width = self.width;
        let max_label = items.iter().map(|(_, label, _)| cw(label)).max().unwrap_or(0);
        let label_w = (max_label + 3).min(40).min(width.saturating_sub(4).max(10));
        let desc_room = width as i64 - label_w as i64 - 4;

        let mut out = Vec::with_capacity(rows.len() + 1);
        for (offset, (_, label, desc)) in rows.iter().enumerate() {
            let i = start + offset;
            let mut line = String::new();
            line.push_str(if i == at { " ❯ " } else { "   " });
            line.push_str(&pad(&fit(label, label_w - 1), label_w));
            if !desc.is_empty() && desc_room >= 12 {
                line.push_str(&fit(desc, desc_room as usize));
            }
            out.push(line);
        }
        if items.len() > MENU_ROWS {
            out.push(format!("   {} of {} · ↑↓ for more", at + 1, items.len()));
        }
        out
    }

    /// The help screen (`tui.InputArea._layout`).
    pub fn help(&self) -> Vec<String> {
        self.help_at(false, 0).lines
    }

    /// The help screen with the terminal's height and the model's state taken into account.
    pub fn help_at(&self, busy: bool, page: usize) -> HelpView {
        let key_w = SHORTCUTS.iter().map(|(key, _)| cw(key)).max().unwrap_or(0) + 1;
        let what_w = SHORTCUTS.iter().map(|(_, what)| cw(what)).max().unwrap_or(0) + 1;
        let denom = 2 + key_w + what_w;
        let cols = (1usize).max(3.min(self.width.saturating_sub(1) / denom));
        let rows = SHORTCUTS.len().div_ceil(cols);

        let mut lines: Vec<String> = Vec::with_capacity(rows);
        for r in 0..rows {
            let mut line = String::new();
            for c in 0..cols {
                let i = c * rows + r;
                if let Some((key, what)) = SHORTCUTS.get(i) {
                    line.push_str("  ");
                    line.push_str(&pad(key, key_w));
                    line.push_str(&pad(what, what_w));
                }
            }
            lines.push(line);
        }

        let available = (2i64).max(self.height as i64 - 5 - if busy { 2 } else { 0 }) as usize;
        let paged = lines.len() > available;
        let count = if paged { available - 1 } else { available };
        let pages = lines.len().div_ceil(count).max(1);
        let page = page.min(pages - 1);
        let shown: Vec<String> = lines.iter().skip(page * count).take(count).cloned().collect();
        let mut out = shown;
        if paged {
            out.push(format!(" {}/{} · ↑↓ more · esc close", page + 1, pages));
        }
        HelpView {
            lines: out,
            page,
            pages,
            paged,
        }
    }

    /// The stage between the activity line and the input while a slam plays (`meter.stage`).
    ///
    /// `frame` is the slam's clock in frames of a 30 fps clock. `origin` is `footer_origin`: the bar travels from
    /// there and back. The rows are: sparks, the label, the bar, sparks. Colour and the sparks themselves are not
    /// drawn here; every cell they would touch keeps its space.
    pub fn stage(&self, slam: &Slam, frame: f64, origin: (usize, usize), kind: BarKind) -> Vec<String> {
        let width = self.width;
        let mut rows = vec![vec![' '; width]; STAGE_ROWS];
        if width == 0 {
            return Vec::new();
        }
        let f = frame - TRAVEL as f64 - WAIT as f64;
        let n = 4usize.max(origin.1);
        let mut x = 10i64;
        let mut pct = slam.before * 100.0;
        let mut hit = false;
        if frame < TRAVEL as f64 {
            // Rising from the footer, its length unchanged.
            let u = ease(frame / TRAVEL as f64);
            x = py_round(origin.0 as f64 + (10.0 - origin.0 as f64) * u);
        } else if f < (END + HOLD) as f64 {
            // Waiting, then the slam itself, then the result held.
            hit = f >= HIT as f64;
            pct = slam.edge(f);
        } else {
            // Going back down.
            let u = ease((frame - TRAVEL as f64 - WAIT as f64 - END as f64 - HOLD as f64) / TRAVEL as f64);
            pct = slam.after * 100.0;
            x = py_round(10.0 + (origin.0 as f64 - 10.0) * u);
        }
        x = 0i64.max(x.min(width as i64 - n as i64 - 6));

        let label: String = if hit {
            // The result line, whole: what the scrollback prints once the stage closes.
            slam.line()
        } else {
            // Under way: a breathing diamond, the words shimmering (colour only).
            let secs = frame / FPS;
            let pulse = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * secs / PULSE).cos();
            let mark = ["◇", "◈", "◆"][2.min((pulse * 3.0) as usize)].to_string();
            format!(" {mark} {}", slam.doing())
        };
        for (i, ch) in label.chars().take(width).enumerate() {
            rows[1][i] = ch;
        }
        if x >= 8 {
            for (i, ch) in "context".chars().enumerate() {
                let col = (x - 8) as usize + i;
                if col < width {
                    rows[2][col] = ch;
                }
            }
        }
        for (i, ch) in bar_text(pct, n, kind).chars().enumerate() {
            let col = x as usize + i;
            if col < width {
                rows[2][col] = ch;
            }
        }
        let number = format!("{:>3}%", py_round(pct));
        for (i, ch) in number.chars().enumerate() {
            let col = (x as usize) + n + 1 + i;
            if col < width {
                rows[2][col] = ch;
            }
        }
        rows.into_iter().map(|row| row.into_iter().collect()).collect()
    }
}

/// Python's `round`: a half goes to the even neighbour, not away from zero.
fn py_round(value: f64) -> i64 {
    let floor = value.floor();
    let diff = value - floor;
    let rounded = if diff == 0.5 {
        if (floor as i64) % 2 == 0 {
            floor
        } else {
            floor + 1.0
        }
    } else {
        value.round()
    };
    rounded as i64
}

fn cw(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

fn add_piece(into: &mut String, text: &str) {
    if !into.is_empty() {
        into.push_str("   ");
    }
    into.push_str(text);
}

/// `tui.cells`: cut to `width` cells, ending with … when cut.
pub fn fit(text: &str, width: usize) -> String {
    if cw(text) <= width {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used: i64 = 0;
    for ch in text.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0) as i64;
        if used + w > width as i64 - 1 {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

/// `tui.tab_line`: the lists a picker moves between — the one in view, and as many of its neighbours as fit, with a
/// mark at an edge that hides more.
///
/// The band is one line: `‹`/`›` say there is a list that way, and each name is padded to its own width. Upstream
/// returns styled fragments; this port draws plain text, so the styles (`class:band` on the list in view) are the
/// caller's business.
pub fn tab_line(names: &[String], at: usize, width: usize) -> String {
    if names.is_empty() {
        return String::new();
    }
    let at = at.min(names.len() - 1);
    let room = width.saturating_sub(6).max(8);
    let cells: Vec<String> = names
        .iter()
        .map(|name| format!(" {} ", fit(name, room.saturating_sub(2))))
        .collect();
    let (mut lo, mut hi) = (at, at);
    let mut used = cw(&cells[at]);
    loop {
        // The list after this band first, then the one before it, each only while there is room for its cell and the
        // space that follows it: `used + width + 1 <= room` upstream, which is `used + width < room`.
        let more = [Some(hi + 1), lo.checked_sub(1)]
            .into_iter()
            .flatten()
            .find(|i| *i < cells.len() && used + cw(&cells[*i]) < room);
        let Some(next) = more else { break };
        used += cw(&cells[next]) + 1;
        lo = lo.min(next);
        hi = hi.max(next);
    }
    let mut out = format!(" {} ", if lo > 0 { "‹" } else { " " });
    for cell in &cells[lo..=hi] {
        out.push_str(cell);
        out.push(' ');
    }
    if hi + 1 < cells.len() {
        out.push('›');
    }
    out
}

/// `tui.cells`: pad to `width` cells.
pub fn pad(text: &str, width: usize) -> String {
    let mut out = text.to_string();
    out.push_str(&" ".repeat(width.saturating_sub(cw(text))));
    out
}

/// The characters `meter.bar` returns at `pct` across `n` cells. The fill only sets colour, so a line bar is `n`
/// `━`; a block bar splits its edge cell into eighths.
fn bar_text(pct: f64, n: usize, kind: BarKind) -> String {
    if kind != BarKind::Block {
        return "━".repeat(n);
    }
    let ke = (pct / 100.0 * n as f64).max(if pct > 0.25 { 1.0 / 8.0 } else { 0.0 });
    (0..n)
        .map(|k| {
            let e = py_round(((ke - k as f64).clamp(0.0, 1.0)) * 8.0);
            if (1..8).contains(&e) {
                PARTS[e as usize]
            } else {
                '█'
            }
        })
        .collect()
}

fn ease(u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_round_goes_to_the_even_neighbour() {
        assert_eq!(py_round(42.0), 42);
        assert_eq!(py_round(2.5), 2);
        assert_eq!(py_round(3.5), 4);
        assert_eq!(py_round(-2.5), -2);
        assert_eq!(py_round(0.4999999), 0);
    }

    #[test]
    fn fit_cuts_on_cells_and_marks_the_cut() {
        assert_eq!(fit("gpt-6.1-sol · high", 30), "gpt-6.1-sol · high");
        assert_eq!(fit("gpt-6.1-sol · high", 16), "gpt-6.1-sol · h…");
        // A wide character must not be split in half.
        assert_eq!(fit("中文abc", 4), "中…");
        assert_eq!(pad("中", 4), "中  ");
    }

    #[test]
    fn tab_line_bands_the_list_in_view_and_marks_what_it_hides() {
        let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect::<Vec<String>>();
        // Room for every list: no mark on either side, the one in view on its band.
        assert_eq!(
            tab_line(&names(&["Personal", "Work", "Other"]), 1, 80),
            "    Personal   Work   Other  "
        );
        // Too narrow for the neighbours: the mark says there is more to the right.
        assert_eq!(
            tab_line(&names(&["Personal", "Work", "Other"]), 0, 20),
            "    Personal  ›"
        );
        // The first list is out of view on the left, the last one in view.
        assert_eq!(
            tab_line(&names(&["Personal", "Work", "Other"]), 2, 20),
            " ‹  Work   Other  "
        );
        // A name longer than the band allows is cut with an ellipsis rather than pushing the mark off.
        let long = tab_line(&names(&["a very long connection name", "Work"]), 0, 20);
        assert!(long.starts_with("    a very lon"), "{long:?}");
        assert!(long.ends_with('›'), "{long:?}");
        assert!(cw(&long) <= 20, "the band fits the room the picker has: {long:?}");
        // One list, nothing to say, and an index past the end still draws that list.
        assert_eq!(tab_line(&names(&["Only"]), 0, 40), "    Only  ");
        assert_eq!(tab_line(&[], 0, 40), "");
        assert_eq!(
            tab_line(&names(&["A", "B"]), 9, 40),
            tab_line(&names(&["A", "B"]), 1, 40)
        );
    }

    #[test]
    fn bar_width_matches_meter_for_every_kind() {
        for (width, wide, line) in [
            (71, 0, 0),
            (72, 16, 12),
            (89, 16, 12),
            (90, 24, 16),
            (99, 24, 16),
            (100, 40, 24),
            (139, 40, 24),
            (140, 48, 32),
        ] {
            let layout = Layout::new(width, 24);
            assert_eq!(layout.bar_width(BarKind::Wide), wide, "wide at {width}");
            assert_eq!(layout.bar_width(BarKind::Line), line, "line at {width}");
            assert_eq!(layout.bar_width(BarKind::Block), line, "block at {width}");
        }
    }

    #[test]
    fn block_bars_end_in_eighths_of_a_cell() {
        assert_eq!(bar_text(100.0, 4, BarKind::Block), "████");
        assert_eq!(bar_text(18.75, 8, BarKind::Block), "█▌██████");
        // Any use at all shows a sliver; a bar with no use at all is drawn as track cells.
        assert_eq!(bar_text(0.1, 4, BarKind::Block), "████");
    }
}
