//! The trait as a builder uses it: generic over the link, with a future
//! that is `Send`; and the two types that hold no link settings,
//! [`LinkNode`] and [`Prebuilt`].

use std::net::Ipv4Addr;

use bacnet_types::MacAddr;

use super::*;
use crate::loopback::LoopbackTransport;
use crate::mstp::LoopbackSerial;
use crate::sc::LoopbackWebSocket;

fn loopback() -> LoopbackTransport {
    LoopbackTransport::pair(vec![1], vec![2]).0
}

/// What a builder generic over the link does: fill the node from a port
/// list it holds, check, then open on another task. The future borrows
/// nothing of the node, so the list can be a local.
async fn build<L: LinkSpec + 'static>(link: L, instance: u32) -> Result<LinkHandles, Error>
where
    L::Transport: Send,
{
    let opening = {
        // The SC link's own VMAC; the other links don't read it.
        let ports = vec![MacAddr::from_slice(&[2, 0, 0, 0, 0, 1])];
        let node = LinkNode::device(instance)
            .with_device_uuid([0x42; 16])
            .with_sc_port_macs(&ports);
        link.validate(node)?;
        link.open(node)
    };
    let open = tokio::spawn(opening).await.expect("the open task ran")?;
    Ok(open.handles)
}

#[tokio::test]
async fn one_generic_builder_opens_every_link() {
    let instance = 7;
    let bip = BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST);
    assert!(build(bip, instance).await.unwrap().bip.is_some());
    let mstp = MstpLink::new(LoopbackSerial::pair().0, 3);
    assert!(build(mstp, instance).await.unwrap().mstp.is_some());
    let sc = ScSocketLink::new(LoopbackWebSocket::pair().0, [2, 0, 0, 0, 0, 1], [0x42; 16]);
    assert!(build(sc, instance).await.unwrap().sc.is_some());
    let handles = build(Prebuilt::new(loopback()), instance).await.unwrap();
    assert!(handles.bip.is_none() && handles.frame_tap.is_none());
    #[cfg(feature = "ipv6")]
    {
        let bip6 = Bip6Link::new(std::net::Ipv6Addr::LOCALHOST, 0);
        assert!(build(bip6, instance).await.unwrap().frame_tap.is_some());
    }
}

/// A refusal reaches the generic builder from `validate`, and from `open`
/// when the builder skips `validate`.
#[tokio::test]
async fn open_makes_the_checks_validate_makes() {
    let wrong = LinkNode::device(7).with_device_uuid([0x43; 16]);
    let sc = || ScSocketLink::new(LoopbackWebSocket::pair().0, [2, 0, 0, 0, 0, 1], [0x42; 16]);
    let validated = sc().validate(wrong).unwrap_err();
    let opened = sc().open(wrong).await.err().unwrap();
    assert_eq!(opened.to_string(), validated.to_string());
}

#[test]
fn a_link_node_holds_what_it_is_given() {
    let silent = LinkNode::silent();
    assert_eq!(silent.device_instance(), None);
    assert_eq!(silent.device_uuid(), None);
    assert!(silent.sc_port_macs().is_empty());
    assert_eq!(LinkNode::default().device_instance(), None);

    let ports = [MacAddr::from_slice(&[1; 6])];
    let node = LinkNode::device(1001)
        .with_device_uuid([7; 16])
        .with_sc_port_macs(&ports);
    assert_eq!(node.device_instance(), Some(1001));
    assert_eq!(node.device_uuid(), Some([7; 16]));
    assert_eq!(node.sc_port_macs(), &ports);
    // A zero UUID is one the identity does not state.
    assert_eq!(node.with_device_uuid([0; 16]).device_uuid(), None);
}

#[test]
fn a_prebuilt_link_gives_back_its_transport_and_handles() {
    let link = Prebuilt::new(loopback());
    assert!(link.validate(LinkNode::silent()).is_ok());
    assert_eq!(link.binding_reference(), None);
    let open = link.open_now(LinkNode::silent()).unwrap();
    assert_eq!(open.transport.local_mac(), [1]);
    assert!(open.handles.frame_tap.is_none());

    let handles = LinkHandles::default().with_frame_tap(crate::tap::FrameTap::new());
    let open = Prebuilt::new(loopback())
        .handles(handles)
        .open_now(LinkNode::device(1))
        .unwrap();
    assert!(open.handles.frame_tap.is_some());
    // Debug names the handles and prints nothing of the transport.
    let shown = format!("{open:?}");
    assert!(
        shown.starts_with("OpenLink { handles: LinkHandles {"),
        "{shown}"
    );
    let mac = MacAddr::from_slice(&[4, 5]);
    assert_eq!(Prebuilt::<LoopbackTransport>::peer_mac(&mac), mac);
}

/// A mapped link is its inner link but for the transport's type: the same
/// refusals, peers and kind, and the inner link's handles around the
/// wrapped transport. Its future is `Send` and borrows nothing of the node.
#[tokio::test]
async fn a_mapped_link_wraps_the_transport_and_keeps_the_rest() {
    use crate::any::AnyTransport;
    use bacnet_types::data_link::DataLink;

    let bip = BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST);
    let reference = bip.binding_reference();
    let mapped = Mapped::new(bip, AnyTransport::from);
    assert_eq!(mapped.binding_reference(), reference);
    assert_eq!(mapped.data_link(), Some(DataLink::Bip));
    let handles = build(mapped, 7).await.unwrap();
    assert!(handles.bip.is_some() && handles.frame_tap.is_some());

    let bip = BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST);
    let open = Mapped::new(bip, AnyTransport::from)
        .open(LinkNode::silent())
        .await
        .unwrap();
    assert!(matches!(open.transport, AnyTransport::Bip(_)));

    // The inner link's refusal, from `validate` and from `open` alike.
    let wrong = LinkNode::device(7).with_device_uuid([0x43; 16]);
    let sc = || {
        let sc = ScSocketLink::new(LoopbackWebSocket::pair().0, [2, 0, 0, 0, 0, 1], [0x42; 16]);
        Mapped::new(sc, |transport| transport)
    };
    let validated = sc().validate(wrong).unwrap_err();
    let opened = sc().open(wrong).await.err().unwrap();
    assert_eq!(opened.to_string(), validated.to_string());
}

/// Each spec names the kind of link its transport will report, and a
/// prebuilt one asks the transport it holds.
#[test]
fn each_spec_names_its_kind_of_link() {
    use crate::port::TransportPort;
    use bacnet_types::data_link::DataLink;

    let bip = BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST);
    assert_eq!(bip.data_link(), Some(DataLink::Bip));
    let opened = bip.open_now(LinkNode::silent()).unwrap().transport;
    assert_eq!(opened.data_link(), Some(DataLink::Bip));

    let mstp = MstpLink::new(LoopbackSerial::pair().0, 3);
    assert_eq!(mstp.data_link(), Some(DataLink::Mstp));
    let opened = mstp.open_now(LinkNode::silent()).unwrap().transport;
    assert_eq!(opened.data_link(), Some(DataLink::Mstp));

    let sc = ScSocketLink::new(LoopbackWebSocket::pair().0, [2, 0, 0, 0, 0, 1], [0x42; 16]);
    assert_eq!(sc.data_link(), Some(DataLink::Sc));
    let opened = sc.open_now(LinkNode::silent()).unwrap().transport;
    assert_eq!(opened.data_link(), Some(DataLink::Sc));

    let transport = loopback();
    let kind = transport.data_link();
    assert_eq!(Prebuilt::new(transport).data_link(), kind);
    #[cfg(feature = "ipv6")]
    {
        let bip6 = Bip6Link::new(std::net::Ipv6Addr::LOCALHOST, 0);
        assert_eq!(bip6.data_link(), Some(DataLink::Bip6));
        let opened = bip6.open_now(LinkNode::silent()).unwrap().transport;
        assert_eq!(opened.data_link(), Some(DataLink::Bip6));
    }
}
