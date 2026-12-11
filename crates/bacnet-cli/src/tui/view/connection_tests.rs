//! The editor's window onto its fields counts each line's wrapped rows
//! (#2903): a field wider than the dialog takes more than one row, so the
//! window shows fewer of them and still keeps the focused one in view.

use super::*;
use crate::tui::profile::Overrides;

/// An editor with one line per field, each `chars` characters long and
/// starting with its index, the focus on field `focus`.
fn editor(fields: usize, chars: usize, focus: usize) -> Editor<'static> {
    Editor {
        title: Line::raw("title"),
        fields: (0..fields)
            .map(|i| Line::raw(format!("{i:02}{}", "x".repeat(chars - 2))))
            .collect(),
        starts: (0..fields).collect(),
        focused: focus..focus + 1,
        tail: vec![Line::raw("keys")],
    }
}

/// The window at a dialog 40 wide (36 for text) on a terminal 12 tall: 8
/// rows for the fields under the title and the keys.
fn window(editor: Editor<'static>) -> (Vec<String>, Option<(usize, usize)>) {
    let connection = Connection::new(Overrides::default());
    let theme = Theme { color: false };
    let (lines, hidden) = editor.window(&connection, &theme, 40, 12);
    let text = lines.iter().map(ToString::to_string).collect();
    (text, hidden)
}

fn field(text: &[String], index: usize) -> bool {
    text.iter()
        .any(|line| line.starts_with(&format!("{index:02}")))
}

/// Fields of two rows each: four fit in the eight rows, the focused one
/// among them, and the border counts the rest.
#[test]
fn a_wrapped_field_takes_its_rows() {
    // Focus at the end: the last four show.
    let (text, hidden) = window(editor(10, 50, 9));
    assert_eq!(hidden, Some((6, 0)), "{text:?}");
    assert_eq!(text.len(), 1 + 4 + 1, "{text:?}");
    assert!((6..10).all(|i| field(&text, i)), "{text:?}");
    assert_eq!(text.first().map(String::as_str), Some("title"));
    assert_eq!(text.last().map(String::as_str), Some("keys"));

    // Focus at the start: the first four.
    let (text, hidden) = window(editor(10, 50, 0));
    assert_eq!(hidden, Some((0, 6)), "{text:?}");
    assert!((0..4).all(|i| field(&text, i)), "{text:?}");

    // Focus in the middle, coming from the top: it ends the window.
    let (text, hidden) = window(editor(10, 50, 5));
    assert_eq!(hidden, Some((2, 4)), "{text:?}");
    assert!((2..6).all(|i| field(&text, i)), "{text:?}");
}

/// Fields of one row each still show eight, as before; a field taller than
/// the room shows alone.
#[test]
fn one_row_fields_and_a_field_taller_than_the_room() {
    let (text, hidden) = window(editor(10, 30, 9));
    assert_eq!(hidden, Some((2, 0)), "{text:?}");
    assert_eq!(text.len(), 1 + 8 + 1, "{text:?}");

    // Nine rows of text in an eight-row room.
    let (text, hidden) = window(editor(3, 36 * 9, 1));
    assert_eq!(hidden, Some((1, 1)), "{text:?}");
    assert!(field(&text, 1) && !field(&text, 0) && !field(&text, 2));
}
