//! The confirmation dialogs, paged (#3021, #3050): a confirmation covers
//! only what was shown, so a write (an attached agent's batch included),
//! a device management request, the ledger's light `y` and each device's
//! group in a revert-all list everything they send, as many entries to a
//! page as the terminal holds. What the dialog is, the page line and the
//! keys are pinned above and below the page, so a long value never pushes
//! them out of view; the app takes the confirming key only once every
//! page has been drawn ([`Pages`](crate::tui::app::safety::pages::Pages)).

use bacnet_tool::safety::text;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Padding, Paragraph, Wrap};

use super::super::{Theme, centered, drawn_width, ellipsize};
use super::{item_lines, request_lines, write_head};
use super::{on_a_line, standing, text_lines, unshown, written_by};
use crate::tui::app::App;
use crate::tui::app::safety::pages::{Dialog, Page, Seen};
use crate::tui::safety::Change;
use crate::tui::safety::ledger::Entry;
use crate::tui::safety::revert::{Revert, tier};

/// The confirmation dialog, request `req`, under `head` (the agent's
/// banner, if any) with the tier's `keys` below: a write's items in the
/// order the worker sends them, one entry each; a device management
/// request as one entry; a revert's group as [`revert`] draws it.
pub(super) fn confirmation(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    (req, change): (u64, &Change),
    (title, mut head, keys): (String, Vec<Line<'static>>, Vec<Line<'static>>),
    theme: &Theme,
) {
    let entries: Vec<Vec<Line<'static>>> = match change {
        Change::Revert(group) => {
            return revert(frame, area, app, (req, group), (title, head, keys), theme);
        }
        Change::Write(preview) => {
            head.push(write_head(preview, app.style));
            (preview.items.iter())
                .map(|item| item_lines(item, text_width(area), theme))
                .collect()
        }
        Change::Device(request) => vec![request_lines(request, app.style, theme)],
    };
    let dialog = (title, Dialog::Confirm(req));
    let order = || (0..entries.len()).collect();
    let entry = |at: usize| entries[at].clone();
    draw(frame, area, app, dialog, (head, keys), order, entry, theme);
}

/// The ledger's light `y`, with no armed session: every change it
/// reverts, newest first as they are sent, each with its target, the value
/// it wrote (which the target must still hold) and the value its revert
/// sends. The values are the formatter's text from their bytes, cleaned
/// and cut as every dialog's are, so a value a hand-edited file holds
/// shows as what goes out.
pub(super) fn light(frame: &mut Frame, area: Rect, app: &App, notice: Option<&str>, theme: &Theme) {
    let ledger = &app.safety.ledger;
    let dialog = Dialog::Light(app.safety.light);
    // The key guard runs from the first frame that shows it, as a
    // confirmation's does.
    app.drawing(dialog);
    let mut head = match notice {
        Some(notice) => notice_head(notice, text_width(area), theme),
        None => Vec::new(),
    };
    head.push(Line::raw(format!(
        "Revert {} change(s), newest first, each read first. Each sends `after`:",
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
        (title, dialog),
        (head, foot),
        || newest_first(ledger),
        |at| light_entry(app, &ledger[at], text_width(area), theme),
        theme,
    );
}

/// The most rows of a notice above the light `y`'s list (a revert's left
/// entries each have a line), so it never takes the list's room. The
/// notice only informs: what `y` sends is the list, and the ledger view
/// before `R` may have clipped the notice too.
const NOTICE_ROWS: usize = 3;

/// The notice's first lines, as many as fit in [`NOTICE_ROWS`] rows
/// `width` columns wide, then how many more there are.
fn notice_head(notice: &str, width: u16, theme: &Theme) -> Vec<Line<'static>> {
    let lines: Vec<Line<'static>> = text_lines(notice, theme.warn()).collect();
    let mut used = 0;
    let shown = lines
        .iter()
        .take_while(|line| {
            used += rows(std::slice::from_ref(line), width);
            used <= NOTICE_ROWS
        })
        .count();
    let more = lines.len() - shown;
    let mut head: Vec<Line<'static>> = lines.into_iter().take(shown).collect();
    if more > 0 {
        let text = format!("…and {more} more line(s).");
        head.push(Line::styled(text, theme.warn()));
    }
    head
}

fn light_entry(app: &App, entry: &Entry, width: u16, theme: &Theme) -> Vec<Line<'static>> {
    let unknown = "nothing is sent (its old value is unknown)";
    revert_lines(entry, &standing(app, entry), unknown, width, theme)
}

/// A change to revert, `width` columns wide: its target, where it is
/// `standing` and who wrote it, then the value it wrote and the one put
/// back (or that it is `unknown`), a labelled line each (#3002). The
/// writer's name is on the target's row when it fits there whole, else on
/// a row of its own after ` [`, cut to it: no part of a name starts a row.
fn revert_lines(
    entry: &Entry,
    standing: &str,
    unknown: &str,
    width: u16,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let shown = on_a_line(width);
    let undo = entry.undo();
    let (label, by) = (entry.label(), written_by(entry));
    let columns = usize::from(width);
    let fits = drawn_width(&format!("{label}{standing}{by}")) <= columns;
    let on_target = if fits { by.as_str() } else { "" };
    let mut lines = vec![Line::from(vec![
        Span::styled(label, theme.accent()),
        Span::styled(format!("{standing}{on_target}"), theme.warn()),
    ])];
    if !fits && !by.is_empty() {
        let by = ellipsize(&format!(" {by}"), columns);
        lines.push(Line::styled(by, theme.warn()));
    }
    let cut = |text: &str| shown(text, text::REVERT[0].len());
    if (undo.as_ref()).is_some_and(|undo| text::differs_unshown(&entry.written, undo, cut)) {
        lines.push(unshown(theme));
    }
    let after = undo.as_ref().map_or(unknown, |undo| undo.text.as_str());
    let values = [entry.written.text.as_str(), after];
    lines.extend(text::pair(text::REVERT, values, &shown).map(Line::raw));
    lines
}

/// The positions of `entries`, newest first as revert sends them
/// ([`Entry::revert_order`], the desk's own order).
fn newest_first(entries: &[Entry]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&at| entries[at].revert_order());
    order
}

/// One device's group in a revert-all (#2968), confirmation `req`: each
/// entry's value now and the old one it puts back, whose it is, the ones
/// that set the group's tier first (then the rest, each newest first),
/// and how many devices are still to confirm. `head` is the agent's
/// banner, if any; `keys` the tier's.
fn revert(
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
        |at| group_entry(&group.entries[at], text_width(area), theme),
        theme,
    );
}

fn group_entry(entry: &Entry, width: u16, theme: &Theme) -> Vec<Line<'static>> {
    revert_lines(entry, "", "?", width, theme)
}

/// What the page line says: where this page is; that it was cut short,
/// and which entry the screen is too small for; while a page is unseen,
/// what to press (or, after a confirm too early, how many have been
/// shown).
fn page_line(page: &Page, seen: &Seen, theme: &Theme) -> Line<'static> {
    let (at, pages) = (page.page + 1, page.pages);
    let place = |text: &str| match pages {
        1 => {
            let mut chars = text.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
        _ => format!("Page {at} of {pages}: {text}"),
    };
    // Every page already shown: a page cut short now (the terminal made
    // smaller since) hides nothing unseen, and the confirm takes.
    if seen.complete {
        Line::styled(place("every page shown. PgUp, PgDn."), theme.dim())
    } else if !seen.whole {
        let what = match page.entries.len() {
            1 => format!("entry {}", page.first + 1),
            n => format!("entries {} to {}", page.first + 1, page.first + n),
        };
        let text = format!("the screen is too small to show {what}; enlarge it.");
        Line::styled(place(&text), theme.danger())
    } else if seen.early {
        let text = format!("see every page first ({} of {pages} shown).", seen.pages);
        Line::styled(place(&text), theme.danger())
    } else if at < pages {
        Line::styled(
            place("PgDn for more; confirm after the last."),
            theme.warn(),
        )
    } else {
        // The last page, with one before it not yet shown (a resize
        // moved the pages past it).
        let text = "PgUp to the pages not yet shown; confirm after.";
        Line::styled(place(text), theme.warn())
    }
}

/// Draw a paged dialog: `head` and `foot` pinned, the page between them,
/// its entries in `order` (asked for a new dialog only), entry `at` drawn
/// as `entry(at)`. With one page that fits, it looks as an unpaged dialog
/// does. The page counts as seen only when it, and every pinned line,
/// went on screen whole at the width drawn.
#[allow(clippy::too_many_arguments)]
fn draw(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    (title, dialog): (String, Dialog),
    (head, foot): (Vec<Line<'static>>, Vec<Line<'static>>),
    order: impl FnOnce() -> Vec<usize>,
    entry: impl Fn(usize) -> Vec<Line<'static>>,
    theme: &Theme,
) {
    let width = area.width.saturating_sub(4).min(92);
    let text = text_width(area);
    let (head_rows, foot_rows) = (rows(&head, text), rows(&foot, text));
    // The borders, and a row for the page line.
    let room = usize::from(area.height).saturating_sub(head_rows + foot_rows + 3);
    let page = (app.safety.pages).lay_out(dialog, (text, room), order, |at| rows(&entry(at), text));
    let body: Vec<Line<'static>> = page.entries.iter().flat_map(|&at| entry(at)).collect();
    let body_rows = rows(&body, text);
    // A page line when there are pages, or when this one can't fit.
    let line_rows = usize::from(page.pages > 1 || body_rows > room);
    let height = u16::try_from(head_rows + body_rows + line_rows + foot_rows + 2)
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
    // The keys first, then the page line, then the head: whatever room is
    // short, the keys stay in view.
    let clamp = |rows: usize, room: u16| u16::try_from(rows).unwrap_or(u16::MAX).min(room);
    let foot_height = clamp(foot_rows, inner.height);
    let line_height = clamp(line_rows, inner.height - foot_height);
    let head_height = clamp(head_rows, inner.height - foot_height - line_height);
    let [head_area, body_area, line_area, foot_area] = Layout::vertical([
        Constraint::Length(head_height),
        Constraint::Fill(1),
        Constraint::Length(line_height),
        Constraint::Length(foot_height),
    ])
    .areas(inner);
    // Measured again in the areas given, at the width they have.
    let fits = |lines: &[Line<'static>], at: Rect| {
        at.width > 0 && usize::from(at.height) >= rows(lines, at.width)
    };
    let whole = fits(&head, head_area)
        && fits(&body, body_area)
        && fits(&foot, foot_area)
        && usize::from(line_area.height) == line_rows;
    let seen = app.safety.pages.drawn(whole);
    for (lines, at) in [(head, head_area), (body, body_area), (foot, foot_area)] {
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), at);
    }
    // One row, cut rather than wrapped, so its words never move the page.
    if line_rows > 0 {
        let line = page_line(&page, &seen, theme);
        frame.render_widget(Paragraph::new(line), line_area);
    }
}

/// The columns for text in a dialog drawn over `area`: inside its borders
/// and padding, as `dialog_rows` counts.
pub(super) fn text_width(area: Rect) -> u16 {
    area.width
        .saturating_sub(4)
        .min(92)
        .saturating_sub(4)
        .max(1)
}

/// The rows `lines` take, wrapped at words, `width` columns wide.
fn rows(lines: &[Line<'static>], width: u16) -> usize {
    Paragraph::new(lines.to_vec())
        .wrap(Wrap { trim: false })
        .line_count(width)
}

#[cfg(test)]
#[path = "wrap_tests.rs"]
mod wrap_tests;

#[cfg(test)]
mod tests {
    use bacnet_tool::safety::Stored;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::tui::safety::ledger::State;

    /// The person's change `id`: a Description written to a line-long text
    /// over another, so each entry takes three rows.
    fn long(id: u8) -> Entry {
        let value = |fill: &str| Stored {
            bytes: vec![id, fill.as_bytes()[0]],
            text: format!("\"{}\"", fill.repeat(80)),
        };
        Entry {
            id: id.into(),
            run: "this-run".into(),
            at: "2026-12-07T12:00:00.000Z".into(),
            device: 100,
            address: Some("10.0.0.100:47808".parse().unwrap()),
            object_type: 1,
            instance: id.into(),
            property: 28,
            index: None,
            priority: None,
            commandable: false,
            before: Some(value("o")),
            written: value("w"),
            state: State::Applied,
            kept: false,
            seq: id.into(),
            origin: Default::default(),
        }
    }

    /// The light dialog over `app`, in a `width` x `height` area.
    fn drawn(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let theme = Theme { color: false };
        (terminal.draw(|frame| light(frame, frame.area(), app, None, &theme))).unwrap();
        terminal.backend().to_string()
    }

    /// Eight rows: two for entries that take three. Neither page goes on
    /// screen whole, so neither counts as seen, and the page line names
    /// the entry the screen is too small for; enlarged, both fit and the
    /// dialog may confirm, and made small again it says every page was
    /// shown. 80x8 is below the TUI's 80x24 floor, where no dialog is
    /// drawn: at 80x24 no entry is taller than the rows left (the notice
    /// is held to three rows), so this guard is drawn here directly.
    #[test]
    fn an_entry_taller_than_the_room_is_never_seen() {
        let mut app = crate::tui::tests::connected_app();
        app.safety.run = "this-run".into();
        app.safety.ledger = vec![long(1), long(2)];
        let dialog = Dialog::Light(app.safety.light);
        for entry in 1..=2 {
            let shown = drawn(&app, 80, 8);
            let said = format!("Page {entry} of 2: the screen is too small to show entry {entry}");
            assert!(shown.contains(&said), "{said:?} in\n{shown}");
            assert!(shown.contains("y reverts them all"), "{shown}");
            app.safety.pages.turn(true);
        }
        assert!(!app.safety.pages.confirmable(dialog));
        let shown = drawn(&app, 80, 24);
        assert!(!shown.contains("Page "), "one page, whole:\n{shown}");
        assert!(app.safety.pages.confirmable(dialog));
        let shown = drawn(&app, 80, 8);
        assert!(shown.contains("every page shown"), "{shown}");
        assert!(!shown.contains("too small"), "{shown}");
        assert!(app.safety.pages.confirmable(dialog));
    }

    /// The tallest write the planner makes, a string over another
    /// commander's in the slot in control, both cut before they differ,
    /// under an agent's banner at T3: on the smallest screen the note that
    /// they differ comes before the values (#3002), and the page goes on
    /// screen whole, so the write can be confirmed.
    #[test]
    fn the_tallest_write_fits_the_smallest_screen() {
        use bacnet_types::enums::{ObjectType, PropertyIdentifier};
        use bacnet_types::primitives::ObjectIdentifier;

        use crate::tui::safety::{Effect, Gate, Occupancy, Planned, Preview, Tier, WriteSpec};
        let value = |last: u8| Stored {
            bytes: vec![last],
            text: format!("\"{}{}\"", "w".repeat(99), char::from(last)),
        };
        let address: bacnet_ops::DeviceAddress = "10.0.0.100:47808".parse().unwrap();
        let why = "this commands a life-safety, critical or reserved priority";
        let gate = Gate::Allowed(Tier::T3);
        let item = Planned {
            spec: WriteSpec {
                address: address.clone(),
                device: 100,
                object: ObjectIdentifier::new(ObjectType::CHARACTERSTRING_VALUE, 1).unwrap(),
                property: PropertyIdentifier::PRESENT_VALUE,
                index: None,
                value: None,
                priority: Some(1),
            },
            priority: Some(1),
            value: value(b'b'),
            commandable: true,
            before: Some(value(b'a')),
            occupancy: Occupancy::Other,
            effect: Effect::Changes {
                from: value(b'a').text,
                to: value(b'b').text,
            },
            out_of_service: Some(false),
            notes: vec![
                "the slot holds another commander's value; the write replaces it and they are \
                 not told"
                    .into(),
            ],
            gate: gate.clone(),
            why: Some(why),
            person_only: None,
        };
        let change = Change::Write(Box::new(Preview {
            address,
            device: 100,
            items: vec![item],
            batch: false,
            reverts: false,
            gate: gate.clone(),
            why: Some(why),
        }));
        let app = crate::tui::tests::connected_app();
        let theme = Theme { color: false };
        // As `banner` gives an agent's: who asks, the queue over two rows,
        // and a blank line.
        let banner = vec![
            Line::raw("AGENT REQUEST from agent 1 (its client says \"agent\")"),
            Line::raw("q".repeat(80)),
            Line::raw(""),
        ];
        let keys = super::super::keys(&gate, Some(why), 100, "100", None, &theme);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let draw = |frame: &mut Frame| {
            let parts = (" Confirm (T3) ".into(), banner, keys);
            confirmation(frame, frame.area(), &app, (1, &change), parts, &theme);
        };
        terminal.draw(draw).unwrap();
        let shown = terminal.backend().to_string();
        let note = shown.find(text::DIFFERS_UNSHOWN).expect("the note");
        assert!(note < shown.find("now:    \"www").unwrap(), "{shown}");
        assert!(shown.contains("they are not told"), "{shown}");
        assert!(!shown.contains("too small"), "{shown}");
        assert!(
            app.safety.pages.confirmable(Dialog::Confirm(1)),
            "whole on screen:\n{shown}"
        );
    }
}
