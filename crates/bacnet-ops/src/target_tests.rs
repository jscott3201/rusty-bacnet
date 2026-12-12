use std::net::Ipv6Addr;

use bacnet_transport::bip::BipTransport;

use super::*;

/// The addresses an ambiguous-instance error names read back as targets
/// for the same station (#2560): bacnet-types writes them without knowing
/// the transport, so this pins the two crates to one syntax.
#[test]
fn ambiguous_device_candidates_read_back() {
    use bacnet_types::constructed::BACnetAddress;
    let at = |network_number, mac: &[u8]| BACnetAddress {
        network_number,
        mac_address: bacnet_types::MacAddr::from_slice(mac),
    };
    let candidates = vec![
        at(0, &[5]),
        at(0, &[0x40, 0xAB, 0xCD]),
        at(0, &[10, 0, 0, 1, 0xBA, 0xC0]),
        at(2, &[0x05]),
    ];
    let text = Error::AmbiguousDevice {
        instance: 9,
        candidates: candidates.clone().into(),
    }
    .to_string();
    let list = text
        .split_once("addresses: ")
        .and_then(|(_, rest)| rest.split_once("; "))
        .map(|(list, _)| list)
        .unwrap();
    let parsed: Vec<BACnetAddress> = list
        .split(", ")
        .map(|word| match parse_target(word) {
            Ok(Target::Mac(mac)) => at(0, &mac),
            Ok(Target::RoutedMac {
                dnet,
                mac,
                one_station: false,
            }) => at(dnet, &mac),
            other => panic!("{word} reads back as {other:?}"),
        })
        .collect();
    assert_eq!(parsed, candidates, "{text}");
}

/// Each MAC the guess writes prints as a target the CLI reads back: a
/// B/IPv6 VMAC as `bip6:0x……`, not as hex, which no target form takes, and
/// one octet as an MS/TP station, not as `07`, which reads as device 7
/// (#2926).
#[test]
fn macs_print_as_targets() {
    let text = |mac: &[u8]| MacText::guessed(mac).to_string();
    assert_eq!(text(&[10, 0, 0, 1, 0xBA, 0xC0]), "10.0.0.1:47808");
    assert_eq!(text(&[0x00, 0x04, 0xD2]), "bip6:0x0004D2");
    assert_eq!(text(&[7]), "mstp:7");
    for mac in [
        vec![10, 0, 0, 1, 0xBA, 0xC0],
        vec![0x40, 0xAB, 0xCD],
        vec![7],
    ] {
        match parse_target(&text(&mac)) {
            Ok(Target::Mac(parsed)) => assert_eq!(parsed, mac),
            _ => panic!("{} does not read back", text(&mac)),
        }
    }
}

/// Whatever the link and the length, the one MAC form (#2926) reads back
/// as the same octets or is refused: never as another station or a device
/// instance.
#[test]
fn every_mac_text_reads_back_or_is_refused() {
    let links = [
        None,
        Some(DataLink::Bip),
        Some(DataLink::Bip6),
        Some(DataLink::Mstp),
        Some(DataLink::Sc),
        Some(DataLink::Ethernet),
        Some(DataLink::Loopback),
    ];
    for link in links {
        for length in 0..=19u8 {
            // Octets whose hex is all decimal digits, which `dnet:instance`
            // could take, and others.
            for first in [0x00u8, 0x05, 0x12, 0x40, 0xFF] {
                let mac: Vec<u8> = (0..length).map(|i| first.wrapping_add(i)).collect();
                for text in [MacText::new(link, &mac), MacText::guessed(&mac)] {
                    let text = text.to_string();
                    match parse_target(&text) {
                        Ok(Target::Mac(parsed)) => assert_eq!(parsed, mac, "{link:?} {text}"),
                        Ok(other) => panic!("{link:?} {mac:02X?} as {text} reads as {other:?}"),
                        Err(_) => {}
                    }
                }
            }
        }
    }
}

fn mac(target: Result<Target, String>) -> Vec<u8> {
    match target {
        Ok(Target::Mac(mac)) => mac,
        Ok(_) => panic!("expected a MAC target"),
        Err(e) => panic!("expected a MAC target, got {e}"),
    }
}

fn bip6_address(target: Result<Target, String>) -> SocketAddrV6 {
    match target {
        Ok(Target::Bip6(peer)) => peer,
        Ok(_) => panic!("expected a B/IPv6 address target"),
        Err(e) => panic!("expected a B/IPv6 address target, got {e}"),
    }
}

#[test]
fn test_ip_to_bip_mac() {
    let mac = ip_to_bip_mac(Ipv4Addr::new(192, 168, 1, 100), 47808);
    assert_eq!(mac, vec![192, 168, 1, 100, 0xBA, 0xC0]);
}

#[test]
fn test_parse_target_ip_no_port() {
    assert_eq!(
        mac(parse_target("192.168.1.100")),
        vec![192, 168, 1, 100, 0xBA, 0xC0]
    );
}

#[test]
fn test_parse_target_ip_with_port() {
    assert_eq!(
        mac(parse_target("10.0.1.100:47809")),
        vec![10, 0, 1, 100, 0xBA, 0xC1]
    );
}

#[test]
fn test_parse_target_instance() {
    let target = parse_target("1234").unwrap();
    match target {
        Target::Instance(id) => assert_eq!(id, 1234),
        _ => panic!("expected Instance target"),
    }
}

#[test]
fn routed_targets_name_a_network_and_an_instance_or_a_mac() {
    assert_eq!(
        parse_target("2:1234"),
        Ok(Target::Routed {
            dnet: 2,
            instance: 1234
        })
    );
    assert_eq!(
        parse_target("5:0x05"),
        Ok(Target::RoutedMac {
            dnet: 5,
            mac: vec![5],
            one_station: false
        })
    );
    assert_eq!(
        parse_target("7:0X020000000001"),
        Ok(Target::RoutedMac {
            dnet: 7,
            mac: vec![2, 0, 0, 0, 0, 1],
            one_station: false
        })
    );
    for bad in ["0:1234", "65535:1234", "0:0x05", "65535:0x05"] {
        let error = parse_target(bad).unwrap_err();
        assert!(error.contains("expected 1 to 65534"), "{bad}: {error}");
    }
    for bad in ["2:0x", "2:0x5", "2:0xZZ"] {
        let error = parse_target(bad).unwrap_err();
        assert!(
            error.contains("invalid MAC in routed target"),
            "{bad}: {error}"
        );
    }
}

/// A BACnet/SC VMAC (or any 6-octet MAC) is written as hex octets; the
/// `ip:port` spelling of the same six octets still parses.
#[test]
fn six_hex_octets_are_a_mac() {
    let vmac = vec![2, 0, 0, 0, 0, 1];
    for text in ["02:00:00:00:00:01", "02-00-00-00-00-01", "020000000001"] {
        assert_eq!(mac(parse_target(text)), vmac, "{text}");
    }
    assert_eq!(mac(parse_target("2.0.0.0:1")), vmac);
    // Mixed or short groups are not a MAC.
    for text in ["02:00:00:00:00", "2:0:0:0:0:1", "02:00-00:00:00:01"] {
        assert!(parse_target(text).is_err(), "{text}");
    }
    // Nor is a signed pair, which `u8::from_str_radix` read as 0x0F (#2926),
    // nor a multi-byte character where a digit goes.
    for text in [
        "+f:00:00:00:00:00",
        "+f-00-00-00-00-00",
        "00:00:00:00:00:+f",
        "+f0000000000",
        "é:00:00:00:00:0",
        "0é0000000000",
    ] {
        assert!(parse_target(text).is_err(), "{text}");
    }
}

#[test]
fn addresses_format_per_transport_and_read_back() {
    assert_eq!(
        AddressStyle::Bip.format(&[10, 0, 0, 1, 0xBA, 0xC0]),
        "10.0.0.1:47808"
    );
    // A B/IPv6 MAC is the node's VMAC (Clause U.1.3).
    assert_eq!(AddressStyle::Bip6.format(&[0, 4, 0xD2]), "bip6:0x0004D2");
    let vmac = [2, 0, 0, 0, 0, 1];
    assert_eq!(AddressStyle::Hex.format(&vmac), "02:00:00:00:00:01");
    assert_eq!(mac(parse_target(&AddressStyle::Hex.format(&vmac))), vmac);
    // Six octets on a B/IPv6 link name no node: `0x` and hex, which the
    // grammar refuses (#2926; colon-separated before).
    assert_eq!(AddressStyle::Bip6.format(&vmac), "0x020000000001");
    // An Ethernet MAC is colon-separated hex, not `ip:port` (#2926).
    assert_eq!(AddressStyle::of_link(DataLink::Ethernet), AddressStyle::Hex);
    let bip = BipTransport::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST);
    assert_eq!(AddressStyle::of(&bip), AddressStyle::Bip);
}

/// A routed station as the TUI's tables, the capture and the one-shot
/// whois and subscribe show it parses back to the same station: B/IP,
/// MS/TP and SC MACs, and every network number a router can name. An
/// empty MAC names no station and gets no target form.
#[test]
fn routed_stations_read_back_as_the_same_target() {
    let stations: [(u16, &[u8], &str); 4] = [
        (2, &[0x7F, 0, 0, 1, 0xC3, 0x35], "2:0x7F000001C335"),
        (2, &[5], "2:0x05"),
        (1, &[0], "1:0x00"),
        (65534, &[0xAB, 0xCD, 0xEF, 1, 2, 3], "65534:0xABCDEF010203"),
    ];
    for (network, station, text) in stations {
        let shown = routed_station(network, station).unwrap();
        assert_eq!(shown, text);
        assert_eq!(
            parse_target(&shown),
            Ok(Target::RoutedMac {
                dnet: network,
                mac: station.to_vec(),
                one_station: false
            }),
            "{shown}"
        );
    }
    // An empty MAC is a broadcast on that network, not a station: it has
    // no target form, so nothing prints one as a station.
    assert_eq!(routed_station(2, &[]), None);
    assert!(parse_target("2:*").is_err());
    assert!(parse_target("2:0x").is_err());
}

#[test]
fn a_routed_device_is_located_by_its_station_and_router() {
    let router = [10, 0, 1, 1, 0xBA, 0xC0];
    assert_eq!(
        AddressStyle::Bip.locate(&router, Some((2, &[5]))),
        ("2:0x05".to_string(), Some("10.0.1.1:47808".to_string()))
    );
    assert_eq!(
        AddressStyle::Bip.locate(&router, None),
        ("10.0.1.1:47808".to_string(), None)
    );
}

#[test]
fn test_parse_target_invalid() {
    assert!(parse_target("not-a-target").is_err());
}

/// A B/IPv6 node is named by its VMAC (Clause U.1.3): a device instance's
/// 22 bits, high octet first (Clause H.7.2), or any three octets.
#[test]
fn bip6_targets_name_a_vmac() {
    assert_eq!(mac(parse_target("bip6:1234")), [0x00, 0x04, 0xD2]);
    assert_eq!(mac(parse_target("bip6:0")), [0, 0, 0]);
    assert_eq!(mac(parse_target("bip6:4194303")), [0x3F, 0xFF, 0xFF]);
    assert_eq!(mac(parse_target("bip6:0x40ABCD")), [0x40, 0xAB, 0xCD]);
    assert_eq!(mac(parse_target("bip6:0x40abcd")), [0x40, 0xAB, 0xCD]);
    assert_eq!(mac(parse_target("bip6:0X40ABCD")), [0x40, 0xAB, 0xCD]);
}

/// What the CLI prints, it reads back.
#[test]
fn bip6_vmac_text_round_trips() {
    for vmac in [[0x00, 0x04, 0xD2], [0x40, 0xAB, 0xCD], [0x3F, 0xFF, 0xFF]] {
        let printed = AddressStyle::Bip6.format(&vmac);
        assert_eq!(mac(parse_target(&printed)), vmac, "{printed}");
    }
    assert_eq!(AddressStyle::Bip6.format(&[0, 4, 0xD2]), "bip6:0x0004D2");
}

#[test]
fn bip6_targets_refuse_bad_forms() {
    for target in [
        "bip6:4194304",
        "bip6:4294967295",
        "bip6:99999999999999999999",
    ] {
        let error = parse_target(target).err().unwrap();
        assert!(
            error.contains("must be in 0..=4194303"),
            "{target}: {error}"
        );
    }
    for target in [
        "bip6:",
        "bip6:-1",
        "bip6:12a",
        "bip6:0x",
        "bip6:0x0004D",
        "bip6:0x0004D2F",
        "bip6:0xGG0000",
    ] {
        let error = parse_target(target).err().unwrap();
        assert!(error.contains("bip6:0x<6 hex digits>"), "{target}: {error}");
    }
}

#[test]
fn bracketed_ipv6_is_an_address_to_resolve() {
    let peer = bip6_address(parse_target("[::1]:47808"));
    assert_eq!((*peer.ip(), peer.port()), (Ipv6Addr::LOCALHOST, 47808));
    let peer = bip6_address(parse_target("[fe80::1]"));
    assert_eq!(peer.ip().segments()[0], 0xfe80);
    assert_eq!(peer.port(), 0xBAC0, "the default port");
    let peer = bip6_address(parse_target("[fe80::1%3]:47809"));
    assert_eq!((peer.scope_id(), peer.port()), (3, 47809));
    for target in ["[::1", "[::1]:x", "[nope]:47808", "[::1]47808"] {
        let error = parse_target(target).err().unwrap();
        assert!(error.contains("[IPv6]:port"), "{target}: {error}");
    }
}

/// `[ip]:port` becomes the VMAC of the node there, asked once with a
/// unicast Virtual-Address-Resolution (Clause U.5). Both ends have a device
/// instance: a random VMAC would need a multicast probe at start, which
/// Linux loopback can't carry.
#[tokio::test]
async fn a_bip6_address_resolves_to_the_vmac_of_the_node_there() {
    let mut server = Bip6Transport::new(Ipv6Addr::LOCALHOST, 0, Some(1234));
    let mut client = Bip6Transport::new(Ipv6Addr::LOCALHOST, 0, Some(4321));
    let _server_rx = server.start().await.unwrap();
    let _client_rx = client.start().await.unwrap();
    let server_address = server.local_address().unwrap();

    let vmac = bip6_vmac(&client, server_address).await.unwrap();
    assert_eq!(vmac, [0x00, 0x04, 0xD2]);
    let text = format!("[::1]:{}", server_address.port());
    assert_eq!(
        address_mac(&client, &text, "unused").await.unwrap(),
        [0x00, 0x04, 0xD2]
    );
    assert_eq!(
        address_mac(&client, "bip6:1234", "unused").await.unwrap(),
        [0x00, 0x04, 0xD2]
    );
    assert_eq!(
        address_mac(&client, "1234", "needs an address").await,
        Err("needs an address".to_string())
    );
    assert_eq!(
        address_mac(&client, "2:1234", "needs an address").await,
        Err("needs an address".to_string())
    );

    client.stop().await.unwrap();
    server.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn directed_ipv6_text_needs_a_unicast_peer_before_resolving_its_vmac() {
    let link = Bip6Transport::new(Ipv6Addr::LOCALHOST, 0, Some(1));
    for text in ["[::]:47808", "[ff02::1]:47808", "[::1]:0"] {
        let error = address_mac(&link, text, "local router address")
            .await
            .unwrap_err();
        assert!(error.contains("unicast IPv6 station"), "{error}");
    }
}

#[tokio::test]
async fn a_bip6_address_needs_the_bip6_transport() {
    let bip = BipTransport::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST);
    let peer = "[::1]:47808".parse().unwrap();
    let error = bip6_vmac(&bip, peer).await.unwrap_err();
    assert!(matches!(error, VmacLookup::NotBip6 { .. }), "{error:?}");
    assert!(error.to_string().ends_with(NEEDS_BIP6), "{error}");
    assert!(as_bip6(&bip).is_none());
}

/// A `bip6:` VMAC names a B/IPv6 node, so a command on another transport
/// refuses it up front, rather than hand B/IP a 3-octet MAC.
#[tokio::test]
async fn a_bip6_vmac_needs_the_bip6_transport() {
    let bip = BipTransport::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST);
    for target in ["bip6:1234", "bip6:0x40ABCD"] {
        let error = parse_target_on(&bip, target).err().unwrap();
        assert!(error.ends_with(NEEDS_BIP6), "{error}");
        // No front end's flag or keyword: each adds its own hint.
        assert!(
            !error.contains("--") && !error.contains("transport="),
            "{error}"
        );
        let error = address_mac(&bip, target, "unused").await.unwrap_err();
        assert!(error.ends_with(NEEDS_BIP6), "{error}");
    }
    // Other forms parse on B/IP as before.
    assert_eq!(
        mac(parse_target_on(&bip, "10.0.0.1")),
        [10, 0, 0, 1, 0xBA, 0xC0]
    );
    // And B/IPv6, whose MACs are 3-octet VMACs, refuses a 6-octet one.
    let bip6 = Bip6Transport::new(Ipv6Addr::LOCALHOST, 0, Some(1));
    let error = parse_target_on(&bip6, "02:00:00:00:00:01").unwrap_err();
    assert!(error.contains("3-octet VMAC"), "{error}");
    assert_eq!(AddressStyle::of(&bip6), AddressStyle::Bip6);
}

/// An MS/TP station is `mstp:N`, decimal or `0x` and one or two hex
/// digits, 0 to 254; 255 is the broadcast address. What the CLI prints for
/// one, it reads back.
#[test]
fn mstp_targets_name_a_station() {
    assert_eq!(mac(parse_target("mstp:5")), [5]);
    assert_eq!(mac(parse_target("mstp:0")), [0]);
    assert_eq!(mac(parse_target("mstp:254")), [254]);
    assert_eq!(mac(parse_target("mstp:0x7F")), [0x7F]);
    assert_eq!(mac(parse_target("mstp:0Xfe")), [0xFE]);
    assert_eq!(mac(parse_target("mstp:0x05")), [5]);
    assert_eq!(mac(parse_target("mstp:0x5")), [5]);
    assert_eq!(mac(parse_target("mstp:0xa")), [0x0A]);
    for bad in [
        "mstp:+5",
        "mstp:0x+5",
        "mstp: 5",
        "mstp:255",
        "mstp:0xFF",
        "mstp:256",
        "mstp:",
        "mstp:-1",
        "mstp:0x",
        "mstp:x",
        "mstp:0xff",
        // At most two digits after `0x` (#2926): the integer parser took
        // any run of digits with leading zeros.
        "mstp:0x005",
        "mstp:0x0000FE",
        "mstp:0xg",
        "mstp:0x+",
        "mstp:0x 5",
        "mstp:0x 05",
        "mstp:0xé",
        "mstp:0xé5",
    ] {
        let error = parse_target(bad).unwrap_err();
        assert!(error.contains("expected 0 to 254"), "{bad}: {error}");
    }
    for station in [0u8, 7, 127, 254] {
        let printed = AddressStyle::Mstp.format(&[station]);
        assert_eq!(printed, format!("mstp:{station}"));
        assert_eq!(mac(parse_target(&printed)), [station]);
    }
    // A wider MAC on an MS/TP style is shown as hex, never as a station,
    // and in a form the grammar refuses: `01:02` read as network 1's
    // device 2, and `07` as device 7, before #2926.
    assert_eq!(AddressStyle::Mstp.format(&[1, 2]), "0x0102");
    assert_eq!(AddressStyle::Bip.format(&[7]), "0x07");
    for text in ["0x0102", "0x07"] {
        assert!(parse_target(text).is_err(), "{text}");
    }
}

/// `mstp:` targets need the MS/TP transport, and MS/TP takes only them as
/// MACs (device instances and routed targets as anywhere).
#[test]
fn mstp_targets_need_the_mstp_transport() {
    let bip = BipTransport::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST);
    let error = parse_target_on(&bip, "mstp:5").unwrap_err();
    assert!(
        error.ends_with(NEEDS_MSTP) && !error.contains("--"),
        "{error}"
    );
    assert!(!is_mstp(&bip));

    let (serial, _peer) = bacnet_transport::mstp::LoopbackSerial::pair();
    let mstp = bacnet_transport::mstp::MstpTransport::new(
        serial,
        bacnet_transport::mstp::MstpConfig {
            this_station: 3,
            ..Default::default()
        },
    );
    assert!(is_mstp(&mstp));
    assert_eq!(AddressStyle::of(&mstp), AddressStyle::Mstp);
    assert_eq!(mac(parse_target_on(&mstp, "mstp:5")), [5]);
    for wide in ["10.0.0.1", "02:00:00:00:00:01"] {
        let error = parse_target_on(&mstp, wide).unwrap_err();
        assert!(error.contains("addressed by mstp:N"), "{wide}: {error}");
    }
    assert!(parse_target_on(&mstp, "bip6:5").is_err());
    assert_eq!(parse_target_on(&mstp, "1234"), Ok(Target::Instance(1234)));
    assert_eq!(
        parse_target_on(&mstp, "2:0x05"),
        Ok(Target::RoutedMac {
            dnet: 2,
            mac: vec![5],
            one_station: false
        })
    );
}

/// The B/IP and BACnet/SC forms of each MAC length.
#[test]
fn mac_text_is_pinned_for_both_link_kinds() {
    let cases: [(&[u8], &str, &str); 5] = [
        (&[], "", ""),
        (&[7], "0x07", "0x07"),
        (&[0x00, 0x04, 0xD2], "0x0004D2", "0x0004D2"),
        (
            &[10, 0, 0, 1, 0xBA, 0xC0],
            "10.0.0.1:47808",
            "0a:00:00:01:ba:c0",
        ),
        (&[2, 0, 0, 0, 0, 1], "2.0.0.0:1", "02:00:00:00:00:01"),
    ];
    for (mac, bip, sc) in cases {
        assert_eq!(AddressStyle::Bip.format(mac), bip);
        assert_eq!(AddressStyle::Hex.format(mac), sc);
    }
}

/// The target grammar follows the link under a wrapper, not the wrapper's
/// type: a mixed-transport `AnyTransport` holding each link answers as the
/// bare link does (#2560).
#[tokio::test]
async fn the_grammar_sees_through_the_mixed_transport() {
    use bacnet_transport::any::AnyTransport;

    let bip6: AnyTransport = Bip6Transport::new(Ipv6Addr::LOCALHOST, 0, Some(1)).into();
    assert_eq!(AddressStyle::of(&bip6), AddressStyle::Bip6);
    assert!(as_bip6(&bip6).is_some());
    assert_eq!(mac(parse_target_on(&bip6, "bip6:1234")), [0x00, 0x04, 0xD2]);
    let error = parse_target_on(&bip6, "02:00:00:00:00:01").unwrap_err();
    assert!(error.contains("3-octet VMAC"), "{error}");

    let bip: AnyTransport = BipTransport::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST).into();
    assert_eq!(AddressStyle::of(&bip), AddressStyle::Bip);
    assert!(as_bip6(&bip).is_none());
    assert!(!is_mstp(&bip));
    let peer = "[::1]:47808".parse().unwrap();
    assert!(
        bip6_vmac(&bip, peer)
            .await
            .unwrap_err()
            .to_string()
            .ends_with(NEEDS_BIP6)
    );

    let (serial, _peer) = bacnet_transport::mstp::LoopbackSerial::pair();
    let mstp = bacnet_transport::mstp::MstpTransport::new(serial, Default::default());
    let mstp: AnyTransport = mstp.into();
    assert!(is_mstp(&mstp));
    assert_eq!(AddressStyle::of(&mstp), AddressStyle::Mstp);
    assert_eq!(mac(parse_target_on(&mstp, "mstp:5")), [5]);
}

/// A one-octet MAC is not an MS/TP link: the kind decides, so a loopback
/// link with a one-octet MAC is not MS/TP (#2560).
#[test]
fn mstp_is_the_kind_not_the_mac_length() {
    let (one_octet, _peer) = bacnet_transport::loopback::LoopbackTransport::pair(vec![1], vec![2]);
    assert!(!is_mstp(&one_octet));
    assert_eq!(AddressStyle::of(&one_octet), AddressStyle::Bip);
}

/// The shared test transport reports the link it stands in front of, and a
/// link a test sets (#2560).
#[test]
fn the_test_transport_forwards_and_sets_the_kind() {
    use bacnet_transport::test_transport::TestTransport;
    use bacnet_types::data_link::DataLink;

    let bip6 = Bip6Transport::new(Ipv6Addr::LOCALHOST, 0, Some(1));
    let wrapped = TestTransport::builder().inner(bip6).build();
    assert_eq!(AddressStyle::of(&wrapped), AddressStyle::Bip6);
    assert!(as_bip6(&wrapped).is_some());

    let set = TestTransport::builder().data_link(DataLink::Mstp).build();
    assert!(is_mstp(&set));
    assert!(as_bip6(&set).is_none());
}

/// The suffix is read for the MACs the mark lifts, with the mark set, and
/// every one of them reads back from `routed_target`.
#[test]
fn the_one_station_suffix_marks_a_lifted_mac() {
    let cases: [(&str, u16, &[u8]); 4] = [
        ("5:0xFF:one-station", 5, &[0xFF]),
        ("9:0x0012:one-station", 9, &[0x00, 0x12]),
        ("9:0xFF07:one-station", 9, &[0xFF, 0x07]),
        ("9:0X00FF:one-station", 9, &[0x00, 0xFF]),
    ];
    for (text, dnet, mac) in cases {
        assert_eq!(
            parse_target(text),
            Ok(Target::RoutedMac {
                dnet,
                mac: mac.to_vec(),
                one_station: true
            }),
            "{text}"
        );
        // One spelling: upper-case hex, lower-case suffix.
        let written = routed_target(dnet, mac, true).unwrap();
        assert_eq!(
            written.to_ascii_uppercase(),
            text.replace("0X", "0x").to_ascii_uppercase()
        );
        assert_eq!(parse_target(&written).unwrap(), parse_target(text).unwrap());
    }
    // Without the suffix the same text parses unmarked: it is the
    // address, and the address constructors refuse it.
    assert_eq!(
        parse_target("5:0xFF"),
        Ok(Target::RoutedMac {
            dnet: 5,
            mac: vec![0xFF],
            one_station: false
        })
    );
    assert_eq!(routed_target(5, &[0xFF], false).unwrap(), "5:0xFF");
}

/// The suffix lifts nothing, so it is refused, with the reason: an
/// ordinary station, the forms no mark lifts, a device instance, another
/// suffix. Each refusal names the suffix and why.
#[test]
fn the_one_station_suffix_is_refused_where_it_lifts_nothing() {
    let nothing = [
        ("5:0x05:one-station", "an ordinary station"),
        ("5:0x00:one-station", "an ordinary station"),
        ("5:0x0100:one-station", "an ordinary station"),
        ("5:0x7F000001C335:one-station", "an ordinary station"),
        (
            "5:0x0000:one-station",
            "LonTalk broadcast to the whole domain",
        ),
        ("5:0xFFFF:one-station", "LonTalk group 255"),
        ("5:0xFFFFFF:one-station", "VMAC 0xFFFFFF"),
        (
            "5:0xFFFFFFFFBAC0:one-station",
            "a broadcast on every six-octet link",
        ),
    ];
    for (text, why) in nothing {
        let error = parse_target(text).unwrap_err();
        assert!(
            error.contains("':one-station' lifts nothing"),
            "{text}: {error}"
        );
        assert!(error.contains(why), "{text}: {error}");
    }
    // Network 0 and 65535 are no network of a station's, with or without it.
    for text in ["0:0xFF:one-station", "65535:0xFF:one-station"] {
        let error = parse_target(text).unwrap_err();
        assert!(error.contains("expected 1 to 65534"), "{text}: {error}");
    }
    // A device instance has no such form; its address does.
    let error = parse_target("5:1234:one-station").unwrap_err();
    assert!(error.contains("not a device instance"), "{error}");
    assert!(error.contains("5:0xMAC:one-station"), "{error}");
    // Any other third field, a stray one on an address or a repeat.
    for text in [
        "5:0xFF:One-Station",
        "5:0xFF:one_station",
        "5:0xFF:arcnet",
        "5:0xFF:",
        "5:0xFF:one-station:one-station",
    ] {
        let error = parse_target(text).unwrap_err();
        assert!(error.contains("invalid suffix"), "{text}: {error}");
        assert!(error.contains(":one-station"), "{text}: {error}");
    }
    // Local forms never take it: an IP, mstp:, bip6: and six octets.
    for text in [
        "10.0.0.1:47808:one-station",
        "mstp:5:one-station",
        "bip6:0x0004D2:one-station",
        "02:00:00:00:00:01:one-station",
        "1234:one-station",
    ] {
        assert!(parse_target(text).is_err(), "{text}");
    }
}
