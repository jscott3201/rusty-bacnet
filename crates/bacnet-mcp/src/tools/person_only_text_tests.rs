//! What an agent is told about the strongest group (#2973): a person sends
//! it from the bacnet TUI, and the text names no other way to send it, no
//! command and no flag that would let a write past the server.

use super::write;

/// Fails when `text` points at the CLI or its write flag.
fn names_only_the_tui(text: &str) {
    assert!(text.contains("bacnet TUI"), "{text}");
    for pointer in ["--allow-write", "CLI", "bacnet write", "bacnet writem"] {
        assert!(!text.contains(pointer), "{pointer:?} in {text}");
    }
}

#[test]
fn the_refusal_and_both_descriptions_name_only_the_tui() {
    let why = "it runs one of the object's action lists";
    names_only_the_tui(&write::person_only_text("command:1 present-value", why));
    names_only_the_tui(write::SPEC.description);
    names_only_the_tui(&write::attached());
}
