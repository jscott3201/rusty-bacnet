//! Write session dialogs: arming, the write form, the device management
//! password prompt, the preview with its confirmation tier, the result,
//! the ledger and the exit guard.

use bacnet_ops::label::object_label;
use bacnet_ops::target::AddressStyle;
use bacnet_tool::safety::{Stored, text};
use bacnet_types::enums::EnableDisable;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Padding, Paragraph, Wrap};

use super::{Theme, centered};
use crate::tui::app::safety::{Form, Modal};
use crate::tui::app::{App, Link};
use crate::tui::safety::audit::Secret;
use crate::tui::safety::ledger::{Entry, State};
use crate::tui::safety::manage::{Action, DccTime, MAX_PASSWORD, Request};
use crate::tui::safety::revert::Revert;
use crate::tui::safety::{Change, Effect, Gate, Occupancy, Outcome, Planned, Tier};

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
            app.drawing_confirm(*req);
            let tier = tier_name(&change.gate());
            let lines = confirm(change, app.style, typed, error.as_deref(), theme);
            // An attached agent's request (#2185): who asks, and the queue.
            match app.safety.agents.banner(*req) {
                Some((who, queue)) => {
                    let mut banner = vec![
                        Line::styled(who, theme.danger()),
                        Line::styled(queue, theme.dim()),
                        Line::raw(""),
                    ];
                    banner.extend(lines);
                    (format!(" Agent request: confirm ({tier}) "), banner)
                }
                None => (format!(" Confirm ({tier}) "), lines),
            }
        }
        Modal::Result(outcomes) => (" Result ".to_string(), result(outcomes, theme)),
        Modal::Ledger { notice, confirm } => (
            format!(" Session ledger ({}) ", app.safety.ledger.len()),
            ledger(app, notice.as_deref(), *confirm, theme),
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

/// The line under a change whose two values show alike in the dialog
/// though their bytes differ (#2985).
fn unshown(a: &Stored, b: &Stored, theme: &Theme) -> Option<Line<'static>> {
    text::differs_unshown(a, b, value_text)
        .then(|| Line::styled(format!("  ({})", text::DIFFERS_UNSHOWN), theme.warn()))
}

fn item_lines(item: &Planned, theme: &Theme) -> Vec<Line<'static>> {
    let mut lines = vec![Line::styled(item.label(), theme.accent())];
    let before = item.before.as_ref().map(|b| value_text(&b.text));
    let after = value_text(&item.value.text);
    if let Some(priority) = item.priority {
        let slot = match (item.occupancy, &before) {
            (Occupancy::Empty, _) => "empty".to_string(),
            (Occupancy::Ours, Some(text)) => format!("{text} (our earlier write)"),
            (_, Some(text)) => format!("{text} (another commander's)"),
            (_, None) => "?".into(),
        };
        lines.push(Line::raw(format!("  slot {priority}: {slot} -> {after}")));
    } else {
        lines.push(Line::raw(format!(
            "  value: {} -> {after}",
            before.as_deref().unwrap_or("?"),
        )));
    }
    lines.extend((item.before.as_ref()).and_then(|b| unshown(b, &item.value, theme)));
    match &item.effect {
        Effect::Changes { from, to } => lines.push(Line::styled(
            format!(
                "  Present_Value will change: {} -> {}",
                value_text(from),
                value_text(to)
            ),
            theme.warn(),
        )),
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

/// One device's entries in a revert-all (#2968): each one's value now and
/// the old one it puts back, whose they are, and how many devices are
/// still to confirm before anything is sent.
fn revert_lines(revert: &Revert, style: AddressStyle, theme: &Theme) -> Vec<Line<'static>> {
    let group = &revert.group;
    let at = group
        .address
        .as_ref()
        .map_or_else(|| "where it is found".into(), |at| at.styled(style));
    let mut lines = vec![Line::raw(format!(
        "Revert {} change(s) on device {} at {at}, newest first, each read first:",
        group.entries.len(),
        group.device
    ))];
    for entry in &group.entries {
        let undo = entry.undo();
        let to = undo.as_ref().map_or("?".into(), |u| value_text(&u.text));
        lines.push(Line::styled(entry.label(), theme.accent()));
        let by = written_by(entry);
        let now = value_text(&entry.written.text);
        lines.push(Line::raw(format!("  {now} -> {to}{by}")));
        lines.extend(undo.and_then(|undo| unshown(&entry.written, &undo, theme)));
    }
    if !revert.rest.is_empty() {
        lines.push(Line::styled(
            format!(
                "Nothing is sent until the {} other device(s) are confirmed too.",
                revert.rest.len()
            ),
            theme.dim(),
        ));
    }
    lines
}

/// The confirmation: what goes where (the device and its address, the one
/// the change is bound to, #2560), and the tier's keys.
fn confirm(
    change: &Change,
    style: AddressStyle,
    typed: &str,
    error: Option<&str>,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    // Why the change is above T1, as the planner (or, for an agent's
    // request, the MCP server) gave it (#2973).
    let (gate, why) = match change {
        Change::Write(preview) => {
            let at = preview.address.styled(style);
            lines.push(Line::raw(if preview.batch {
                format!(
                    "One WritePropertyMultiple of {} write(s) to device {} at {at}:",
                    preview.items.len(),
                    preview.device
                )
            } else {
                format!("One WriteProperty to device {} at {at}:", preview.device)
            }));
            for item in &preview.items {
                lines.extend(item_lines(item, theme));
            }
            (preview.gate.clone(), preview.why)
        }
        Change::Device(request) => {
            lines.extend(request_lines(request, style, theme));
            (
                request.gate(),
                Some("device management reaches the whole device"),
            )
        }
        Change::Revert(revert) => {
            lines.extend(revert_lines(revert, style, theme));
            (revert.gate(), revert.group.tier.1)
        }
    };
    let device = change.device();
    lines.push(Line::raw(""));
    match &gate {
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

fn result(outcomes: &[(String, Outcome)], theme: &Theme) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (label, outcome) in outcomes {
        let style = match outcome {
            Outcome::Ack => theme.accent(),
            Outcome::Denied => theme.danger(),
            _ => theme.warn(),
        };
        lines.push(Line::raw(label.clone()));
        lines.push(Line::styled(format!("  {}", outcome.describe()), style));
    }
    lines.push(Line::styled("Enter or Esc closes.", theme.dim()));
    lines
}

/// Who wrote `entry`, as ` [mcp: name]`, or nothing for the person here
/// (exactly: a TUI origin with a principal is named, #2988): the file's
/// text, cleaned and cut short like a device's (#2985).
fn written_by(entry: &Entry) -> String {
    let origin = &entry.origin;
    if origin.is_tui() {
        return String::new();
    }
    let front_end = value_text(origin.front_end.name());
    match &origin.principal {
        Some(principal) => format!(" [{front_end}: {}]", value_text(principal)),
        None => format!(" [{front_end}]"),
    }
}

/// One entry of the ledger: its target, the value written and the one
/// that undoes it (each shown from its bytes when the ledger was loaded,
/// and cleaned and cut short here, #2985), and where it stands.
fn entry_line(app: &App, entry: &Entry, theme: &Theme) -> Line<'static> {
    let undo = entry.undo().map_or("?".into(), |u| value_text(&u.text));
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
    // Another writer's change (an MCP agent's, #2068), named with its
    // principal: the TUI reverts it in an armed session, and only that
    // writer's change (#2988).
    let by = written_by(entry);
    Line::from(vec![
        Span::raw(entry.label()),
        Span::raw(format!(
            ": {} (undo: {undo})",
            value_text(&entry.written.text)
        )),
        Span::styled(format!("{state}{origin}{by}"), theme.warn()),
    ])
}

fn ledger(app: &App, notice: Option<&str>, confirm: bool, theme: &Theme) -> Vec<Line<'static>> {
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
    if confirm {
        lines.push(Line::styled(
            format!(
                "Revert {} change(s), newest first? y yes | Esc no",
                app.safety.ledger.len()
            ),
            theme.warn(),
        ));
    } else {
        lines.push(Line::styled(
            "R revert all (relinquish our slots, restore old values) | Esc close",
            theme.dim(),
        ));
    }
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
