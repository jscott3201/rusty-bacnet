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

/// The access list Python's `os.mkdir(path, 0o700)` gives a directory on
/// Windows, as `tempfile.mkdtemp` does: protected, full access for SYSTEM,
/// Administrators and OWNER RIGHTS, passed on to what is made in it.
const PYTHON_PRIVATE: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;OW)";

/// A workspace made inside a directory Python made private takes its
/// OWNER RIGHTS entry as a direct one, and is accepted, as the directory
/// itself is (#3123: the release's MCP bundle smoke test keeps its profile
/// store in one). The same directory also open to Users is refused.
#[test]
fn a_workspace_python_made_private_is_accepted() {
    let root = tempfile::tempdir().unwrap();
    let own = own_sid().unwrap();
    let private = root.path().join("private");
    create_dir(&private, &Descriptor::from_sddl(PYTHON_PRIVATE).unwrap()).unwrap();
    let workspace = private.join("workspaces").join("smoke");
    std::fs::create_dir_all(&workspace).unwrap();
    check_private_dir(&private, &own).unwrap();
    check_private_dir(&workspace, &own).unwrap();

    let shared = root.path().join("shared");
    let readable = format!("{PYTHON_PRIVATE}(A;OICI;FR;;;BU)");
    create_dir(&shared, &Descriptor::from_sddl(&readable).unwrap()).unwrap();
    let workspace = shared.join("workspaces").join("smoke");
    std::fs::create_dir_all(&workspace).unwrap();
    let error = check_private_dir(&workspace, &own).unwrap_err();
    assert!(error.contains("Users (S-1-5-32-545)"), "{error}");
}
