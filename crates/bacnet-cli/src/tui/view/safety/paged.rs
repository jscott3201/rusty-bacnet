//! The revert dialogs, paged (#3021): a confirmation covers only what was
//! shown, so the ledger's light `y` and each device's group in a
//! revert-all list every entry they send, as many to a page as the
//! terminal holds. What the dialog is, the page line and the keys are
//! pinned above and below the page, so a long value never pushes them out
//! of view; the app takes the confirming key only once every page has
//! been drawn ([`Pages`](crate::tui::app::safety::pages::Pages)).

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Padding, Paragraph, Wrap};

use super::super::{Theme, centered};
use super::{marks, text_lines, unshown, value_text, written_by};
use crate::tui::app::App;
use crate::tui::app::safety::pages::{Dialog, Shown};
use crate::tui::safety::ledger::Entry;
use crate::tui::safety::revert::{Revert, tier};

/// The ledger's light `y`, with no armed session: every change it
/// reverts, newest first as they are sent, each with its target, the value
/// it wrote (which the target must still hold) and the value its revert
/// sends. The values are the formatter's text from their bytes, cleaned
/// and cut as every dialog's are, so a value a hand-edited file holds
/// shows as what goes out.
pub(super) fn light(frame: &mut Frame, area: Rect, app: &App, notice: Option<&str>, theme: &Theme) {
    let ledger = &app.safety.ledger;
    let mut head: Vec<Line<'static>> = notice
        .into_iter()
        .flat_map(|notice| text_lines(notice, theme.warn()))
        .collect();
    head.push(Line::raw(format!(
        "Revert {} change(s), newest first, each read first. Each sends:",
        ledger.len()
    )));
    let foot = vec![
        Line::raw(""),
        Line::styled("y reverts them all | Esc no", theme.warn()),
    ];
    let title = format!(" Session ledger ({}) ", ledger.len());
    draw(
        frame,
        area,
        app,
        (title, Dialog::Light(app.safety.light)),
        (head, foot),
        || newest_first(ledger),
        |at| light_entry(app, &ledger[at], theme),
        theme,
    );
}

fn light_entry(app: &App, entry: &Entry, theme: &Theme) -> Vec<Line<'static>> {
    let undo = entry.undo();
    let sends = undo.as_ref().map_or_else(
        || "nothing (its old value is unknown)".into(),
        |u| value_text(&u.text),
    );
    let wrote = value_text(&entry.written.text);
    let mut lines = vec![
        Line::from(vec![
            Span::styled(entry.label(), theme.accent()),
            Span::styled(marks(app, entry), theme.warn()),
        ]),
        Line::raw(format!("  wrote {wrote}; sends {sends}")),
    ];
    lines.extend(undo.and_then(|undo| unshown(&entry.written, &undo, theme)));
    lines
}

/// The positions of `entries`, newest first as revert sends them: by
/// sequence number, then by id.
fn newest_first(entries: &[Entry]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&at| std::cmp::Reverse((entries[at].seq, entries[at].id)));
    order
}

/// One device's group in a revert-all (#2968), confirmation `req`: each
/// entry's value now and the old one it puts back, whose it is, the ones
/// that set the group's tier first (then the rest, each newest first),
/// and how many devices are still to confirm. `head` is the agent's
/// banner, if any; `keys` the tier's.
pub(super) fn revert(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    (req, revert): (u64, &Revert),
    (title, mut head, keys): (String, Vec<Line<'static>>, Vec<Line<'static>>),
    theme: &Theme,
) {
    let group = &revert.group;
    let at = group
        .address
        .as_ref()
        .map_or_else(|| "where it is found".into(), |at| at.styled(app.style));
    head.push(Line::raw(format!(
        "Revert {} change(s) on device {} at {at}, each read first; those that set its tier come first:",
        group.entries.len(),
        group.device
    )));
    let mut foot = Vec::new();
    if !revert.rest.is_empty() {
        foot.push(Line::styled(
            format!(
                "Nothing is sent until the {} other device(s) are confirmed too.",
                revert.rest.len()
            ),
            theme.dim(),
        ));
    }
    foot.extend(keys);
    let strongest = |entry: &Entry| tier(entry).is_some_and(|(tier, _)| tier == group.tier.0);
    let order = || {
        let (first, rest): (Vec<usize>, Vec<usize>) =
            (0..group.entries.len()).partition(|&at| strongest(&group.entries[at]));
        first.into_iter().chain(rest).collect()
    };
    draw(
        frame,
        area,
        app,
        (title, Dialog::Confirm(req)),
        (head, foot),
        order,
        |at| group_entry(&group.entries[at], theme),
        theme,
    );
}

fn group_entry(entry: &Entry, theme: &Theme) -> Vec<Line<'static>> {
    let undo = entry.undo();
    let to = undo.as_ref().map_or("?".into(), |u| value_text(&u.text));
    let now = value_text(&entry.written.text);
    let by = written_by(entry);
    let mut lines = vec![
        Line::styled(entry.label(), theme.accent()),
        Line::raw(format!("  {now} -> {to}{by}")),
    ];
    lines.extend(undo.and_then(|undo| unshown(&entry.written, &undo, theme)));
    lines
}

/// What the page line says: where this page is, and while a page is
/// unseen that confirming waits for it (or, after a confirm too early,
/// how many have been shown).
fn page_line(shown: &Shown, theme: &Theme) -> Line<'static> {
    let (page, pages) = (shown.page + 1, shown.pages);
    let seen = shown.seen;
    if shown.early {
        let text =
            format!("Page {page} of {pages}: see every page first ({seen} of {pages} shown).");
        Line::styled(text, theme.danger())
    } else if shown.complete {
        Line::styled(
            format!("Page {page} of {pages}: every page shown. PgUp, PgDn."),
            theme.dim(),
        )
    } else {
        let text = format!("Page {page} of {pages}: PgDn for more; confirm after the last.");
        Line::styled(text, theme.warn())
    }
}

/// Draw a paged dialog: `head` and `foot` pinned, the page between them,
/// its entries in `order` (asked for a new dialog only), entry `at` drawn
/// as `entry(at)`. With one page it looks as an unpaged dialog does.
#[allow(clippy::too_many_arguments)]
fn draw(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    (title, dialog): (String, Dialog),
    (head, mut foot): (Vec<Line<'static>>, Vec<Line<'static>>),
    order: impl FnOnce() -> Vec<usize>,
    entry: impl Fn(usize) -> Vec<Line<'static>>,
    theme: &Theme,
) {
    let width = area.width.saturating_sub(4).min(92);
    // Inside the borders and the padding, as `dialog_rows` counts.
    let text = width.saturating_sub(4).max(1);
    let rows = |lines: &[Line<'static>]| {
        Paragraph::new(lines.to_vec())
            .wrap(Wrap { trim: false })
            .line_count(text)
    };
    let (head_rows, foot_rows) = (rows(&head), rows(&foot));
    // The borders, and a row for the page line.
    let room = usize::from(area.height)
        .saturating_sub(head_rows + foot_rows + 3)
        .max(1);
    let shown = (app.safety.pages).lay_out(dialog, (text, room), order, |at| rows(&entry(at)));
    let body: Vec<Line<'static>> = shown.entries.iter().flat_map(|&at| entry(at)).collect();
    if shown.pages > 1 {
        foot.insert(0, page_line(&shown, theme));
    }
    let (body_rows, foot_rows) = (rows(&body), rows(&foot));
    let height = u16::try_from(head_rows + body_rows + foot_rows + 2)
        .unwrap_or(u16::MAX)
        .min(area.height);
    let box_area = centered(area, width, height);
    frame.render_widget(Clear, box_area);
    let block = Block::bordered()
        .title(Line::styled(title, theme.accent()))
        .border_style(theme.accent())
        .padding(Padding::horizontal(1));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);
    // The keys first: whatever room is short, they stay in view.
    let clamp = |rows: usize, room: u16| u16::try_from(rows).unwrap_or(u16::MAX).min(room);
    let foot_height = clamp(foot_rows, inner.height);
    let head_height = clamp(head_rows, inner.height - foot_height);
    let [head_area, body_area, foot_area] = Layout::vertical([
        Constraint::Length(head_height),
        Constraint::Fill(1),
        Constraint::Length(foot_height),
    ])
    .areas(inner);
    for (lines, at) in [(head, head_area), (body, body_area), (foot, foot_area)] {
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), at);
    }
}
