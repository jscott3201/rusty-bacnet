use std::ffi::OsStr;
use std::fs::{self, File};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub mod alarm;
pub mod lab;
pub mod paused;
pub mod profile;
pub mod relay;
#[cfg(feature = "sc-tls")]
pub mod sc;
pub mod sender;
pub mod stream;
pub mod unsent;

static NEXT: AtomicU64 = AtomicU64::new(0);

// Not every test binary that takes this module awaits a bounded step.
#[allow(unused_imports)]
pub use bacnet_test_support::bounded;

/// Create the future `make` returns, in a frame of its own, and move it to
/// the heap, as the CLI's own `heap::boxed` does (#2656). A debug build
/// keeps a copy of each future a test awaits in the test's poll frame, and
/// a fixture's router or server start runs under all of them.
#[inline(never)]
pub fn boxed<F: Future>(make: impl FnOnce() -> F) -> Pin<Box<F>> {
    Box::pin(make())
}

pub struct Files(pub PathBuf);

impl Files {
    pub fn new() -> Self {
        // Each test file has its own copy of this module and so of `NEXT`:
        // the module's name keeps two copies in one process apart.
        let path = std::env::temp_dir().join(format!(
            "cli-sc-required-ca-{}-{}-{}",
            std::process::id(),
            module_path!().replace("::", "-"),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // Owner-only where the OS has Unix modes.
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = fs::DirBuilder::new();
            builder.mode(0o700);
            builder
        };
        #[cfg(not(unix))]
        let builder = fs::DirBuilder::new();
        builder.create(&path).unwrap();
        Self(path)
    }

    pub fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove ephemeral credentials/output");
    }
}

pub fn command() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bacnet"));
    cmd.stdin(Stdio::null()).env_remove("RUST_LOG");
    cmd
}

// Files avoid pipe backpressure. The guard owns kill AND wait even on panic or
// timeout; no blocking Command::output on the runtime serving the SC endpoints.
pub struct Process {
    child: Child,
    files: Files,
}

impl Process {
    pub fn spawn(cmd: &mut Command) -> Self {
        let files = Files::new();
        cmd.stdout(File::create(files.0.join("stdout")).unwrap())
            .stderr(File::create(files.0.join("stderr")).unwrap());
        Self {
            child: cmd.spawn().unwrap(),
            files,
        }
    }

    pub async fn output(self) -> Output {
        bounded(self.output_unbounded()).await
    }

    /// [`Self::output`] without its deadline, for a caller that sets its own.
    pub async fn output_unbounded(mut self) -> Output {
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return Output {
                    status,
                    stdout: fs::read(self.files.0.join("stdout")).unwrap(),
                    stderr: fs::read(self.files.0.join("stderr")).unwrap(),
                };
            }
            // Process-exit polling only, never a service-readiness barrier.
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        self.child.wait().expect("reap CLI child");
    }
}

pub async fn run(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Output {
    Process::spawn(command().args(args)).output().await
}

pub fn failure(output: &Output, diagnostic: &str) {
    assert!(!output.status.success(), "unexpected success");
    assert!(output.stdout.is_empty(), "failure emitted stdout");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(diagnostic),
        "expected {diagnostic}: {stderr}"
    );
    assert!(!stderr.contains("PRIVATE KEY"), "credential leaked");
}
