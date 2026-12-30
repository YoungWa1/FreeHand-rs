//! Link click handling and link painting for the value interface (0.2.2).

use super::*;
use crate::link::{LinkSpan, LinkStyle};

impl App {
    /// The log window painted with the palette, with each renderer-made web link styled as a link (0.2.2).
    pub(super) fn painted_log(&self, lines: &[String], links: &[Vec<LinkSpan>]) -> Vec<String> {
        let Some(palette) = self.log_color else {
            return lines.to_vec();
        };
        let mut in_fence = false;
        lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let spans = links.get(index).map(Vec::as_slice).unwrap_or(&[]);
                painted_line_with_links(palette, line, spans, &mut in_fence, self.true_colour)
            })
            .collect()
    }

    /// The address of the link drawn on frame cell *row*, *col*, if the renderer made one (`tui.ScreenLog.link_at`).
    pub fn link_at(&self, row: usize, col: usize) -> Option<String> {
        if row >= self.log.height {
            return None;
        }
        let line = self.log.top.checked_add(row)?;
        self.log.link_at(line, col)
    }

    /// A click on a link: hand it to the desktop, else copy the address (`ui.Interactive.on_link`, 0.2.2).
    pub(super) fn follow_link(&mut self, url: &str) {
        if self.turn.open_url(url) {
            self.flash(format!("Opening {url}"));
        } else {
            self.turn.copy_text(url);
            self.flash(format!("No browser to open here: copied {url}"));
        }
    }
}

/// Paint a line whose cells may carry links (`ui.Md._links`): the link's words are underlined in the link colour
/// (`link` on a true-colour terminal, `link256` otherwise) and its address is \`dim\`, both overriding the line's
/// own role.
fn painted_line_with_links(
    palette: &[(&str, &str)],
    line: &str,
    spans: &[LinkSpan],
    in_fence: &mut bool,
    true_colour: bool,
) -> String {
    let role = match classify_line(line, in_fence) {
        LineRole::Rule => return crate::theme::paint(palette, "rule", line),
        LineRole::Code => return crate::theme::highlight(palette, line),
        LineRole::Role(role) => role,
    };
    if spans.is_empty() {
        return crate::theme::paint(palette, role, line);
    }
    let mut out = String::new();
    let mut current: Option<LinkStyle> = None;
    let mut chunk = String::new();
    let mut cell = 0usize;
    let flush = |out: &mut String, chunk: &mut String, style: Option<LinkStyle>| {
        if chunk.is_empty() {
            return;
        }
        let text = std::mem::take(chunk);
        match style {
            None => out.push_str(&crate::theme::paint(palette, role, &text)),
            Some(LinkStyle::Label) => out.push_str(&crate::theme::paint_styled(
                palette,
                crate::theme::link_role(true_colour),
                &text,
                true,
            )),
            Some(LinkStyle::Address) => out.push_str(&crate::theme::paint(palette, "dim", &text)),
        }
    };
    for ch in line.chars() {
        let style = spans
            .iter()
            .find(|span| span.start <= cell && cell < span.end)
            .map(|span| span.style);
        if style != current {
            flush(&mut out, &mut chunk, current);
            current = style;
        }
        chunk.push(ch);
        cell += crate::log::cell_width(ch);
    }
    flush(&mut out, &mut chunk, current);
    out
}
