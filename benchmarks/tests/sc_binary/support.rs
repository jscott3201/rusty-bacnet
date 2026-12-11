#![allow(dead_code)]

use bacnet_benchmarks::sc_helpers::CertMaterial;
use bacnet_test_support::wait_until;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

// Fixed test provisioning, not deployment defaults. Also used by Compose smoke.
pub const HUB_UUID_HEX: &str = "9a21f1641a15454d9ed7e3a2710d7001";
pub const HUB_UUID: [u8; 16] = [
    0x9a, 0x21, 0xf1, 0x64, 0x1a, 0x15, 0x45, 0x4d, 0x9e, 0xd7, 0xe3, 0xa2, 0x71, 0x0d, 0x70, 1,
];
pub const HUB_VMAC: [u8; 6] = [0, 0, 0, 0, 0, 1];
static NEXT: AtomicU64 = AtomicU64::new(0);

pub struct Files(pub PathBuf);

impl Files {
    pub fn new() -> Self {
        let parent = std::env::var_os("SC_TEST_ARTIFACTS")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let path = parent.join(format!(
            "docker-sc-mtls-{}-{}-{:016x}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            rand::random::<u64>()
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

    pub fn write(&self, name: &str, data: impl AsRef<[u8]>) -> PathBuf {
        use std::io::Write;
        let path = self.0.join(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(&path)
            .unwrap()
            .write_all(data.as_ref())
            .unwrap();
        path
    }

    pub fn certs(&self, certs: &CertMaterial) {
        self.write("ca.pem", &certs.ca_cert_pem);
        self.write("hub.pem", &certs.server_cert_pem);
        self.write("hub.key", &certs.server_key_pem);
        self.write("device.pem", &certs.client_cert_pem);
        self.write("device.key", &certs.client_key_pem);
    }

    pub fn hub(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_bacnet-sc-hub"));
        cmd.args(["--listen", "127.0.0.1:0"])
            .args(["--device-uuid", HUB_UUID_HEX])
            .arg("--cert")
            .arg(self.0.join("hub.pem"))
            .arg("--key")
            .arg(self.0.join("hub.key"));
        cmd
    }

    pub fn secure_hub(&self) -> Command {
        let mut cmd = self.hub();
        cmd.arg("--ca").arg(self.0.join("ca.pem"));
        cmd
    }

    pub fn device(&self, url: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_bacnet-device"));
        cmd.args([
            "--transport=sc",
            "--objects=1",
            "--device-instance=5000",
            "--sc-hub",
            url,
            "--sc-vmac=020000001388",
            "--sc-device-uuid=00000000000000000000000000001388",
        ])
        .arg("--sc-ca")
        .arg(self.0.join("ca.pem"))
        .arg("--sc-cert")
        .arg(self.0.join("device.pem"))
        .arg("--sc-key")
        .arg(self.0.join("device.key"));
        cmd
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        if std::env::var_os("SC_TEST_ARTIFACTS").is_none() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

// Regular files avoid pipe backpressure and reader tasks. Drop always kills AND
// reaps, including assertion panic and deadline expiry; never detach a child.
pub struct Process {
    pub child: Child,
    stdout: PathBuf,
    stderr: PathBuf,
}

impl Process {
    pub fn start(cmd: &mut Command, files: &Files) -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let stdout = files.write(&format!("{id}.stdout"), "");
        let stderr = files.write(&format!("{id}.stderr"), "");
        let child = cmd
            .stdin(Stdio::null())
            .stdout(File::create(&stdout).unwrap())
            .stderr(File::create(&stderr).unwrap())
            .spawn()
            .unwrap();
        Self {
            child,
            stdout,
            stderr,
        }
    }

    pub fn output(&self) -> (String, String) {
        output(&self.stdout, &self.stderr)
    }

    pub async fn wait(&mut self) -> ExitStatus {
        let Self {
            child,
            stdout,
            stderr,
        } = self;
        let (stdout, stderr) = (stdout.as_path(), stderr.as_path());
        let mut status = None;
        wait_until(
            fmt::from_fn(|f| write!(f, "the child to exit: {:?}", output(stdout, stderr))),
            async || {
                status = child.try_wait().unwrap();
                status.is_some()
            },
        )
        .await;
        status.unwrap()
    }

    pub async fn ready(&mut self, marker: &str) -> String {
        let Self {
            child,
            stdout,
            stderr,
        } = self;
        let (stdout, stderr) = (stdout.as_path(), stderr.as_path());
        let mut ready = None;
        wait_until(
            fmt::from_fn(|f| {
                let (_, stderr) = output(stdout, stderr);
                write!(f, "the readiness line {marker:?}: {stderr}")
            }),
            async || {
                let (_, stderr) = output(stdout, stderr);
                // A regular file can be observed midway through eprintln!'s writes.
                // Never parse a partial readiness line as an address/VMAC.
                ready = stderr
                    .split_inclusive('\n')
                    .find(|line| line.ends_with('\n') && line.contains(marker))
                    .map(|line| line.trim_end_matches('\n').to_owned());
                if ready.is_none() {
                    assert!(
                        child.try_wait().unwrap().is_none(),
                        "child exited: {stderr}"
                    );
                }
                ready.is_some()
            },
        )
        .await;
        ready.unwrap()
    }

    /// Like [`hub_url`](Self::hub_url), but `None` when the hub exited because
    /// another socket held its listen address; any other exit still fails. The
    /// hub reports the bind error's kind: `AddrInUse`, or on Windows
    /// `PermissionDenied` (WSAEACCES) for a port held without sharing, the
    /// kinds `port_retry`'s `lost_to_another_socket` accepts.
    pub async fn hub_url_unless_bind_lost(&mut self) -> Option<String> {
        let Self {
            child,
            stdout,
            stderr,
        } = self;
        let (stdout, stderr) = (stdout.as_path(), stderr.as_path());
        let mut url = None;
        wait_until(
            fmt::from_fn(|f| {
                let (_, stderr) = output(stdout, stderr);
                write!(f, "the hub's listening line: {stderr}")
            }),
            async || {
                let (_, out) = output(stdout, stderr);
                if let Some(line) = out.split_inclusive('\n').find(|line| {
                    line.ends_with('\n') && line.contains("BACnet/SC hub listening on ")
                }) {
                    let address = line.split("listening on ").nth(1).unwrap().trim_end();
                    url = Some(Some(format!("wss://{address}")));
                } else if child.try_wait().unwrap().is_some() {
                    let (_, out) = output(stdout, stderr);
                    let lost = out.contains("Hub bind failed on ")
                        && (out.contains("(AddrInUse)")
                            || (cfg!(windows) && out.contains("(PermissionDenied)")));
                    assert!(lost, "hub exited: {out}");
                    url = Some(None);
                }
                url.is_some()
            },
        )
        .await;
        url.unwrap()
    }

    pub async fn hub_url(&mut self) -> String {
        let line = self.ready("BACnet/SC hub listening on ").await;
        format!("wss://{}", line.split("listening on ").nth(1).unwrap())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The child's stdout and stderr, from the files they write, with no private
/// key in either.
fn output(stdout: &Path, stderr: &Path) -> (String, String) {
    let stdout = fs::read_to_string(stdout).unwrap();
    let stderr = fs::read_to_string(stderr).unwrap();
    for text in [&stdout, &stderr] {
        assert!(
            !text.contains("PRIVATE KEY"),
            "private key marker in output"
        );
    }
    (stdout, stderr)
}

pub fn pem(path: &Path) -> Vec<rustls::pki_types::CertificateDer<'static>> {
    use rustls::pki_types::pem::PemObject;
    rustls::pki_types::CertificateDer::pem_file_iter(path)
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}
