//! What a BACnet/SC port's owner is told before the first dial (#2852): a
//! hub link's settings are the ones its transport starts with, and the
//! signing request is one for the key and the certificate in effect, before
//! the dial, on the running link and for a prepared change.

use std::time::Duration;

use bacnet_test_pki::{Ca, Spec};
use bacnet_test_support::bounded;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::sc_port::{
    ScPortBeforeDial, ScPortCertificatePems, ScPortChanges, ScPortSettings, ScPortStatus,
};
use x509_parser::extensions::{GeneralName, ParsedExtension};
use x509_parser::prelude::{FromDer, X509CertificationRequest};

use super::super::{ScNodeTlsConfig, ScPortTls};
use super::port_request;
use crate::link::{LinkNode, LinkSpec, ScHubLink};
use crate::port::TransportPort;
use crate::sc::{ScHubDialer, ScReconnectConfig};
use crate::sc_hub::{ScHub, ScHubTlsConfig};

const VMAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];
const UUID: [u8; 16] = [0x42; 16];

/// The DNS names a request asks for, and the public key it carries.
fn asked(request: &[u8]) -> (Vec<String>, Vec<u8>) {
    let (_, block) = x509_parser::pem::parse_x509_pem(request).expect("one PEM block");
    assert_eq!(block.label, "CERTIFICATE REQUEST");
    let (_, request) = X509CertificationRequest::from_der(&block.contents).expect("a request");
    request.verify_signature().expect("signed by its own key");
    let mut names = Vec::new();
    for extension in request.requested_extensions().into_iter().flatten() {
        if let ParsedExtension::SubjectAlternativeName(sans) = extension {
            for name in &sans.general_names {
                if let GeneralName::DNSName(dns) = name {
                    names.push((*dns).to_owned());
                }
            }
        }
    }
    let info = &request.certification_request_info;
    (names, info.subject_pki.raw.to_vec())
}

/// A hub link tells its port's owner, before it opens, the settings its
/// transport starts with; and the request it gives then is the running
/// link's, for the same key, with a prepared certificate's names once one
/// is prepared.
#[tokio::test]
async fn a_hub_link_says_before_the_dial_what_runs_after_it() {
    let ca = Ca::new();
    let hub_leaf = ca.leaf(Spec::names(["127.0.0.1"]));
    let hub_tls =
        ScHubTlsConfig::from_der(vec![ca.der()], hub_leaf.chain(), hub_leaf.key().der()).unwrap();
    let hub = bounded(ScHub::start("127.0.0.1:0", hub_tls, [0x10; 6], [0x10; 16]))
        .await
        .unwrap();
    let url = format!("wss://127.0.0.1:{}", hub.local_addr().unwrap().port());
    let node = ca.leaf(Spec::names(["node.example"]));
    let tls = ScNodeTlsConfig::from_der(vec![ca.der()], node.chain(), node.key().der()).unwrap();
    let hubs = ScHubDialer::new(&url, tls)
        .failover_url("wss://127.0.0.1:1")
        .connect_timeout_ms(7_000);
    let link = ScHubLink::new(hubs, VMAC, UUID)
        .heartbeat(Duration::from_secs(20), Duration::from_secs(50))
        .disconnect_wait(Duration::from_secs(4))
        .reconnect(ScReconnectConfig {
            initial_delay_ms: 2_500,
            max_delay_ms: 90_000,
            max_retries: Some(3),
        });

    let port = link.sc_port().expect("a hub link has a port");
    let told = port.settings();
    assert_eq!(told.minimum_reconnect, Duration::from_millis(2_500));
    let refused = told.check_whole_seconds().unwrap_err();
    let row = PropertyIdentifier::SC_MINIMUM_RECONNECT_TIME;
    assert_eq!(refused.property, Some(row));
    let before = port.signing_request().unwrap();
    let (names, key) = asked(&before);
    assert_eq!(names, ["node.example"]);

    let mut transport = bounded(link.open(LinkNode::silent()))
        .await
        .unwrap()
        .transport;
    let _rx = bounded(transport.start()).await.unwrap();
    let monitor = transport.link_monitor();
    assert_eq!(monitor.settings(), Some(told));
    assert_eq!(
        asked(&monitor.signing_request().unwrap()),
        (names, key.clone())
    );

    // A change of the operational certificate is asked for its own names,
    // around the key the link keeps, and is the running one once swapped.
    let renewed = ca.certify(node.key(), Spec::names(["renewed.example"]));
    let mut changes = ScPortChanges::default();
    changes.certificates = Some(ScPortCertificatePems::new(
        renewed.pem().into_bytes(),
        [ca.pem().into_bytes(), Vec::new()],
    ));
    let swap = monitor.prepare(&changes).unwrap();
    let prepared = asked(&swap.signing_request().unwrap());
    assert_eq!(prepared, (vec!["renewed.example".to_owned()], key));
    swap.swap().unwrap().run();
    assert_eq!(asked(&monitor.signing_request().unwrap()), prepared);
    transport.stop().await.unwrap();
}

/// A configuration with the settings a link by hand will have answers as
/// the link would: the settings given, what runs, and the request for the
/// UUID given.
#[test]
fn a_configuration_before_the_dial_answers_for_the_settings_given() {
    let ca = Ca::new();
    let node = ca.leaf(Spec::names(["node.example"]));
    let tls = ScNodeTlsConfig::from_der(vec![ca.der()], node.chain(), node.key().der()).unwrap();
    let port = ScPortTls::new(tls.clone());
    let mut settings = ScPortSettings::default();
    settings.device_uuid = UUID;
    for (max_retries, reconnects) in [(None, true), (Some(1), true), (Some(0), false)] {
        ScReconnectConfig {
            max_retries,
            ..ScReconnectConfig::default()
        }
        .describe(&mut settings);
        assert_eq!(settings.reconnects, reconnects, "{max_retries:?}");
    }
    let link = port.before_dial(settings.clone());
    assert_eq!(link.settings(), settings);
    assert_eq!(link.certificates(), port.certificates());
    let request = link.signing_request().unwrap();
    assert_eq!(asked(&request), asked(&port_request(&tls, UUID).unwrap()));
}
