//! Profile stores for the one-shot `write` and `writem` (#2979), which run
//! on a profile: its transport sends them, and its workspace keeps their
//! ledger and audit log.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Output;

/// Profile `lab`: B/IP on loopback at `port` (0 for any), with `writes`
/// (`session` or `never`) and `dangerous` as its write policy, and, when
/// `authorized`, an authorization that covers that policy.
pub fn text(port: u16, writes: &str, dangerous: bool, authorized: bool) -> String {
    let safety = format!("writes = \"{writes}\"\ndangerous = {dangerous}\n");
    let (top, covered) = match authorized {
        true => (
            "authorized_at_unix = 1\n",
            format!("\n[authorized_safety]\n{safety}"),
        ),
        false => ("", String::new()),
    };
    format!(
        "version = 1\ntransport = \"bip\"\n{top}\n[bip]\ninterface = \"127.0.0.1\"\nport = \
         {port}\n\n[safety]\n{safety}{covered}"
    )
}

/// A store holding profile `lab`, written as `text`.
pub fn store_text(text: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("profiles")).unwrap();
    std::fs::write(dir.path().join("profiles/lab.toml"), text).unwrap();
    dir
}

/// A store holding profile `lab`, authorized for write sessions, at
/// `port`, with `dangerous` as given.
pub fn store(port: u16, dangerous: bool) -> tempfile::TempDir {
    store_text(&text(port, "session", dangerous, true))
}

/// Profile `lab`'s workspace in the store at `config`.
pub fn workspace(config: &Path) -> PathBuf {
    config.join("workspaces").join("lab")
}

/// Every record of `lab`'s audit log in the store at `config`.
pub fn audit(config: &Path) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(workspace(config).join("audit.jsonl")).unwrap_or_default();
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// `bacnet args` on the profiles in `config`, with stdin not a terminal.
pub async fn run_in(config: &Path, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Output {
    let mut command = super::command();
    command.env("BACNET_CONFIG_DIR", config).args(args);
    super::Process::spawn(&mut command).output().await
}
