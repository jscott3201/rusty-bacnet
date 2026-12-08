//! Profile editor and resolved connection preview at the supported terminal sizes.

use super::{Theme, centered};
use crate::tui::app::connection::{Connection, Screen};
use crate::tui::profile::{Profile, Transport, Writes};
use ratatui::{
    Frame,
    layout::Rect,
    text::Line,
    widgets::{Block, Clear, Padding, Paragraph, Wrap},
};
use std::ops::Range;

/// `live`: a session is connecting or up, so the dialog offers disconnect.
pub(super) fn draw(
    frame: &mut Frame,
    area: Rect,
    connection: &Connection,
    live: bool,
    theme: &Theme,
) {
    let width = area.width.saturating_sub(4).min(96);
    // A scrolling editor leaves the status bar's row in view.
    let tallest = area.height.saturating_sub(1);
    let (lines, hidden) = match connection.screen {
        Screen::List => (status(list(connection, theme), connection, theme), None),
        Screen::Edit => editor(connection, theme).window(connection, theme, width, tallest),
        Screen::Preview => (
            status(preview(connection, live, theme), connection, theme),
            None,
        ),
    };
    // Grow past the usual 22 rows when a taller terminal has the room,
    // counting the rows as the paragraph wraps its lines, at words.
    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let rows = super::dialog_rows(&paragraph, width);
    let height = u16::try_from(rows + 2).unwrap_or(u16::MAX).max(22);
    let box_area = centered(area, width, height);
    frame.render_widget(Clear, box_area);
    let mut block = Block::bordered()
        .title(Line::styled(" Connection profiles ", theme.accent()))
        .title_bottom(Line::styled(
            if connection.screen == Screen::Edit {
                " Esc discard / back | READ-ONLY "
            } else {
                " Esc close | READ-ONLY "
            },
            theme.dim(),
        ))
        .border_style(theme.accent())
        .padding(Padding::horizontal(1));
    // A scrolled editor counts the fields out of view on its borders.
    if let Some((above, below)) = hidden {
        if above > 0 {
            let more = Line::styled(format!(" ↑ {above} more "), theme.warn());
            block = block.title_top(more.right_aligned());
        }
        if below > 0 {
            let more = Line::styled(format!(" ↓ {below} more "), theme.warn());
            block = block.title_bottom(more.right_aligned());
        }
    }
    frame.render_widget(paragraph.block(block), box_area);
}

/// `lines`, then the pending note, the notice and the error.
fn status<'a>(mut lines: Vec<Line<'a>>, connection: &Connection, theme: &Theme) -> Vec<Line<'a>> {
    if connection.pending {
        lines.push(Line::styled("Working…", theme.warn()));
    }
    if let Some(notice) = &connection.notice {
        lines.push(Line::styled(notice.clone(), theme.accent()));
    }
    if let Some(error) = &connection.error {
        lines.push(Line::styled(error.clone(), theme.danger()));
    }
    lines
}

/// The editor's rows before the window onto them is chosen.
struct Editor<'a> {
    /// What the editor does; always shown.
    title: Line<'a>,
    /// A row per field, and a field's warning row under it.
    fields: Vec<Line<'a>>,
    /// The row of `fields` each field starts on.
    starts: Vec<usize>,
    /// The rows of `fields` the focused field takes.
    focused: Range<usize>,
    /// The keys and the help; always shown.
    tail: Vec<Line<'a>>,
}

impl<'a> Editor<'a> {
    /// The rows to draw in a dialog `width` wide on a terminal `height`
    /// tall, and how many fields are out of view above and below when they
    /// don't all fit (#2903). The title, the keys and help, the pending note,
    /// the notice and the error always show; the fields scroll, keeping the
    /// focused one in view. Each line counts the rows it wraps to. Without
    /// a focus change the window stays put, since it depends on the focus
    /// alone.
    fn window(
        self,
        connection: &Connection,
        theme: &Theme,
        width: u16,
        height: u16,
    ) -> (Vec<Line<'a>>, Option<(usize, usize)>) {
        let tail = status(self.tail, connection, theme);
        let text_width = width.saturating_sub(4).max(1);
        let rows = |lines: Vec<Line<'_>>| {
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .line_count(text_width)
        };
        let fixed = rows(vec![self.title.clone()]) + rows(tail.clone());
        let room = usize::from(height)
            .saturating_sub(2)
            .saturating_sub(fixed)
            .max(1);
        let heights: Vec<usize> = self
            .fields
            .iter()
            .map(|line| rows(vec![line.clone()]))
            .collect();
        let span = |lines: Range<usize>| heights[lines].iter().sum::<usize>();
        let total = self.fields.len();
        let (offset, shown) = if span(0..total) <= room {
            (0, total)
        } else {
            // From as far up as the focused field still ends in view, never
            // below its start; then as far down as still fits.
            let mut offset = self.focused.start;
            while offset > 0 && span(offset - 1..self.focused.end) <= room {
                offset -= 1;
            }
            let mut end = self.focused.end;
            while end < total && span(offset..end + 1) <= room {
                end += 1;
            }
            (offset, end - offset)
        };
        let hidden = (shown < total).then(|| {
            let above = self.starts.iter().filter(|row| **row < offset).count();
            let below = self
                .starts
                .iter()
                .filter(|row| **row >= offset + shown)
                .count();
            (above, below)
        });
        let mut lines = vec![self.title];
        lines.extend(self.fields.into_iter().skip(offset).take(shown));
        lines.extend(tail);
        (lines, hidden)
    }
}

fn list<'a>(connection: &'a Connection, theme: &Theme) -> Vec<Line<'a>> {
    let mut lines = vec![
        Line::raw("Choose a profile to review before connecting."),
        Line::raw(""),
    ];
    if connection.names.is_empty() {
        lines.push(Line::raw(
            "No profiles. Press n for a B/IP profile or s for BACnet/SC.",
        ));
    }
    let offset = connection.selected.saturating_sub(8);
    for (i, name) in connection.names.iter().enumerate().skip(offset).take(9) {
        let selected = i == connection.selected;
        lines.push(Line::styled(
            format!("{} {name}", if selected { ">" } else { " " }),
            if selected {
                theme.selected()
            } else {
                theme.dim()
            },
        ));
    }
    lines.push(Line::raw(""));
    lines.push(Line::raw(
        "Enter preview | Up/Down choose | n/s/m new B/IP, SC, MS/TP | r reload",
    ));
    lines.push(Line::styled(
        format!("Config: {}", connection.root),
        theme.dim(),
    ));
    lines
}

/// The last `count` characters of `text`.
fn tail(text: &str, count: usize) -> String {
    let skip = text.chars().count().saturating_sub(count);
    text.chars().skip(skip).collect()
}

fn editor<'a>(connection: &'a Connection, theme: &Theme) -> Editor<'a> {
    use crate::tui::app::connection::NAME_CHECK_FIELD;
    let kind = match connection.transport {
        Transport::Bip => "B/IP",
        Transport::Sc => "BACnet/SC",
        Transport::Mstp => "MS/TP",
    };
    let title = Line::raw(format!(
        "{} {kind} profile; Enter saves it without connecting.",
        if connection.creating {
            "Create a"
        } else {
            "Edit the"
        }
    ));
    let (mut fields, mut starts, mut focused) = (Vec::new(), Vec::new(), 0..0);
    for (i, label) in connection.labels().iter().enumerate() {
        let focus = i == connection.focus;
        let field = &connection.fields[i];
        let locked = connection.identity_locked(i);
        let text = format!(
            "{} {label:<13} {}{}",
            if focus { ">" } else { " " },
            tail(field, 42),
            match (locked, focus) {
                (true, _) => " (read-only)",
                (false, true) => "_",
                (false, false) => "",
            }
        );
        starts.push(fields.len());
        let start = fields.len();
        fields.push(Line::styled(
            text,
            if focus { theme.selected() } else { theme.dim() },
        ));
        // Off, the name check leaves the hub to its pins or the CA (#2903).
        if connection.transport == Transport::Sc && i == NAME_CHECK_FIELD && field == "off" {
            fields.push(Line::styled(
                "  ! Off: the hub is then trusted by its key pins, or by the CA alone.",
                theme.warn(),
            ));
        }
        if focus {
            focused = start..fields.len();
        }
    }
    let mut lines = Vec::new();
    match &connection.pin_file {
        // The path of a hub certificate file, typed on the help's row.
        Some(path) => {
            lines.push(Line::raw(
                "Enter adds the pin of this file's certificate | Esc back to fields",
            ));
            lines.push(Line::styled(
                format!("Hub certificate file: {}_", tail(path, 48)),
                theme.selected(),
            ));
        }
        None => lines.push(Line::raw(
            "Tab/Shift-Tab fields | Backspace erase | Enter save",
        )),
    }
    let editor = |tail| Editor {
        title,
        fields,
        starts,
        focused,
        tail,
    };
    match connection.transport {
        Transport::Bip => {
            lines.push(Line::raw(
                "Blank BBMD = Normal; otherwise Foreign Device (IP[:port]).",
            ));
            lines.push(Line::raw(
                "Blank renewal = half TTL; interface 0.0.0.0 = all interfaces.",
            ));
            lines.push(Line::raw(
                "Group: a multicast group (B/IP-M) on an explicit interface.",
            ));
        }
        // One line, for the focused field (#2903), unless a certificate
        // file's path is asked for on it.
        Transport::Sc => {
            if connection.pin_file.is_none() {
                lines.push(Line::raw(sc_help(connection)));
            }
            return editor(lines);
        }
        Transport::Mstp => {
            lines.push(Line::raw(
                "Port as bacnet mstp-ports lists it. MAC: unused on the trunk.",
            ));
            lines.push(Line::raw(
                "Connecting asks you to confirm joining the token ring (y).",
            ));
        }
    }
    lines.push(Line::raw(
        "Writes: never or session (W arms). Dangerous: allows priority 6.",
    ));
    editor(lines)
}

/// The SC editor's help for the focused field, in one row at 80 columns.
fn sc_help(connection: &Connection) -> &'static str {
    use crate::tui::app::connection::{
        AUTHENTICATION_FIELD, CHAIN_LIMIT_FIELD, KEY_EXCHANGE_FIELD, KEY_PINS_FIELD,
        NAME_CHECK_FIELD, UUID_FIELD, VMAC_FIELD,
    };
    match connection.focus {
        0 => "Name: the profile's name, as tui --profile takes it.",
        1 | 2 => "Hub URLs are wss://. A failover hub needs Reconnect on.",
        3..=5 => "Files are PEM paths; only the paths are saved.",
        VMAC_FIELD | UUID_FIELD => {
            if connection.identity_locked(UUID_FIELD) {
                "VMAC / UUID are kept for good; to change them, edit the profile file."
            } else {
                "Blank VMAC / UUID: generated once on save, then kept."
            }
        }
        8..=10 => "Milliseconds: APDU timeout, request pacing, hub dial and handshake.",
        11 => "Reconnect on/off: redial a lost hub; a failover hub needs it on.",
        KEY_EXCHANGE_FIELD => "TLS groups: prefer-hybrid, classical-only or hybrid-required.",
        CHAIN_LIMIT_FIELD => "Certificates the hub may present, its own included: 1 to 16.",
        AUTHENTICATION_FIELD => {
            "any-supported, or ml-dsa-required: ML-DSA files and hybrid-required."
        }
        NAME_CHECK_FIELD => "required, or off: a hub certificate need not name the URL host then.",
        KEY_PINS_FIELD => "Pins: spki-sha256: and 64 hex each, up to 8. Ctrl-F: a cert file's pin.",
        _ => "Writes: never or session (W arms). Dangerous: allows priority 6.",
    }
}

fn sc_lines(profile: &Profile, lines: &mut Vec<Line<'_>>) {
    let Some(s) = &profile.sc else { return };
    lines.push(Line::raw(format!("Hub: {}", s.hub_url)));
    if let Some(failover) = &s.failover_hub_url {
        lines.push(Line::raw(format!("Failover hub: {failover}")));
    }
    lines.push(Line::raw(if !s.reconnect {
        "Reconnect: off (a lost hub stays down)".into()
    } else if s.reconnect_max_retries.0 == Some(0) {
        "Reconnect: on, no recovery after a loss (reconnect_max_retries = 0)".into()
    } else {
        format!(
            "Reconnect: on, {} ms doubling to {} ms, {}",
            s.reconnect_initial_delay_ms, s.reconnect_max_delay_ms, s.reconnect_max_retries,
        )
    }));
    lines.push(Line::raw(format!("CA file:   {}", s.ca.display())));
    lines.push(Line::raw(format!("Cert file: {}", s.cert.display())));
    lines.push(Line::raw(format!("Key file:  {}", s.key.display())));
    let unset = || "generated on connect".to_owned();
    lines.push(Line::raw(format!(
        "VMAC: {}   Device UUID: {}",
        s.vmac.map_or_else(unset, |v| v.to_string()),
        s.device_uuid.map_or_else(unset, |v| v.to_string()),
    )));
    lines.push(Line::raw(format!(
        "APDU timeout: {} ms   Pacing: {} ms   Connect timeout: {} ms",
        s.timeout_ms, s.min_interval_ms, s.connect_timeout_ms
    )));
    // The policy, with its marker when it is not the default.
    let policy = match bacnet_ops::sc_report::policy_note(s.key_exchange.0) {
        Some(note) => format!("{} [!] {note}", s.key_exchange),
        None => s.key_exchange.to_string(),
    };
    // The authentication policy (#2872), marked the same way. Two defaults
    // share a row: at 80x24 the preview has none to spare.
    match bacnet_ops::sc_report::authentication_note(s.authentication.0) {
        Some(note) => {
            lines.push(Line::raw(format!("Key exchange: {policy}")));
            lines.push(Line::raw(format!(
                "Authentication: {} [!] {note}",
                s.authentication
            )));
        }
        None => lines.push(Line::raw(format!(
            "Key exchange: {policy}   Authentication: {}",
            s.authentication
        ))),
    }
    // The most certificates the hub may present (#2889).
    let limit = s.peer_chain_limit.0.get();
    let plural = if limit == 1 { "" } else { "s" };
    lines.push(Line::raw(format!(
        "Peer chain limit: {limit} certificate{plural}"
    )));
    // How the hub dials check the hub (#2855); the preview's warnings say
    // what turning the name check off allows.
    let pins = match s.hub_key_pins.0.len() {
        0 => "none".to_owned(),
        n => n.to_string(),
    };
    lines.push(Line::raw(format!(
        "Hub name check: {}   Hub key pins: {pins}",
        s.hub_name_check.0
    )));
}

fn mstp_lines(profile: &Profile, lines: &mut Vec<Line<'_>>) {
    let Some(m) = &profile.mstp else { return };
    lines.push(Line::raw(format!(
        "Port: {}   Station (MAC): {}   Baud: {}",
        m.port, m.mac, m.baud
    )));
    lines.push(Line::raw(format!(
        "Max master: {}   Info frames: {}",
        m.max_master, m.max_info_frames
    )));
    lines.push(Line::raw(format!(
        "APDU timeout: {} ms   Pacing: {} ms",
        m.timeout_ms, m.min_interval_ms
    )));
}

fn bip_lines<'a>(profile: &Profile, lines: &mut Vec<Line<'a>>, theme: &Theme) {
    let Some(b) = &profile.bip else { return };
    lines.push(Line::raw(format!(
        "Mode: {}",
        if b.bbmd.is_some() {
            "Foreign Device"
        } else if b.multicast.is_some() {
            "Normal, multicast (B/IP-M)"
        } else {
            "Normal"
        }
    )));
    match b.multicast {
        // A member broadcasts to its group, not the subnet (Annex J.8).
        Some(group) => lines.push(Line::raw(format!(
            "Bind: {}:{}   Group: {}:{}   TTL: {}",
            b.interface,
            b.port,
            group,
            b.multicast_port.unwrap_or(b.port),
            b.multicast_ttl
        ))),
        None => lines.push(Line::raw(format!(
            "Bind: {}:{}   Broadcast: {}",
            b.interface, b.port, b.broadcast
        ))),
    }
    lines.push(Line::raw(format!(
        "APDU timeout: {} ms   Pacing: {} ms",
        b.timeout_ms, b.min_interval_ms
    )));
    if b.share_port {
        // Shown only when set, as `--share-port` (#2366).
        lines.push(Line::raw("Port: shared with other programs (share_port)"));
    }
    if let Some(bbmd) = &b.bbmd {
        lines.push(Line::raw(format!("BBMD: {bbmd}   TTL: {} s", b.ttl)));
        lines.push(Line::raw(format!(
            "Renewal: {}",
            b.renewal_secs
                .map_or_else(|| "half TTL".into(), |n| format!("{n} s"))
        )));
        if let Some(global) = b.nat_global_address {
            lines.push(Line::raw(format!("NAT global address: {global}")));
        }
        lines.push(Line::styled(
            "Local connection does not prove BBMD acceptance; see L log.",
            theme.dim(),
        ));
    }
}

fn preview<'a>(connection: &'a Connection, live: bool, theme: &Theme) -> Vec<Line<'a>> {
    let mut lines = vec![];
    match connection.resolved() {
        Err(error) => {
            lines.push(Line::styled(
                format!("{} — resolved connection", connection.name),
                theme.accent(),
            ));
            lines.push(Line::styled(error, theme.danger()));
        }
        Ok(profile) => {
            let kind = match profile.transport {
                Transport::Bip => "B/IP",
                Transport::Sc => "BACnet/SC",
                Transport::Mstp => "MS/TP",
            };
            lines.push(Line::styled(
                format!("{} — resolved {kind} connection", connection.name),
                theme.accent(),
            ));
            bip_lines(&profile, &mut lines, theme);
            sc_lines(&profile, &mut lines);
            mstp_lines(&profile, &mut lines);
            lines.push(Line::raw(format!(
                "Writes: {}; dangerous: {}. Read-only until W arms a session.",
                match profile.safety.writes {
                    Writes::Never => "never",
                    Writes::Session => "session",
                },
                profile.safety.dangerous
            )));
            if !connection.overrides.is_empty() {
                lines.push(Line::styled(
                    "Explicit CLI overrides are included above; saved values stay separate.",
                    theme.warn(),
                ));
            }
            for error in &connection.checks.errors {
                lines.push(Line::styled(format!("✗ {error}"), theme.danger()));
            }
            for warning in &connection.checks.warnings {
                lines.push(Line::styled(format!("! {warning}"), theme.warn()));
            }
            if !connection.checks.errors.is_empty() {
                lines.push(Line::styled(
                    "Connecting is refused until these are fixed (r re-checks).",
                    theme.danger(),
                ));
            } else if !connection.checks.warnings.is_empty() {
                lines.push(Line::styled(
                    if connection.accepted == connection.checks.warnings {
                        "Warnings accepted for this connection."
                    } else {
                        "y accept these warnings for this connection | fix them and r re-check"
                    },
                    theme.warn(),
                ));
            }
            lines.push(Line::raw(""));
            if live {
                lines.push(Line::styled("x disconnect", theme.accent()));
            } else {
                match profile.authorized_at_unix {
                    Some(at) => {
                        lines.push(Line::raw(format!("Authorization saved at Unix time {at}.")));
                        lines.push(Line::styled("Enter / c connect", theme.accent()));
                    }
                    None => {
                        lines.push(Line::styled(
                            "First use requires your explicit authorization:",
                            theme.warn(),
                        ));
                        lines.push(Line::raw("I am authorized to use BACnet on this network."));
                        lines.push(Line::styled(
                            "a attest, save authorization and connect | Esc cancel",
                            theme.warn(),
                        ));
                    }
                }
            }
        }
    }
    lines.push(Line::raw(
        "e edit | r reload from disk | p profiles | n/s/m new B/IP, SC, MS/TP",
    ));
    lines
}

#[cfg(test)]
#[path = "connection_tests.rs"]
mod tests;
