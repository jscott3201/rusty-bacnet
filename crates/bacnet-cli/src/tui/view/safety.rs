//! Write session dialogs: arming, the write form, the device management
//! password prompt, the preview with its confirmation tier, the result,
//! the ledger and the exit guard.

use bacnet_ops::label::object_label;
use bacnet_ops::target::AddressStyle;
use bacnet_tool::safety::desk::Sent;
use bacnet_tool::safety::text;
use bacnet_types::enums::EnableDisable;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Padding, Paragraph, Wrap};

use super::{Theme, centered};
use crate::tui::app::safety::pages::Dialog;
use crate::tui::app::safety::{Form, Modal};
use crate::tui::app::{App, Link};
use crate::tui::safety::audit::Secret;
use crate::tui::safety::ledger::{Entry, State};
use crate::tui::safety::manage::{Action, DccTime, MAX_PASSWORD, Request};
use crate::tui::safety::{Change, Effect, Gate, Occupancy, Outcome, Planned, Preview, Tier};

mod paged;

/// Draw `modal` over the screen.
pub(super) fn draw(frame: &mut Frame, area: Rect, app: &App, modal: &Modal, theme: &Theme) {
    let (title, lines) = match modal {
        Modal::Arm(form) => (" Arm a write session ".to_string(), arm(app, form, theme)),
        Modal::Write {
            at,
            device,
            object,
            relinquish,
            form,
        } => {
            let what = if *relinquish { "Relinquish" } else { "Write" };
            let at = at.styled(app.style);
            let title = format!(" {what}: device {device} ({at}) {} ", object_label(*object));
            (title, write_form(*relinquish, form, theme))
        }
        Modal::Waiting { what, .. } => (
            " Write session ".to_string(),
            vec![
                Line::raw(*what),
                Line::styled("Esc closes this view.", theme.dim()),
            ],
        ),
        Modal::Password { request, typed, .. } => (
            format!(" {}: device {} ", request.action.service(), request.device),
            password(request, typed, theme),
        ),
        Modal::Confirm {
            req,
            change,
            typed,
            error,
            ..
        } => {
            // The key guard runs from the first frame that shows it.
            app.drawing(Dialog::Confirm(*req));
            let tier = tier_name(&change.gate());
            let (title, lines) = banner(app, *req, tier, paged::text_width(area), theme);
            let (gate, why) = (change.gate(), change_why(change));
            let keys = keys(&gate, why, change.device(), typed, error.as_deref(), theme);
            // Every item it sends, paged under the banner, the keys pinned
            // (#3021, #3050).
            let parts = (title, lines, keys);
            return paged::confirmation(frame, area, app, (*req, change), parts, theme);
        }
        Modal::Result(outcomes) => (" Result ".to_string(), result(outcomes, theme)),
        // R asked: every change the light `y` sends, paged (#3021).
        Modal::Ledger {
            notice,
            confirm: true,
        } => return paged::light(frame, area, app, notice.as_deref(), theme),
        Modal::Ledger { notice, .. } => (
            format!(" Session ledger ({}) ", app.safety.ledger.len()),
            ledger(app, notice.as_deref(), theme),
        ),
        Modal::ExitGuard(error) => (
            " Changes still in effect ".to_string(),
            exit_guard(app, error.as_deref(), theme),
        ),
    };
    let width = area.width.saturating_sub(4).min(92);
    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let rows = super::dialog_rows(&paragraph, width);
    let height = u16::try_from(rows + 2).unwrap_or(u16::MAX).min(area.height);
    let box_area = centered(area, width, height);
    frame.render_widget(Clear, box_area);
    let block = Block::bordered()
        .title(Line::styled(title, theme.accent()))
        .border_style(theme.accent())
        .padding(Padding::horizontal(1));
    frame.render_widget(paragraph.block(block), box_area);
}

fn fields<'a>(form: &'a Form, theme: &Theme) -> Vec<Line<'a>> {
    let mut lines: Vec<Line> = form
        .fields
        .iter()
        .enumerate()
        .map(|(i, (label, text))| {
            if i == form.focus {
                Line::styled(format!("> {label:<9} {text}_"), theme.selected())
            } else {
                Line::raw(format!("  {label:<9} {text}"))
            }
        })
        .collect();
    if let Some(error) = &form.error {
        lines.push(Line::styled(error.clone(), theme.danger()));
    }
    lines
}

fn arm<'a>(app: &App, form: &'a Form, theme: &Theme) -> Vec<Line<'a>> {
    let site = app
        .connection
        .as_ref()
        .and_then(|c| c.saved.as_ref().map(|_| c.name.clone()))
        .unwrap_or_else(|| "(no profile)".into());
    let network = match &app.link {
        Link::Up { local } => format!("{} {local}", app.transport),
        _ => app.transport.to_string(),
    };
    let mut lines = vec![
        Line::raw(format!("Site: {site}   Network: {network}")),
        Line::raw("Writes go to live equipment. Each one is previewed first,"),
        Line::raw("kept in the ledger (u) for revert, and written to audit.jsonl."),
        Line::raw(""),
    ];
    lines.extend(fields(form, theme));
    lines.push(Line::styled(
        "Reason: optional ticket or note. Enter arms | Tab next | Esc cancel",
        theme.dim(),
    ));
    lines
}

fn write_form<'a>(relinquish: bool, form: &'a Form, theme: &Theme) -> Vec<Line<'a>> {
    let mut lines = fields(form, theme);
    let hint = if relinquish {
        "Writes NULL at the slot: the next priority (or Relinquish_Default) takes over."
    } else {
        "Value as the one-shot write takes it: 42, 72.5, true, active, \"text\", null."
    };
    lines.push(Line::styled(hint, theme.dim()));
    lines.push(Line::styled(
        "Priority 1-16 (blank: not commandable). Enter previews | Esc cancel",
        theme.dim(),
    ));
    lines
}

fn tier_name(gate: &Gate) -> &'static str {
    match gate {
        Gate::Allowed(Tier::T1) => "T1",
        Gate::Allowed(Tier::T2) => "T2",
        Gate::Allowed(Tier::T3) => "T3",
        Gate::Blocked(_) => "blocked",
    }
}

/// A value as a device (or an agent) gave it, for the dialog: control and
/// invisible format characters out, cut to 80 characters.
fn value_text(text: &str) -> String {
    let clean = super::sanitize(text);
    match clean.char_indices().nth(80) {
        Some((cut, _)) => format!("{}…", &clean[..cut]),
        None => clean,
    }
}

/// How a value that follows a label of so many columns shows on a line
/// `width` columns wide: cleaned, and cut so that the line never wraps and
/// no part of a value starts one (#3002).
fn on_a_line(width: u16) -> impl Fn(&str, usize) -> String {
    move |text, label| super::ellipsize(&value_text(text), usize::from(width).saturating_sub(label))
}

/// The line before two values that show alike in the dialog though they
/// differ (#2985): before them, so that a page cut short still shows it.
fn unshown(theme: &Theme) -> Line<'static> {
    Line::styled(format!("  ({})", text::DIFFERS_UNSHOWN), theme.warn())
}

/// One write, `width` columns wide: its target, whose slot it takes, then
/// each value on a line of its own (#3002).
fn item_lines(item: &Planned, width: u16, theme: &Theme) -> Vec<Line<'static>> {
    let shown = on_a_line(width);
    let mut lines = vec![Line::styled(item.label(), theme.accent())];
    if let Some(priority) = item.priority {
        let slot = match (item.occupancy, &item.before) {
            (Occupancy::Empty, _) => "empty",
            (Occupancy::Ours, Some(_)) => "our earlier write",
            (_, Some(_)) => "another commander's",
            (_, None) => "?",
        };
        lines.push(Line::raw(format!("  slot {priority}: {slot}")));
    }
    if text::item_differs_unshown(item, &shown) {
        lines.push(unshown(theme));
    }
    let now = match (&item.before, item.occupancy, item.priority) {
        (Some(before), ..) => before.text.as_str(),
        (None, Occupancy::Empty, Some(_)) => "NULL",
        (None, ..) => "?",
    };
    lines.extend(text::pair(text::WRITE, [now, &item.value.text], &shown).map(Line::raw));
    match &item.effect {
        Effect::Changes { from, to } => lines.extend(
            text::pair(text::PRESENT_VALUE, [from, to], &shown)
                .map(|line| Line::styled(line, theme.warn())),
        ),
        Effect::Unchanged {
            held_by: Some(slot),
        } => lines.push(Line::raw(format!(
            "  Present_Value will not change: priority {slot} is in control"
        ))),
        Effect::Unchanged { held_by: None } => {
            lines.push(Line::raw("  Present_Value will not change"))
        }
        // The tool's planner treats unread slots as no Priority_Array, so
        // it never makes Unknown.
        Effect::NotPresentValue | Effect::Unknown => {}
    }
    if let Some(oos) = item.out_of_service {
        lines.push(Line::styled(
            format!("  Out_Of_Service: {oos}"),
            theme.dim(),
        ));
    }
    for note in &item.notes {
        lines.push(Line::styled(format!("  ! {note}"), theme.warn()));
    }
    lines
}

/// The masked password prompt: one `*` a character, never the text.
fn password(request: &Request, typed: &Secret, theme: &Theme) -> Vec<Line<'static>> {
    vec![
        Line::raw(request.label()),
        Line::raw(""),
        Line::styled(
            format!("> Password  {}_", "*".repeat(typed.chars())),
            theme.selected(),
        ),
        Line::styled(
            format!(
                "Blank sends none. At most {MAX_PASSWORD} characters; never shown, stored or logged."
            ),
            theme.dim(),
        ),
        Line::styled(
            "Enter continues to the confirmation | Esc cancels and clears it",
            theme.dim(),
        ),
    ]
}

/// What a device management request will do, for its confirmation, and
/// the address it goes to, written as the link writes it.
fn request_lines(request: &Request, style: AddressStyle, theme: &Theme) -> Vec<Line<'static>> {
    let warning = match request.action {
        Action::Dcc { .. } => {
            "The device may stop answering or initiating BACnet traffic until enabled again."
        }
        Action::Reinit { .. } => "The device may restart or change its backup or restore state.",
    };
    let password = if request.password.is_some() {
        "given (hidden)"
    } else {
        "none"
    };
    let mut lines = vec![
        Line::styled(request.label(), theme.accent()),
        Line::raw(format!("  address: {}", request.at.styled(style))),
        Line::raw(format!("  password: {password}")),
        Line::styled(format!("  ! {warning}"), theme.warn()),
    ];
    if let Action::Dcc { state, time } = request.action {
        if state == EnableDisable::DISABLE {
            lines.push(Line::styled(
                "  ! disable is deprecated (Clause 16.1); current devices refuse it.",
                theme.warn(),
            ));
        }
        if time == DccTime::Forever && state != EnableDisable::ENABLE {
            lines.push(Line::styled(
                "  ! No time limit: it lasts until a dcc enable or a restart.",
                theme.warn(),
            ));
        }
    }
    lines.push(Line::styled(
        "  ! Not kept in the ledger: revert can't undo it.",
        theme.warn(),
    ));
    lines
}

/// A confirmation's title, and above it, for an attached agent's request
/// (#2185), who asks and the queue. Who asks holds a name the agent gave,
/// so it is cut to one row, `width` columns wide (#3002).
fn banner(
    app: &App,
    req: u64,
    tier: &str,
    width: u16,
    theme: &Theme,
) -> (String, Vec<Line<'static>>) {
    match app.safety.agents.banner(req) {
        Some((who, queue)) => (
            format!(" Agent request: confirm ({tier}) "),
            vec![
                Line::styled(super::ellipsize(&who, width.into()), theme.danger()),
                Line::styled(queue, theme.dim()),
                Line::raw(""),
            ],
        ),
        None => (format!(" Confirm ({tier}) "), Vec::new()),
    }
}

/// Why the change is above T1, as the planner (or, for an agent's
/// request, the MCP server) gave it (#2973).
fn change_why(change: &Change) -> Option<&'static str> {
    match change {
        Change::Write(preview) => preview.why,
        Change::Device(_) => Some("device management reaches the whole device"),
        Change::Revert(revert) => revert.group.tier.1,
    }
}

/// What a write sends, and where (the device and its address, the one
/// the change is bound to, #2560), as the tool says it for every front end
/// (#3050): the line above its items.
fn write_head(preview: &Preview, style: AddressStyle) -> Line<'static> {
    let requests = preview.requests(&preview.address.styled(style));
    let mut chars = requests.chars();
    let first: String = (chars.next().map(|c| c.to_uppercase().collect())).unwrap_or_default();
    Line::raw(format!("{first}{}:", chars.as_str()))
}

/// A confirmation's keys at its tier, and why it is above T1, after a
/// blank line: the typed instance at T3, and why the last try failed.
fn keys(
    gate: &Gate,
    why: Option<&str>,
    device: u32,
    typed: &str,
    error: Option<&str>,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut lines = vec![Line::raw("")];
    match gate {
        Gate::Allowed(Tier::T1) => lines.push(Line::styled(
            "T1: Enter sends it | Esc cancels",
            theme.accent(),
        )),
        Gate::Allowed(Tier::T2) => {
            if let Some(why) = why {
                lines.push(Line::styled(format!("T2: {why}."), theme.warn()));
            }
            lines.push(Line::styled(
                "T2: press y to send it | Esc cancels",
                theme.warn(),
            ));
        }
        Gate::Allowed(Tier::T3) => {
            let why = why.unwrap_or("it needs the device instance typed");
            lines.push(Line::styled(format!("T3: {why}."), theme.danger()));
            lines.push(Line::raw(format!(
                "Type the device instance ({device}) and Enter to send: {typed}_"
            )));
        }
        Gate::Blocked(why) => {
            lines.push(Line::styled(format!("BLOCKED: {why}"), theme.danger()));
            lines.push(Line::raw("Esc closes."));
        }
    }
    if let Some(error) = error {
        lines.push(Line::styled(error.to_string(), theme.danger()));
    }
    lines
}

fn result(outcomes: &[Sent], theme: &Theme) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for sent in outcomes {
        let style = match &sent.outcome {
            Outcome::Ack => theme.accent(),
            Outcome::Denied => theme.danger(),
            _ => theme.warn(),
        };
        lines.push(Line::raw(sent.label.clone()));
        lines.push(Line::styled(
            format!("  {}", sent.outcome.describe()),
            style,
        ));
        if let Some(why) = &sent.audit {
            let text = format!("  not recorded in the audit log: {why}");
            lines.push(Line::styled(text, theme.danger()));
        }
    }
    lines.push(Line::styled("Enter or Esc closes.", theme.dim()));
    lines
}

/// Who wrote `entry`, as ` [mcp: "name"]`, or nothing for the person here
/// (exactly, #2988): the file's text cut short and quoted
/// ([`Origin::mark`](bacnet_tool::safety::ledger::Origin::mark)), so a
/// principal never reads as a second mark.
fn written_by(entry: &Entry) -> String {
    entry
        .origin
        .mark()
        .map_or_else(String::new, |mark| format!(" [{mark}]"))
}

/// One entry of the ledger: its target, the value written and the one
/// that undoes it (each shown from its bytes when the ledger was loaded,
/// and cleaned and cut short here, #2985), and where it stands.
fn entry_line(app: &App, entry: &Entry, theme: &Theme) -> Line<'static> {
    let undo = entry.undo().map_or("?".into(), |u| value_text(&u.text));
    Line::from(vec![
        Span::raw(entry.label()),
        Span::raw(format!(
            ": {} (undo: {undo})",
            value_text(&entry.written.text)
        )),
        Span::styled(marks(app, entry), theme.warn()),
    ])
}

/// Where an entry stands and whose it is, after its label.
fn marks(app: &App, entry: &Entry) -> String {
    // Another writer's change (an MCP agent's, #2068), named with its
    // principal: the TUI reverts it in an armed session, and only that
    // writer's change (#2988).
    format!("{}{}", standing(app, entry), written_by(entry))
}

/// Where an entry stands: unanswered, from an earlier run.
fn standing(app: &App, entry: &Entry) -> String {
    let state = match entry.state {
        State::Applied => "",
        State::Sending => " [sending]",
        State::Unknown => " [no answer]",
    };
    let origin = match (entry.run == app.safety.run, entry.kept) {
        (true, _) => "",
        (false, true) => " [kept, earlier run]",
        (false, false) => " [earlier run]",
    };
    format!("{state}{origin}")
}

fn ledger(app: &App, notice: Option<&str>, theme: &Theme) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if let Some(notice) = notice {
        lines.extend(text_lines(notice, theme.warn()));
    }
    if let Some(refused) = &app.safety.refused {
        // The reason first, then the file on its own line, wrapped: a
        // long path never pushes the reason out of view.
        let why = format!("Ledger {}", super::sanitize(&refused.why));
        lines.push(Line::styled(why, theme.danger()));
        lines.push(Line::raw(format!(
            "File: {}",
            super::sanitize(&refused.path)
        )));
        lines.push(Line::raw(
            "It is left as it is: nothing is reverted from it and no write is recorded \
             until it is repaired or moved aside.",
        ));
    } else if app.safety.ledger.is_empty() {
        lines.push(Line::raw("No changes in effect."));
    }
    for entry in &app.safety.ledger {
        lines.push(entry_line(app, entry, theme));
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        "R revert all (relinquish our slots, restore old values) | Esc close",
        theme.dim(),
    ));
    lines
}

fn exit_guard(app: &App, error: Option<&str>, theme: &Theme) -> Vec<Line<'static>> {
    let mut lines = vec![Line::raw(format!(
        "{} change(s) made through this tool are still in effect:",
        app.safety.ledger.len()
    ))];
    if app.safety.pending.is_some() {
        lines.push(Line::styled(
            "A request is still out; its outcome is recorded either way.",
            theme.warn(),
        ));
    }
    for entry in &app.safety.ledger {
        lines.push(entry_line(app, entry, theme));
    }
    lines.push(Line::raw(""));
    if let Some(error) = error {
        lines.extend(text_lines(error, theme.danger()));
    }
    lines.push(Line::styled(
        "r revert all, then quit | k keep them, log it, quit | Esc cancel",
        theme.accent(),
    ));
    lines
}

/// A notice as lines, one per line of its text (a revert's left entries
/// each have one, #2988), each cleaned as a device's text is.
fn text_lines(text: &str, style: Style) -> impl Iterator<Item = Line<'static>> {
    text.split('\n')
        .map(move |line| Line::styled(super::sanitize(line), style))
}
