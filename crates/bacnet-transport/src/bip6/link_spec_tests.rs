//! [`Bip6Link`](crate::link::Bip6Link) builds the transport the B/IPv6
//! client builder builds (#2928), with the instance its VMAC comes from
//! taken from the node.

use std::net::{Ipv6Addr, SocketAddrV6};
use std::sync::Arc;

use super::*;
use crate::bbmd_lookup::{BbmdResolver, SystemResolver};
use crate::bip6::{Bip6ForeignBbmd, Bip6Vmac};
use crate::link::{Bip6Link, LinkNode, LinkSpec};

#[derive(Clone)]
struct Settings {
    interface: Ipv6Addr,
    port: u16,
    device_instance: Option<u32>,
    share_wildcard_port: bool,
    foreign_device: Option<Bip6ForeignDeviceConfig>,
    release_previous_bbmd: bool,
    resolver: Option<Arc<dyn BbmdResolver>>,
}

impl Settings {
    fn new() -> Self {
        Self {
            interface: Ipv6Addr::LOCALHOST,
            port: 47808,
            device_instance: None,
            share_wildcard_port: false,
            foreign_device: None,
            release_previous_bbmd: false,
            resolver: None,
        }
    }

    /// What `Bip6ClientBuilder::prepare` does, without its warning for a
    /// release asked for alone, which the spec refuses.
    fn by_hand(self) -> Bip6Transport {
        let mut transport = Bip6Transport::new(self.interface, self.port, self.device_instance);
        transport.set_share_wildcard_port(self.share_wildcard_port);
        if let Some(foreign) = self.foreign_device {
            transport.register_as_foreign_device(foreign);
        }
        transport.set_release_previous_bbmd(self.release_previous_bbmd);
        if let Some(resolver) = self.resolver {
            transport.set_bbmd_resolver(resolver);
        }
        transport
    }

    fn link(self) -> Bip6Link {
        let mut link = Bip6Link::new(self.interface, self.port)
            .share_wildcard_port(self.share_wildcard_port)
            .release_previous_bbmd(self.release_previous_bbmd);
        if let Some(foreign) = self.foreign_device {
            link = link.foreign_device(foreign);
        }
        if let Some(resolver) = self.resolver {
            link = link.bbmd_resolver(resolver);
        }
        link
    }

    fn node(&self) -> LinkNode<'static> {
        self.device_instance
            .map_or(LinkNode::silent(), LinkNode::device)
    }
}

fn configuration(transport: &Bip6Transport) -> String {
    format!(
        "{} {} {} {:?} {:?} {:?} {} {:?}",
        transport.interface,
        transport.port,
        transport.share_wildcard_port,
        transport.device_instance,
        transport.broadcast_scope,
        transport.foreign_device_config(),
        transport.release_previous_bbmd,
        transport.local_mac,
    )
}

fn foreign() -> Bip6ForeignDeviceConfig {
    Bip6ForeignDeviceConfig {
        bbmd: Bip6ForeignBbmd::Address(SocketAddrV6::new(Ipv6Addr::LOCALHOST, 47809, 0, 0)),
        ttl: 60,
    }
}

#[test]
fn the_spec_builds_the_transport_a_builder_builds() {
    let base = Settings::new;
    for (name, settings) in [
        ("defaults", base()),
        (
            "a device instance",
            Settings {
                device_instance: Some(1001),
                ..base()
            },
        ),
        (
            "a shared ephemeral port",
            Settings {
                port: 0,
                share_wildcard_port: true,
                ..base()
            },
        ),
        (
            "a foreign device",
            Settings {
                foreign_device: Some(foreign()),
                ..base()
            },
        ),
        (
            "a foreign device that releases",
            Settings {
                foreign_device: Some(foreign()),
                release_previous_bbmd: true,
                device_instance: Some(7),
                ..base()
            },
        ),
    ] {
        let node = settings.node();
        let by_hand = settings.clone().by_hand();
        let open = settings.link().open_now(node).expect(name);
        assert_eq!(
            configuration(&open.transport),
            configuration(&by_hand),
            "{name}"
        );
        assert!(open.handles.frame_tap.is_some(), "{name}");
        assert!(open.handles.bip.is_none(), "{name}");
    }
}

/// The instance is the node's: a node without one leaves the transport to
/// take a random VMAC at start, and one with a Device gives its instance.
#[test]
fn the_vmac_s_instance_is_the_node_s() {
    let open = |node| {
        Bip6Link::new(Ipv6Addr::LOCALHOST, 0)
            .open_now(node)
            .unwrap()
            .transport
            .device_instance
    };
    assert_eq!(open(LinkNode::silent()), None);
    assert_eq!(open(LinkNode::device(4_194_302)), Some(4_194_302));
}

#[test]
fn the_spec_keeps_the_resolver_it_is_given() {
    let resolver: Arc<dyn BbmdResolver> = Arc::new(SystemResolver);
    let settings = Settings {
        foreign_device: Some(foreign()),
        resolver: Some(Arc::clone(&resolver)),
        ..Settings::new()
    };
    let open = settings.link().open_now(LinkNode::silent()).unwrap();
    assert!(Arc::ptr_eq(&open.transport.bbmd_resolver, &resolver));
}

/// A release asked for without a registration would be accepted and then
/// do nothing, so the spec refuses it (#2886), before anything is built.
#[test]
fn a_release_without_a_registration_is_refused() {
    let link = Bip6Link::new(Ipv6Addr::LOCALHOST, 0).release_previous_bbmd(true);
    let validated = link.validate(LinkNode::silent()).unwrap_err();
    assert!(
        validated.to_string().contains("release_previous_bbmd"),
        "{validated}"
    );
    let opened = link.open_now(LinkNode::silent()).err().unwrap();
    assert_eq!(opened.to_string(), validated.to_string());
    // With a registration it is taken.
    assert!(
        Bip6Link::new(Ipv6Addr::LOCALHOST, 0)
            .foreign_device(foreign())
            .release_previous_bbmd(true)
            .validate(LinkNode::silent())
            .is_ok()
    );
}

#[test]
fn nothing_is_known_to_check_a_binding_against_before_start() {
    let link = Bip6Link::new(Ipv6Addr::LOCALHOST, 0);
    assert_eq!(link.binding_reference(), None);
    assert_eq!(
        Bip6Link::peer_mac(&Bip6Vmac::new([1, 2, 3])).as_slice(),
        [1, 2, 3]
    );
}
