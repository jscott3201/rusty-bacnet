use super::*;

const SIX: [u8; 6] = [10, 0, 0, 1, 0xBA, 0xC0];
const VMAC: [u8; 3] = [0x00, 0x04, 0xD2];

/// Each link's form, and the fallback for a MAC its link doesn't have.
#[test]
fn each_link_writes_its_own_form() {
    let cases: [(Option<DataLink>, &[u8], &str); 16] = [
        (Some(DataLink::Bip), &SIX, "10.0.0.1:47808"),
        (Some(DataLink::Bip6), &VMAC, "bip6:0x0004D2"),
        (Some(DataLink::Mstp), &[5], "mstp:5"),
        (Some(DataLink::Mstp), &[0], "mstp:0"),
        (Some(DataLink::Sc), &SIX, "0a:00:00:01:ba:c0"),
        (Some(DataLink::Ethernet), &SIX, "0a:00:00:01:ba:c0"),
        // Another length than the link's: `0x` and hex, which the grammar
        // refuses.
        (Some(DataLink::Bip), &[5], "0x05"),
        (Some(DataLink::Bip), &VMAC, "0x0004D2"),
        (Some(DataLink::Bip6), &SIX, "0x0A000001BAC0"),
        (Some(DataLink::Mstp), &[0, 5], "0x0005"),
        (Some(DataLink::Sc), &[5], "0x05"),
        (Some(DataLink::Sc), &VMAC, "0x0004D2"),
        (Some(DataLink::Ethernet), &[5], "0x05"),
        // No link: no length names one, so no form is guessed.
        (None, &SIX, "0x0A000001BAC0"),
        (None, &VMAC, "0x0004D2"),
        (None, &[255], "0xFF"),
    ];
    for (link, mac, text) in cases {
        assert_eq!(MacText::new(link, mac).to_string(), text, "{link:?}");
    }
    for mac in [&SIX[..], &VMAC, &[5]] {
        assert_eq!(
            MacText::new(Some(DataLink::Loopback), mac).to_string(),
            MacText::new(None, mac).to_string()
        );
    }
    // Not `01:02`, which the grammar reads as network 1, device 2.
    assert_eq!(MacText::new(None, &[1, 2]).to_string(), "0x0102");
    for link in [None, Some(DataLink::Bip), Some(DataLink::Sc)] {
        assert_eq!(MacText::new(link, &[]).to_string(), "");
    }
    let long = [0xAB; 18];
    assert_eq!(
        MacText::new(Some(DataLink::Sc), &long).to_string(),
        format!("0x{}", "AB".repeat(18))
    );
}

/// An SC VMAC from a transport that doesn't name its link is never written
/// as a B/IP host; only the guess asked for by name does that.
#[test]
fn an_unknown_link_is_never_guessed() {
    let sc_vmac = [0x0A, 0x00, 0x00, 0x01, 0xBA, 0xC0];
    assert_eq!(MacText::new(None, &sc_vmac).to_string(), "0x0A000001BAC0");
    assert_eq!(
        MacText::new(Some(DataLink::Sc), &sc_vmac).to_string(),
        "0a:00:00:01:ba:c0"
    );
    let guesses: [(&[u8], &str); 6] = [
        (&SIX, "10.0.0.1:47808"),
        (&VMAC, "bip6:0x0004D2"),
        (&[5], "mstp:5"),
        (&[1, 2], "0x0102"),
        (&[0xAB; 7], "0xABABABABABABAB"),
        (&[], ""),
    ];
    for (mac, text) in guesses {
        assert_eq!(MacText::guessed(mac).to_string(), text);
    }
}

#[test]
fn a_station_is_its_network_and_upper_case_hex() {
    assert_eq!(StationText::new(5, &[0x0A]).to_string(), "5:0x0A");
    assert_eq!(StationText::new(0, &[0xFF]).to_string(), "0:0xFF");
    assert_eq!(
        StationText::new(65534, &SIX).to_string(),
        "65534:0x0A000001BAC0"
    );
    assert_eq!(StationText::new(9, &[]).to_string(), "9:0x");
}
