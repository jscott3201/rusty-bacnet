//! The serial ports `mstp-ports` offers, on each platform (#969, #1928).

use super::*;

/// A listing of `(name, usb, bluetooth)`.
fn listing(ports: &[(&str, bool, bool)]) -> Vec<Listed> {
    ports
        .iter()
        .map(|&(name, usb, bluetooth)| Listed {
            name: name.to_string(),
            usb,
            bluetooth,
            target: None,
        })
        .collect()
}

/// A by-id link and the kernel device it resolves to are one adapter:
/// offered once, by the stable link name (#1928). A second link to the same
/// device is dropped too.
#[test]
fn linux_offers_a_linked_adapter_once_by_its_by_id_name() {
    let link = |name: &str, target: Option<&str>| Listed {
        name: name.into(),
        usb: false,
        bluetooth: false,
        target: target.map(str::to_string),
    };
    let mut listed = vec![
        link("/dev/serial/by-id/usb-FTDI-A10K-if00", Some("/dev/ttyUSB0")),
        link(
            "/dev/serial/by-id/usb-FTDI-A10K-alias",
            Some("/dev/ttyUSB0"),
        ),
    ];
    listed.extend(listing(&[
        ("/dev/ttyS0", false, false),
        ("/dev/ttyUSB0", true, false),
        ("/dev/ttyUSB1", true, false),
    ]));
    assert_eq!(
        choose_ports(listed, Platform::Linux),
        [
            "/dev/serial/by-id/usb-FTDI-A10K-if00",
            "/dev/ttyUSB1",
            "/dev/ttyS0",
        ]
    );
}

/// The links are read from a directory, each resolved to its device: a fake
/// `/dev/serial/by-id` over a fake `/dev`.
#[cfg(target_os = "linux")]
#[test]
fn linked_ports_resolve_each_link_in_a_fake_by_id_directory() {
    let root = tempfile::tempdir().unwrap();
    let dev = root.path().join("dev");
    let by_id = dev.join("serial/by-id");
    std::fs::create_dir_all(&by_id).unwrap();
    std::fs::write(dev.join("ttyUSB0"), b"").unwrap();
    std::fs::write(dev.join("ttyACM0"), b"").unwrap();
    std::os::unix::fs::symlink("../../ttyUSB0", by_id.join("usb-FTDI-A10K-if00-port0")).unwrap();
    std::os::unix::fs::symlink("../../ttyACM0", by_id.join("usb-Arduino-if00")).unwrap();
    std::os::unix::fs::symlink("../../ttyUSB9", by_id.join("usb-unplugged-if00")).unwrap();
    // The kernel's names, as the system lists them (canonical, like `/dev`).
    let usb0 = std::fs::canonicalize(dev.join("ttyUSB0")).unwrap();
    let acm0 = std::fs::canonicalize(dev.join("ttyACM0")).unwrap();
    let text = |path: &std::path::Path| path.to_string_lossy().into_owned();

    let linked = linked_ports(&by_id);
    let names: Vec<_> = linked.iter().map(|port| port.name.clone()).collect();
    assert_eq!(
        names,
        [
            text(&by_id.join("usb-Arduino-if00")),
            text(&by_id.join("usb-FTDI-A10K-if00-port0")),
        ],
        "sorted by name, the dangling link left out"
    );
    assert_eq!(linked[0].target, Some(text(&acm0)));
    assert_eq!(linked[1].target, Some(text(&usb0)));

    let mut listed = linked;
    listed.push(Listed {
        name: text(&usb0),
        usb: true,
        bluetooth: false,
        target: None,
    });
    listed.push(Listed {
        name: text(&acm0),
        usb: true,
        bluetooth: false,
        target: None,
    });
    let offered = choose_ports(listed, Platform::Linux);
    assert_eq!(offered, names, "each adapter once, by its link");
    assert!(linked_ports(&root.path().join("missing")).is_empty());
}

/// macOS offers call-out devices only, without the Bluetooth services or
/// the debug console, USB adapters first, each group as listed.
#[test]
fn macos_offers_call_out_usb_adapters_first() {
    let listed = listing(&[
        ("/dev/cu.debug-console", false, false),
        ("/dev/tty.debug-console", false, false),
        ("/dev/cu.Bluetooth-Incoming-Port", false, false),
        ("/dev/tty.Bluetooth-Incoming-Port", false, false),
        ("/dev/cu.Headphones-BLTH", false, false),
        ("/dev/cu.SomeSpeaker", false, true),
        ("/dev/cu.wlan-debug", false, false),
        ("/dev/tty.usbserial-A10K", true, false),
        ("/dev/cu.usbserial-A10K", true, false),
        ("/dev/tty.usbmodem1101", true, false),
        ("/dev/cu.usbmodem1101", true, false),
        ("/dev/cu.usbserial-A10K", true, false),
    ]);
    assert_eq!(
        choose_ports(listed, Platform::MacOs),
        [
            "/dev/cu.usbserial-A10K",
            "/dev/cu.usbmodem1101",
            "/dev/cu.wlan-debug",
        ]
    );
}

/// Linux keeps every port: the stable by-id names, then USB adapters by
/// name or kind, then the rest, each group as listed.
#[test]
fn linux_offers_by_id_then_usb_adapters() {
    let listed = listing(&[
        ("/dev/ttyS0", false, false),
        ("/dev/ttyAMA0", false, false),
        ("/dev/ttyACM0", false, false),
        ("/dev/serial/by-id/usb-FTDI-if00", false, false),
        ("/dev/ttyUSB0", true, false),
        ("/dev/ttyXR0", true, false),
        ("/dev/rfcomm0", false, true),
        ("/dev/ttyUSB0", true, false),
    ]);
    assert_eq!(
        choose_ports(listed, Platform::Linux),
        [
            "/dev/serial/by-id/usb-FTDI-if00",
            "/dev/ttyACM0",
            "/dev/ttyUSB0",
            "/dev/ttyXR0",
            "/dev/ttyS0",
            "/dev/ttyAMA0",
            "/dev/rfcomm0",
        ]
    );
}

/// Windows: USB adapters first, then the rest, each by COM number; a name
/// that isn't `COMn` comes last in its group.
#[test]
fn windows_offers_usb_adapters_first_by_number() {
    let listed = listing(&[
        ("COM1", false, false),
        ("COM10", true, false),
        ("COM3", true, false),
        ("COM4", false, true),
        ("COM2", false, false),
        (r"\\.\CNCA0", false, false),
    ]);
    assert_eq!(
        choose_ports(listed, Platform::Windows),
        ["COM3", "COM10", "COM1", "COM2", "COM4", r"\\.\CNCA0"]
    );
}

/// The listing works wherever the feature builds; there may be no port.
#[test]
fn the_system_lists_its_ports() {
    match list_ports() {
        Ok(ports) => {
            assert_eq!(dedup(ports.clone()), ports);
            if Platform::current() == Platform::MacOs {
                assert!(
                    ports.iter().all(|port| port.starts_with("/dev/cu.")),
                    "{ports:?}"
                );
            }
        }
        // A container without sysfs can't be asked.
        Err(error) => assert!(error.contains("listing failed"), "{error}"),
    }
}
