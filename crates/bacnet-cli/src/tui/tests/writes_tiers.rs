//! The tier of a write at the TUI comes from the object type and property
//! (#2973), and the confirmation says why: a Command object's
//! Present_Value is T3, an Access Door's at any priority, Out_Of_Service
//! T2. All on paused time.

use bacnet_objects::access_control::AccessDoorObject;
use bacnet_objects::command::CommandObject;
use ratatui::crossterm::event::KeyCode;

use super::site::Server;
use super::writes::*;
use super::*;
use crate::tui::app::safety::Modal;
use crate::tui::profile::Safety;
use crate::tui::safety::{Gate, Tier};

/// The lab device with a Command object, Command:1, and an Access Door,
/// Access-Door:1, beside its points.
fn with_command() -> Server {
    let mut db = super::lab::lab_database(LAB);
    db.add(Box::new(CommandObject::new(1, "Night Mode").unwrap()))
        .unwrap();
    db.add(Box::new(AccessDoorObject::new(1, "Front door").unwrap()))
        .unwrap();
    Server {
        database: Some(db),
        ..Server::bare(100, LAB)
    }
}

/// `line` typed into the command bar, and the preview it opens.
async fn command_line(site: &mut super::site::Site, line: &str) {
    site.press(KeyCode::Char(':')).await;
    type_text(&mut site.app, line);
    site.press(KeyCode::Enter).await;
    previewed(site).await;
}

#[tokio::test(start_paused = true)]
async fn a_command_objects_present_value_is_t3_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = lab(dir.path(), Safety::default(), with_command()).await;
    arm(&mut site).await;
    command_line(&mut site, "writem 100 command:1 present-value 1").await;
    let shown = preview(&site.app);
    assert_eq!(shown.gate, Gate::Allowed(Tier::T3));
    assert!(shown.why.is_some_and(|why| why.contains("action lists")));
    let screen = screen(&mut site.app, 120, 40);
    assert!(
        screen.contains("T3: a Command object's Present_Value"),
        "{screen}"
    );
    // `y`, which sends a T2 change, doesn't send this one.
    site.press(KeyCode::Char('y')).await;
    assert!(
        matches!(modal(&site.app), Some(Modal::Confirm { .. })),
        "{:?}",
        modal(&site.app)
    );
    site.stop().await;
}

#[tokio::test(start_paused = true)]
async fn out_of_service_is_t2_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = lab(dir.path(), Safety::default(), with_command()).await;
    arm(&mut site).await;
    command_line(&mut site, "writem 100 ai:1 out-of-service true").await;
    assert_eq!(preview(&site.app).gate, Gate::Allowed(Tier::T2));
    let screen = screen(&mut site.app, 120, 40);
    assert!(screen.contains("T2: Out_Of_Service cuts"), "{screen}");
    site.stop().await;
}

/// The named group holds T3 at any priority (#2973): an Access Door shows
/// a Priority_Array, so its Present_Value goes at a priority, 16 when none
/// is given, and is still T3 for the door's sake.
#[tokio::test(start_paused = true)]
async fn an_access_doors_present_value_is_t3_at_any_priority() {
    for line in [
        "writem 100 access-door:1 present-value 1",
        "writem 100 access-door:1 present-value 1@16",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut site = lab(dir.path(), Safety::default(), with_command()).await;
        arm(&mut site).await;
        command_line(&mut site, line).await;
        let shown = preview(&site.app);
        assert_eq!(shown.gate, Gate::Allowed(Tier::T3), "{line}");
        assert_eq!(shown.items[0].priority, Some(16), "commandable: {line}");
        assert!(
            shown.why.is_some_and(|why| why.contains("access control")),
            "{line}: {:?}",
            shown.why
        );
        site.stop().await;
    }
}
