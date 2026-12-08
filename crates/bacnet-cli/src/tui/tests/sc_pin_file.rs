//! The hub certificate file the profile editor takes a key pin from
//! (#2903): a leading `~/` is the home directory, a FIFO opens without
//! waiting for a writer and is refused on the open file, and the
//! coordinator reads the file off its loop and answers while a session is
//! up.

use super::*;
use std::path::{Path, PathBuf};

/// A leading `~` component is the home directory; `~user`, a `~` further
/// on, and any path when no home directory is known stay as they are.
#[test]
fn a_leading_tilde_is_the_home_directory() {
    use crate::tui::profile::service::home_relative;
    let home = Path::new("/home/op");
    let expanded = |path: &str| home_relative(Path::new(path), Some(home));
    assert_eq!(
        expanded("~/site/hub.pem"),
        PathBuf::from("/home/op/site/hub.pem")
    );
    for kept in ["~op/hub.pem", "/etc/~/hub.pem", "hub~/x.pem", "./~/hub.pem"] {
        assert_eq!(expanded(kept), PathBuf::from(kept), "{kept}");
    }
    assert_eq!(
        home_relative(Path::new("~/hub.pem"), None),
        PathBuf::from("~/hub.pem")
    );
}

/// A FIFO named as the hub's certificate file is refused at once, by the
/// profile's file checks and by the pin read alike: a plain open of one
/// waits for a writer, and both run where the editor's keys wait for them.
/// Nothing looks at the path before it is opened, so this is the open's
/// own flag and the check of the open file at work.
#[cfg(unix)]
#[test]
fn a_fifo_is_refused_at_once() {
    use crate::tui::profile::checks::readable;
    use crate::tui::profile::service::key_pin;
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("hub.pem");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(made.success());
    let (tx, rx) = std::sync::mpsc::channel();
    let path = fifo.clone();
    // On a thread of its own, so a read that blocks fails the test rather
    // than hanging it.
    std::thread::spawn(move || {
        let _ = tx.send((readable(&path), key_pin(&path)));
    });
    let (checked, pin) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("refused at once, not blocked opening the FIFO");
    assert_eq!(checked, Err("is not a regular file".to_owned()));
    #[cfg(feature = "sc-tls")]
    assert_eq!(
        pin,
        Err(format!(
            "Hub certificate file {} is not a regular file",
            fifo.display()
        ))
    );
    #[cfg(not(feature = "sc-tls"))]
    assert!(pin.is_err());
}

/// With a session up, the coordinator still reads a pin, and answers with
/// an event of its own, which says nothing of the link; a profile change
/// is refused as before.
#[cfg(feature = "sc-tls")]
#[tokio::test]
async fn a_pin_is_read_while_a_session_is_up() {
    use crate::tui::profile::service::{Reply, Request, Service};
    use crate::tui::profile::store::Store;
    use crate::tui::profile::{Overrides, Profile};
    use crate::tui::worker::session::{ConnectPlan, TransportKind};
    use crate::tui::worker::{EventSink, coordinator};
    use bacnet_test_pki::{Ca, Spec, Usage};
    use std::net::Ipv4Addr;
    use tokio::sync::mpsc;

    let root = tempfile::tempdir().unwrap();
    let ca = Ca::new();
    let hub = ca.leaf(
        Spec::names(["hub.site.example"])
            .common_name("hub west")
            .usage(Usage::ServerAuth),
    );
    let pem = root.path().join("hub.pem");
    std::fs::write(&pem, hub.chain_pem()).unwrap();

    let mut profile = Profile::default();
    profile.bip_mut().interface = Ipv4Addr::LOCALHOST;
    profile.bip_mut().port = 0;
    profile.bip_mut().broadcast = Ipv4Addr::new(127, 0, 0, 255);
    let plan = ConnectPlan {
        kind: TransportKind::Bip,
        args: profile.transport_args().unwrap(),
        await_interface: false,
    };
    let service = Service::new(
        Ok(Store::new(root.path().join("profiles"))),
        Overrides::default(),
    );
    let (sink, mut events) = EventSink::channel(32);
    let (commands, rx) = mpsc::channel(16);
    let task = coordinator::spawn(Some(plan), Some(service), sink, rx, Default::default());
    super::connections::connected(&mut events, 1).await;

    let mut ask = async |path: PathBuf| {
        commands
            .send(Command::Profile(Request::KeyPin(path)))
            .await
            .unwrap();
        loop {
            match super::connections::event(&mut events).await {
                WorkerEvent::KeyPin(reply) => return reply,
                WorkerEvent::Profile(reply) => panic!("a profile event: {reply:?}"),
                _ => {}
            }
        }
    };
    let Ok(Reply::KeyPin { pin, subject }) = ask(pem.clone()).await else {
        panic!("expected the file's pin");
    };
    assert_eq!(
        (pin, subject),
        crate::sc_check::certificate_pin(std::fs::File::open(&pem).unwrap(), &pem).unwrap()
    );
    let directory = ask(root.path().to_path_buf()).await.unwrap_err();
    assert!(directory.ends_with(" is not a regular file"), "{directory}");

    commands
        .send(Command::Profile(Request::List))
        .await
        .unwrap();
    loop {
        if let WorkerEvent::Profile(reply) = super::connections::event(&mut events).await {
            assert_eq!(
                reply,
                Err("disconnect before changing or connecting a profile".to_owned())
            );
            break;
        }
    }
    drop((commands, events));
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
}
