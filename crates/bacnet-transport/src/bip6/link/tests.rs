use super::*;

fn candidate(address: &str, index: u32) -> Candidate {
    Candidate {
        link: SelectedLink {
            address: address.parse().unwrap(),
            index,
        },
        prefix_length: Some(64),
        up: true,
        multicast: true,
        loopback: address == "::1",
    }
}

#[test]
fn auto_selects_unique_physical_link_and_prefers_unique_non_link_local() {
    let ula = candidate("fd12::1", 3);
    let entries = [candidate("::1", 1), candidate("fe80::1", 3), ula, ula];
    assert_eq!(select(Ipv6Addr::UNSPECIFIED, &entries).unwrap(), ula.link);
    assert_eq!(
        select("fe80::1".parse().unwrap(), &entries).unwrap().index,
        3
    );
}

#[test]
fn auto_and_explicit_reject_different_ambiguities_without_default_route_guessing() {
    let entries = [candidate("fd12::1", 3), candidate("fd12::2", 4)];
    assert!(select(Ipv6Addr::UNSPECIFIED, &entries).is_err());
    assert_eq!(
        select("fd12::2".parse().unwrap(), &entries).unwrap().index,
        4
    );
    assert!(
        select(
            "fd12::1".parse().unwrap(),
            &[entries[0], candidate("fd12::1", 4)]
        )
        .is_err()
    );
    assert!(
        select(
            Ipv6Addr::UNSPECIFIED,
            &[entries[0], candidate("fd12::2", 3)]
        )
        .is_err()
    );
    assert!(select("fd12::9".parse().unwrap(), &entries).is_err());
}

#[test]
fn only_link_local_retains_zone_and_loopback_is_an_explicit_or_last_choice() {
    let local = candidate("fe80::1", 3);
    assert_eq!(select(Ipv6Addr::UNSPECIFIED, &[local]).unwrap(), local.link);
    let mut loopback = candidate("::1", 1);
    loopback.multicast = false;
    assert_eq!(
        select(Ipv6Addr::UNSPECIFIED, &[loopback]).unwrap(),
        loopback.link
    );
    assert_eq!(
        select(Ipv6Addr::LOCALHOST, &[loopback, local]).unwrap(),
        loopback.link
    );
}

#[test]
fn unavailable_and_non_unicast_candidates_never_become_selected_identity() {
    let mut down = candidate("fd12::1", 3);
    down.up = false;
    let mut no_multicast = candidate("fd12::2", 4);
    no_multicast.multicast = false;
    for entry in [
        down,
        no_multicast,
        candidate("fd12::3", 0),
        candidate("::", 3),
        candidate("ff05::bac0", 3),
        candidate("::ffff:192.0.2.1", 3),
    ] {
        assert!(select(Ipv6Addr::UNSPECIFIED, &[entry]).is_err());
        assert!(select(entry.link.address, &[entry]).is_err());
    }
}

/// #2971: a source is on the link when it is link-local or inside the
/// prefix of an address on the selected interface. Another interface's
/// prefixes, a down address's, and a neighbouring subnet don't count. An
/// address the OS reports no prefix or a /128 for, as for many DHCPv6
/// leases, stands for its /64, or a duplicate VMAC next to it would be
/// invisible; loopback's /128 is only itself. A zero-length prefix, which no
/// mask means, is ignored and not read as "everything".
#[test]
fn the_selected_interfaces_prefixes_and_link_local_sources_are_on_the_link() {
    let mut narrow = candidate("2001:db8:0:5::1", 3);
    narrow.prefix_length = Some(72);
    let mut bare = candidate("2001:db8:0:6::1", 3);
    bare.prefix_length = None;
    let mut down = candidate("2001:db8:0:7::1", 3);
    down.up = false;
    let mut leased = candidate("2001:db8:0:8::1", 3);
    leased.prefix_length = Some(128);
    let mut zero = candidate("2001:db8:0:9::1", 3);
    zero.prefix_length = Some(0);
    let mut loopback = candidate("::1", 3);
    loopback.prefix_length = Some(128);
    let selected = candidate("fd12::1", 3);
    let entries = [
        selected,
        candidate("fe80::1", 3),
        narrow,
        bare,
        down,
        leased,
        zero,
        loopback,
        candidate("fd99::1", 4),
    ];
    let on_link = on_link(selected.link, &entries);
    let on = |source: &str| on_link.contains(source.parse().unwrap());
    for source in [
        "fd12::2",
        "fd12::ffff:ffff:ffff:ffff",
        "fe80::9",
        "2001:db8:0:5:00ff::2",
        "2001:db8:0:6::1",
        "2001:db8:0:6::2",
        "2001:db8:0:8::2",
        "2001:db8:0:8:ffff::2",
        "::1",
    ] {
        assert!(on(source), "{source}");
    }
    for source in [
        "fd12:0:0:1::2",
        "fd99::2",
        "2001:db8:0:5:0100::2",
        "2001:db8:1:6::2",
        "2001:db8:0:7::2",
        "2001:db8:1:8::2",
        "2001:db8:0:9::1",
        "2001:db8::1",
        "::2",
    ] {
        assert!(!on(source), "{source}");
    }
    assert!(OnLink::default().contains("fe80::1".parse().unwrap()));
    assert!(!OnLink::default().contains("fd12::2".parse().unwrap()));
    let everything = OnLink::new([("::".parse().unwrap(), 0)]);
    assert!(everything.contains("2001:db8::1".parse().unwrap()));
}
