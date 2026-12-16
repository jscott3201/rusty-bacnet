//! The workspace's check on a real directory.

use super::*;

/// A workspace that is a junction is refused, not followed.
#[test]
fn a_workspace_junction_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().join("real");
    std::fs::create_dir(&real).unwrap();
    let link = root.path().join("link");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&real)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let own = own_sid().unwrap();
    check_private_dir(&real, &own).unwrap();
    let error = check_private_dir(&link, &own).unwrap_err();
    assert!(error.contains("junction"), "{error}");
}
