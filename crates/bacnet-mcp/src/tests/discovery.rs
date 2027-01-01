//! Discovery's reach, network-paced Who-Is, cancellation, and an
//! Object_List read across several calls.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use super::{LAB, Lab};
use crate::Policy;
use crate::policy::{Caps, Rates};

/// The refusal reason of an error result, or `None` for a success.
fn reason(result: &Value) -> Option<String> {
    (result["isError"] == json!(true)).then(|| {
        result["structuredContent"]["reason"]
            .as_str()
            .unwrap_or("")
            .to_string()
    })
}

/// Without broad discovery a Who-Is must be narrow: a range of at most
/// 1000 instances. A near-full range is as broad as none.
#[tokio::test(start_paused = true)]
async fn a_wide_range_is_broad() {
    let mut lab = Lab::start(Policy::default()).await;
    lab.agent.initialize().await;
    for range in ["1-4194303", "0-4194302", "1000-2000"] {
        let result = lab
            .agent
            .call("bacnet_discover", json!({ "range": range, "wait_s": 1 }))
            .await;
        assert_eq!(
            reason(&result).as_deref(),
            Some("broad-discovery"),
            "{range}: {result}"
        );
    }
    assert!(lab.sends().is_empty(), "nothing was sent");
    let narrow = lab
        .agent
        .call(
            "bacnet_discover",
            json!({ "range": "1000-1999", "wait_s": 1 }),
        )
        .await;
    assert_eq!(reason(&narrow), None, "{narrow}");
    // A directed Who-Is without a range is broad, unless its address is a
    // device already discovered: an unknown address may be a broadcast.
    let known = lab
        .agent
        .call(
            "bacnet_discover",
            json!({ "scope": "directed", "address": "10.0.0.2:47808", "wait_s": 1 }),
        )
        .await;
    assert_eq!(reason(&known), None, "{known}");
    for address in ["10.0.0.9:47808", "10.0.0.255:47808"] {
        let unknown = lab
            .agent
            .call(
                "bacnet_discover",
                json!({ "scope": "directed", "address": address, "wait_s": 1 }),
            )
            .await;
        assert_eq!(
            reason(&unknown).as_deref(),
            Some("broad-discovery"),
            "{address}: {unknown}"
        );
    }
    lab.stop().await;
}

/// When the policy names its devices, a Who-Is asks only inside them,
/// broad discovery or not: a range outside, or none, is refused unsent.
#[tokio::test(start_paused = true)]
async fn a_who_is_stays_inside_the_policys_devices() {
    let policy = Policy {
        devices: Some(vec![(1000, 1300)]),
        broad_discovery: true,
        ..Policy::default()
    };
    let mut lab = Lab::start(policy).await;
    lab.agent.initialize().await;
    for args in [
        json!({ "range": "1000-1301" }),
        json!({ "range": "1-4194303" }),
        json!({}),
        json!({ "scope": "directed", "address": "10.0.0.1" }),
    ] {
        let result = lab.agent.call("bacnet_discover", args.clone()).await;
        assert_eq!(
            reason(&result).as_deref(),
            Some("device-not-allowed"),
            "{args}: {result}"
        );
    }
    assert!(lab.sends().is_empty(), "nothing was sent");
    let inside = lab
        .agent
        .call(
            "bacnet_discover",
            json!({ "range": "1200-1210", "wait_s": 1 }),
        )
        .await;
    assert_eq!(reason(&inside), None, "{inside}");
    let found: Vec<&Value> = inside["structuredContent"]["devices"]
        .as_array()
        .unwrap()
        .iter()
        .collect();
    assert!(
        found.iter().any(|d| d["instance"] == json!(LAB)),
        "{inside}"
    );
    lab.stop().await;
}

/// Broad Who-Is calls made at once are still one a minute.
#[tokio::test(start_paused = true)]
async fn parallel_broad_calls_are_one_a_minute() {
    let policy = Policy {
        broad_discovery: true,
        ..Policy::default()
    };
    let mut lab = Lab::start(policy).await;
    lab.agent.initialize().await;
    let mut ids = Vec::new();
    for _ in 0..4 {
        let call = json!({ "name": "bacnet_discover", "arguments": { "wait_s": 1 } });
        ids.push(lab.agent.post("tools/call", call).await);
    }
    let mut reasons = Vec::new();
    while reasons.len() < ids.len() {
        let reply = lab.agent.receive().await;
        if ids.contains(&reply["id"].as_u64().unwrap_or(0)) {
            reasons.push(reason(&reply["result"]));
        }
    }
    assert_eq!(
        reasons.iter().filter(|r| r.is_none()).count(),
        1,
        "{reasons:?}"
    );
    assert_eq!(
        reasons
            .iter()
            .filter(|r| r.as_deref() == Some("rate-limited"))
            .count(),
        3,
        "{reasons:?}"
    );
    assert_eq!(lab.sends().len(), 1, "one Who-Is went");
    lab.stop().await;
}

/// The destination network of each Who-Is broadcast one discover call
/// with `args` sends: `None` for a local broadcast.
async fn who_is_destinations(lab: &mut Lab, args: Value) -> Vec<Option<u16>> {
    use bacnet_encoding::apdu::Apdu;
    use bacnet_types::enums::UnconfirmedServiceChoice;
    let log = lab.inbox.sent();
    log.clear();
    let result = lab.agent.call("bacnet_discover", args.clone()).await;
    assert_eq!(reason(&result), None, "{args}: {result}");
    log.broadcasts()
        .into_iter()
        .filter(|frame| {
            matches!(frame.apdu(), Apdu::UnconfirmedRequest(request)
                if request.service_choice == UnconfirmedServiceChoice::WHO_IS)
        })
        .map(|frame| frame.decode_npdu().destination.map(|to| to.network))
        .collect()
}

/// The tool's default scope is a local broadcast (#2560): its Who-Is
/// names no destination network, so no router passes it on. Network and
/// global are the agent's explicit choices, sent to that network's number
/// and to every network's.
#[tokio::test(start_paused = true)]
async fn the_default_scope_is_a_local_broadcast_on_the_wire() {
    let policy = Policy {
        broad_discovery: true,
        ..Policy::default()
    };
    let mut lab = Lab::start(policy).await;
    lab.agent.initialize().await;
    let narrow = json!({ "range": "1000-1999", "wait_s": 1 });
    assert_eq!(who_is_destinations(&mut lab, narrow).await, [None]);
    let remote = json!({ "scope": "network", "network": 5, "range": "1-5", "wait_s": 1 });
    assert_eq!(who_is_destinations(&mut lab, remote).await, [Some(5)]);
    let every = json!({ "scope": "global", "range": "1-5", "wait_s": 1 });
    assert_eq!(who_is_destinations(&mut lab, every).await, [Some(0xFFFF)]);
    lab.stop().await;
}

/// On B/IP a directed Who-Is goes to one device's own address, by the rule
/// a BBMD survey's addresses pass (#2969): a broadcast, multicast,
/// unspecified or own address is refused, a range given or not, though a
/// device was discovered there, with nothing sent or charged and the
/// minute's broad Who-Is still to be had. Another address is asked.
#[tokio::test]
async fn a_directed_who_is_goes_to_one_devices_address() {
    use super::bbmd::serve;
    use bacnet_client::client::BACnetClient;
    use bacnet_tool::bbmd::{address_of, mac};
    use bacnet_transport::tap::{TapDirection, TapPeer};
    use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
    use std::sync::Arc;

    let client = Arc::new(
        BACnetClient::bip_builder()
            .interface(Ipv4Addr::LOCALHOST)
            .port(0)
            .broadcast_address(Ipv4Addr::new(127, 0, 0, 255))
            .build()
            .await
            .unwrap(),
    );
    let mut tap = client.transport().frame_tap().subscribe();
    // Where each APDU since the last look went. The client's own question
    // for its network's number is a network message.
    let mut asked = || {
        std::iter::from_fn(|| tap.try_recv())
            .filter(|frame| frame.direction == TapDirection::Outbound)
            .filter(|frame| {
                let npdu = bacnet_encoding::npdu::decode_npdu(frame.bytes.slice(4..)).unwrap();
                !npdu.is_network_message()
            })
            .map(|frame| frame.peer)
            .collect::<Vec<_>>()
    };
    let policy = Policy {
        broad_discovery: true,
        ..Policy::default()
    };
    let mut agent = serve(&client, policy);
    agent.initialize().await;
    let own = address_of(client.local_mac()).unwrap();
    // A device that claims the subnet's broadcast address is known there.
    let subnet = SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 255), 47808);
    client.add_device(77, &mac(subnet)).await.unwrap();

    for (address, why) in [
        (subnet.to_string(), "directed-broadcast"),
        ("127.0.0.255:47809".into(), "directed-broadcast"),
        ("255.255.255.255:47808".into(), "(broadcast)"),
        ("224.0.0.1:47808".into(), "multicast"),
        ("0.0.0.0:47808".into(), "unspecified"),
        (own.to_string(), "own-address"),
    ] {
        for range in [None, Some("70-80")] {
            let mut args = json!({ "scope": "directed", "address": address, "wait_s": 1 });
            if let Some(range) = range {
                args["range"] = json!(range);
            }
            let result = agent.call("bacnet_discover", args).await;
            let body = &result["structuredContent"];
            assert_eq!(body["error"], json!("invalid-argument"), "{result}");
            assert_eq!(body["field"], json!("address"), "{result}");
            assert!(body["message"].as_str().unwrap().contains(why), "{result}");
            assert_eq!(body["cost"]["requests"], json!(0), "{result}");
        }
    }
    assert_eq!(asked(), [], "every refusal sends nothing");

    // One address, and unknown: broad without a range, and the minute's one
    // is still there to take.
    let peer = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let peer: SocketAddr = peer.local_addr().unwrap();
    let args = json!({ "scope": "directed", "address": peer.to_string(), "wait_s": 1 });
    let result = agent.call("bacnet_discover", args).await;
    assert_eq!(result["isError"], json!(false), "{result}");
    assert_eq!(asked(), [TapPeer::Udp(peer)]);
}

/// Another link's addresses are no IP addresses, so that rule leaves them
/// alone: an MS/TP station is asked, and so is a BACnet/SC VMAC that would
/// read as a multicast address and port.
#[tokio::test(start_paused = true)]
async fn a_directed_who_is_on_another_link_takes_any_station() {
    use bacnet_client::client::BACnetClient;
    use bacnet_transport::test_transport::TestTransport;
    use bacnet_types::data_link::DataLink;

    let vmac = [0xE0, 0, 0, 1, 0xBA, 0xC0];
    for (link, own, address, station) in [
        (DataLink::Mstp, &[3][..], "mstp:5", &[5][..]),
        (
            DataLink::Sc,
            &[2, 0, 0, 0, 0, 1],
            "E0:00:00:01:BA:C0",
            &vmac,
        ),
    ] {
        let transport = TestTransport::builder()
            .data_link(link)
            .local_mac(own)
            .build();
        let log = transport.sent();
        let client = BACnetClient::generic_builder()
            .transport(transport)
            .build()
            .await
            .unwrap();
        let mut agent = super::bbmd::serve(&std::sync::Arc::new(client), Policy::default());
        agent.initialize().await;
        let args = json!({ "scope": "directed", "address": address, "range": "1-5", "wait_s": 1 });
        let result = agent.call("bacnet_discover", args).await;
        assert_eq!(reason(&result), None, "{address}: {result}");
        let asked = log.unicasts();
        assert_eq!(asked.len(), 1, "{address}");
        assert_eq!(&asked[0].mac[..], station, "{address}");
    }
}

/// A network outside 1 to 65534 is refused before anything is charged.
#[tokio::test(start_paused = true)]
async fn a_network_number_is_checked_first() {
    let mut lab = Lab::start(Policy::default()).await;
    lab.agent.initialize().await;
    for network in [0, 65535, 70000] {
        let args = json!({ "scope": "network", "network": network, "range": "1-5" });
        let result = lab.agent.call("bacnet_discover", args).await;
        let body = &result["structuredContent"];
        assert_eq!(body["field"], json!("network"), "{network}: {result}");
        assert_eq!(body["cost"]["requests"], json!(0));
    }
    assert!(lab.sends().is_empty());
    lab.stop().await;
}

/// A Who-Is to a network the policy marks slow takes that network's slot,
/// so it is paced with the network's other requests.
#[tokio::test(start_paused = true)]
async fn a_network_who_is_is_paced_by_its_network() {
    let policy = Policy {
        slow_networks: [2001].into(),
        rates: Rates {
            global: 100,
            principal: 1000,
            burst: 1000,
            ..Rates::default()
        },
        ..Policy::default()
    };
    let mut lab = Lab::start(policy).await;
    lab.agent.initialize().await;
    let mut ids = Vec::new();
    for _ in 0..4 {
        let args = json!({ "scope": "network", "network": 2001, "range": "1-5", "wait_s": 1 });
        let call = json!({ "name": "bacnet_discover", "arguments": args });
        ids.push(lab.agent.post("tools/call", call).await);
    }
    let mut answered = 0;
    while answered < ids.len() {
        let reply = lab.agent.receive().await;
        if ids.contains(&reply["id"].as_u64().unwrap_or(0)) {
            answered += 1;
        }
    }
    let mut sends: Vec<Instant> = lab.sends().iter().map(|(at, _)| *at).collect();
    sends.sort();
    assert_eq!(sends.len(), 4);
    for pair in sends.windows(2) {
        assert!(pair[1] - pair[0] >= Duration::from_millis(500), "{sends:?}");
    }
    lab.stop().await;
}

/// A cancelled call stops: the requests still to go are never sent.
#[tokio::test(start_paused = true)]
async fn a_cancelled_call_stops_sending() {
    let mut lab = Lab::start_with(Policy::default(), Duration::from_millis(500)).await;
    lab.agent.initialize().await;
    let reads: Vec<Value> = (0..10).map(|_| json!({ "object": "ai:1" })).collect();
    let args = json!({ "device": "1201", "reads": reads });
    let id = lab
        .agent
        .post(
            "tools/call",
            json!({ "name": "bacnet_read", "arguments": args }),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    lab.agent
        .send(
            json!({ "jsonrpc": "2.0", "method": "notifications/cancelled",
                      "params": { "requestId": id, "reason": "test" } }),
        )
        .await;
    tokio::time::sleep(Duration::from_secs(20)).await;
    let sent = lab.sends().len();
    assert!(sent <= 3, "{sent} requests went after the cancel");
    lab.stop().await;
}

/// A device that can only send its Object_List element by element, with
/// more elements than one call's budget reads: each call goes on where
/// the last stopped, and every element is read once.
#[tokio::test(start_paused = true)]
async fn a_long_indexed_object_list_resumes() {
    let policy = Policy {
        rates: Rates {
            global: 1000,
            network: 1000,
            principal: 1000,
            burst: 1000,
            ..Rates::default()
        },
        caps: Caps {
            budget: Duration::from_secs(2),
            ..Caps::default()
        },
        ..Policy::default()
    };
    let mut lab = Lab::start_lab(policy, Duration::from_millis(50), 150, true).await;
    lab.agent.initialize().await;
    let mut cursor = Value::Null;
    let mut calls = 0;
    let listed = loop {
        calls += 1;
        let mut args = json!({ "device": "1201", "types": ["analog-input"] });
        if !cursor.is_null() {
            args["cursor"] = cursor.clone();
        }
        let result = lab.agent.call("bacnet_list_objects", args).await;
        assert_eq!(result["isError"], json!(false), "{result}");
        let body = result["structuredContent"].clone();
        if body["list"]["complete"] == json!(true) {
            break body;
        }
        assert_eq!(body["list"]["indexed"], json!(true), "{body}");
        cursor = body["next_cursor"].clone();
        assert!(calls < 20, "the list never finishes");
    };
    assert!(calls >= 3, "{calls} calls");
    // The lab's own two analog inputs and the 150 more.
    assert_eq!(listed["total"], json!(152), "{listed}");
    // One whole read, one count, each of the 154 elements once, and the
    // count again at each resumption.
    let sent = lab.sends().len();
    assert_eq!(sent, 2 + 154 + (calls - 1), "{sent} requests");
    lab.stop().await;
}

/// An element-by-element read slower than both lifetimes, its calls 200 s
/// apart: kept from its last progress, it goes on to the end, each element
/// read once, and the list it completes is then served from the cache.
#[tokio::test(start_paused = true)]
async fn a_slow_indexed_read_completes_and_is_kept() {
    let mut lab = Lab::start_lab(short_budget(), Duration::from_millis(50), 300, true).await;
    lab.agent.initialize().await;
    let mut cursor = Value::Null;
    let mut calls = 0;
    loop {
        calls += 1;
        let mut args = json!({ "device": "1201", "types": ["analog-input"] });
        if !cursor.is_null() {
            args["cursor"] = cursor.clone();
        }
        let result = lab.agent.call("bacnet_list_objects", args).await;
        let body = result["structuredContent"].clone();
        if body["list"]["complete"] == json!(true) {
            break;
        }
        cursor = body["next_cursor"].clone();
        assert!(calls < 20, "the list never finishes: {body}");
        tokio::time::sleep(Duration::from_secs(200)).await;
    }
    // Longer than either lifetime: 300 s for a list, 600 s for a read.
    assert!(calls >= 5, "{calls} calls");
    // One whole read, one count, each of the 304 elements once, and the
    // count again at each resumption.
    let sent = lab.sends().len();
    assert_eq!(sent, 2 + 304 + (calls - 1), "{sent} requests");
    tokio::time::sleep(Duration::from_secs(60)).await;
    let again = lab
        .agent
        .call("bacnet_list_objects", json!({ "device": "1201" }))
        .await;
    assert_eq!(again["structuredContent"]["list"]["cached"], json!(true));
    assert_eq!(lab.sends().len(), sent, "served from the cache");
    lab.stop().await;
}

/// The rates and budget the indexed-list tests share: open rates, and a
/// budget of two seconds, which reads about 40 elements of a device that
/// answers in 50 ms.
fn short_budget() -> Policy {
    Policy {
        rates: Rates {
            global: 1000,
            network: 1000,
            principal: 1000,
            burst: 1000,
            ..Rates::default()
        },
        caps: Caps {
            budget: Duration::from_secs(2),
            ..Caps::default()
        },
        ..Policy::default()
    }
}

/// One `bacnet_list_objects` call of analog inputs, resuming `cursor`.
async fn list_page(lab: &mut Lab, cursor: &Value) -> Value {
    let mut args = json!({ "device": "1201", "types": ["analog-input"] });
    if !cursor.is_null() {
        args["cursor"] = cursor.clone();
    }
    let result = lab.agent.call("bacnet_list_objects", args).await;
    assert_eq!(result["isError"], json!(false), "{result}");
    result["structuredContent"].clone()
}

/// A list whose element count changes while it is read element by element
/// is read again from the start, and comes out whole.
#[tokio::test(start_paused = true)]
async fn a_changed_count_restarts_the_list() {
    let mut lab = Lab::start_lab(short_budget(), Duration::from_millis(50), 150, true).await;
    lab.agent.initialize().await;
    let first = list_page(&mut lab, &Value::Null).await;
    assert_eq!(first["list"]["complete"], json!(false), "{first}");
    let read_before = first["list"]["read"].as_u64().unwrap();
    lab.add_point(900).await;
    let mut cursor = first["next_cursor"].clone();
    let second = list_page(&mut lab, &cursor).await;
    assert_eq!(second["list"]["elements"], json!(155), "{second}");
    assert!(
        second["list"]["read"].as_u64().unwrap() <= read_before,
        "started over: {second}"
    );
    let mut body = second;
    while body["list"]["complete"] != json!(true) {
        cursor = body["next_cursor"].clone();
        body = list_page(&mut lab, &cursor).await;
    }
    assert_eq!(body["total"], json!(153), "{body}");
    let objects = body["objects"].as_array().unwrap();
    assert!(
        objects
            .iter()
            .any(|o| o["object"] == json!("analog-input:900"))
    );
    lab.stop().await;
}

/// Two calls on one device at once take turns: the second goes on from
/// where the first stopped, so progress never goes back and no element is
/// read twice.
#[tokio::test(start_paused = true)]
async fn parallel_calls_on_one_list_take_turns() {
    let mut lab = Lab::start_lab(short_budget(), Duration::from_millis(50), 150, true).await;
    lab.agent.initialize().await;
    let mut rounds = 0;
    let mut last_read = 0;
    loop {
        rounds += 1;
        let mut ids = Vec::new();
        for _ in 0..2 {
            let args = json!({ "device": "1201", "types": ["analog-input"] });
            let call = json!({ "name": "bacnet_list_objects", "arguments": args });
            ids.push(lab.agent.post("tools/call", call).await);
        }
        let mut bodies = Vec::new();
        while bodies.len() < 2 {
            let reply = lab.agent.receive().await;
            if ids.contains(&reply["id"].as_u64().unwrap_or(0)) {
                bodies.push(reply["result"]["structuredContent"].clone());
            }
        }
        let mut done = false;
        for body in &bodies {
            let read = body["list"]["read"].as_u64().unwrap_or(0);
            if body["list"]["complete"] == json!(true) {
                done = true;
            } else {
                assert!(read >= last_read, "progress went back: {body}");
                last_read = read;
            }
        }
        if done {
            break;
        }
        assert!(rounds < 20, "the list never finishes");
    }
    // Each element once: one whole read, the count at the start and at
    // each resumption, and the 154 elements.
    let sends = lab.sends().len();
    assert!(
        sends <= 2 + 154 + 2 * rounds,
        "{sends} requests in {rounds} rounds"
    );
    assert!(sends >= 2 + 154, "{sends}");
    lab.stop().await;
}

/// With the policy's devices set wide, a wide range inside them is still
/// broad: the limit is about traffic.
#[tokio::test(start_paused = true)]
async fn a_wide_range_inside_the_devices_is_still_broad() {
    let policy = Policy {
        devices: Some(vec![(0, 4_194_302)]),
        ..Policy::default()
    };
    let mut lab = Lab::start(policy).await;
    lab.agent.initialize().await;
    let wide = lab
        .agent
        .call("bacnet_discover", json!({ "range": "1-5000", "wait_s": 1 }))
        .await;
    assert_eq!(reason(&wide).as_deref(), Some("broad-discovery"), "{wide}");
    let narrow = lab
        .agent
        .call(
            "bacnet_discover",
            json!({ "range": "1200-1210", "wait_s": 1 }),
        )
        .await;
    assert_eq!(reason(&narrow), None, "{narrow}");
    lab.stop().await;
}
