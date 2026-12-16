//! A candidate for a BACnet/SC port's configuration (#2852, design note
//! §6.13): its configuration comes only through a verdict, a start
//! excuses the date and nothing behind it, and no `Debug` output carries
//! certificate text.

use std::time::Duration;

use bacnet_test_pki::{Ca, Spec, Usage};
use rustls::pki_types::UnixTime;

use super::tests::{files, refused_as, reissued, site};
use super::{ScPortCertificateFault as Fault, ScPortCertificateUse as Use, inside_validity};
use crate::sc::ScCertificateRejection as Rejection;
use crate::sc_tls::ScChainRefusal;

fn year(year: u64) -> UnixTime {
    UnixTime::since_unix_epoch(Duration::from_secs((year - 1970) * 31_557_600))
}

/// `fault` without the distance from now that a date fault carries: two
/// checks read the system clock twice, and a second may pass in between.
fn undated(fault: Fault) -> Fault {
    match fault {
        Fault::Refused {
            role,
            refusal: ScChainRefusal::Certificate(Rejection::Expired { .. }),
        } => refused_as(role, Rejection::Expired { by: None }),
        Fault::Refused {
            role,
            refusal: ScChainRefusal::Certificate(Rejection::NotYetValid { .. }),
        } => refused_as(role, Rejection::NotYetValid { by: None }),
        other => other,
    }
}

/// A candidate gives up its configuration only through the verdict:
/// `verified` hands it out exactly when the verdict passes, in the roles
/// the port needs, and returns the verdict's own fault otherwise. (That a
/// candidate is not itself a configuration, and has no accessor to one, is
/// the type's: `with_port_certificates` documents it with a doctest that
/// must not compile.)
#[test]
fn a_configuration_comes_only_through_the_verdict() {
    let (ca, leaf, tls) = site();
    let other = Ca::new();
    let client_only = reissued(&ca, &leaf, Spec::names(["node"]).usage(Usage::ClientAuth));
    let short = reissued(
        &ca,
        &leaf,
        Spec::names(["node"]).valid_for((2020, 1, 1), Duration::from_secs(365 * 24 * 3600)),
    );
    let (ca, other) = (ca.pem(), other.pem());
    let now = UnixTime::now();
    // (operational, issuer, accepts, at): each a different verdict.
    let cases = [
        (leaf.pem(), &ca, true, now),
        (leaf.pem(), &other, false, now),
        (client_only.pem(), &ca, true, now),
        (client_only.pem(), &ca, false, now),
        (short.pem(), &ca, true, year(2020)),
        (short.pem(), &ca, true, now),
    ];
    let mut passed = 0;
    for (operational, issuer, accepts, at) in cases {
        let candidate = || {
            tls.with_port_certificates(&files(&operational, [issuer, ""]))
                .expect("one certificate each, for the held key")
        };
        let verdict = candidate().verdict_at(accepts, at);
        let verified = candidate().verified_at(accepts, at);
        assert_eq!(verified.as_ref().err(), verdict.as_ref().err());
        passed += usize::from(verified.is_ok());
    }
    assert_eq!(
        passed, 3,
        "the sound set, the client-only port, the year it was valid in"
    );
}

/// The start's way: a certificate whose only fault is its date comes up,
/// with the fault to log; every other fault refuses, as an activation
/// would, in either role the port needs.
#[test]
fn a_start_takes_a_date_fault_and_no_other() {
    let (ca, leaf, tls) = site();
    let other = Ca::new().pem();
    let candidate = |operational: &str, issuer: &str| {
        tls.with_port_certificates(&files(operational, [issuer, ""]))
            .expect("one certificate each, for the held key")
    };

    // Sound: no fault to log.
    let (_, logged) = candidate(&leaf.pem(), &ca.pem())
        .verified_or_outside_validity(true)
        .expect("a sound set starts");
    assert_eq!(logged, None);

    // Expired, and not yet valid: starts, and says so. An activation
    // refuses the same candidate.
    for spec in [
        Spec::names(["node"]).expired(),
        Spec::names(["node"]).not_yet_valid(),
    ] {
        let dated = reissued(&ca, &leaf, spec).pem();
        let (_, logged) = candidate(&dated, &ca.pem())
            .verified_or_outside_validity(true)
            .expect("the date alone does not refuse a start");
        let logged = logged.expect("the date fault is handed back");
        assert!(logged.is_outside_validity(), "{logged:?}");
        let refused = candidate(&dated, &ca.pem()).verified(true).err();
        assert_eq!(refused.map(undated), Some(undated(logged)));
    }

    // Any other fault refuses the start with that fault.
    let unknown = candidate(&leaf.pem(), &other)
        .verified_or_outside_validity(false)
        .expect_err("no issuer verifies it");
    assert_eq!(unknown, refused_as(Use::Client, Rejection::UnknownIssuer));
    let client_only = reissued(&ca, &leaf, Spec::names(["node"]).usage(Usage::ClientAuth)).pem();
    let usage = candidate(&client_only, &ca.pem())
        .verified_or_outside_validity(true)
        .expect_err("a port that accepts needs the server usage");
    assert_eq!(usage, refused_as(Use::Server, Rejection::WrongPurpose));
    candidate(&client_only, &ca.pem())
        .verified_or_outside_validity(false)
        .expect("a port that does not accept is not asked");
}

/// The certificates are public, but kilobytes of PEM do not belong in a
/// log line: `Debug` gives lengths. A candidate's names nothing.
#[test]
fn debug_output_gives_lengths_not_certificates() {
    let (ca, leaf, tls) = site();
    let (ca, leaf) = (ca.pem(), leaf.pem());
    let written = files(&leaf, [&ca, ""]);
    let text = format!("{written:?} {written:#?}");
    let line = leaf.lines().nth(1).unwrap();
    assert!(!text.contains(line) && !text.contains("BEGIN"), "{text}");
    assert_eq!(
        format!("{written:?}"),
        format!(
            "ScPortCertificates {{ operational_octets: {}, issuer_octets: [{}, 0] }}",
            leaf.len(),
            ca.len()
        )
    );
    let candidate = tls.with_port_certificates(&written).unwrap();
    assert_eq!(
        format!("{candidate:?}"),
        "ScPortCertificateCandidate { .. }"
    );
}

/// The date is checked before the issuer, the usages and the signature,
/// and only the first refusal is reported. So a start asks again inside
/// the validity period: an expired or not yet valid certificate that the
/// stored issuers never issued, or that lacks a usage the port needs, is
/// refused, where the same certificate over its own issuer starts.
#[test]
fn a_start_asks_behind_the_date() {
    let (ca, leaf, tls) = site();
    let other = Ca::new().pem();
    let candidate = |operational: &str, issuer: &str| {
        tls.with_port_certificates(&files(operational, [issuer, ""]))
            .expect("one certificate each, for the held key")
    };
    for spec in [
        Spec::names(["node"]).expired(),
        Spec::names(["node"]).not_yet_valid(),
    ] {
        let dated = reissued(&ca, &leaf, spec.clone()).pem();
        // Now the only thing reported is the date, whatever else is
        // wrong.
        let seen = candidate(&dated, &other).verdict(true).unwrap_err();
        assert!(seen.is_outside_validity(), "{seen:?}");

        let wrong_issuer = candidate(&dated, &other)
            .verified_or_outside_validity(false)
            .expect_err("issuers that never issued it");
        assert_eq!(
            wrong_issuer,
            refused_as(Use::Client, Rejection::UnknownIssuer)
        );

        let client_only = reissued(&ca, &leaf, spec.usage(Usage::ClientAuth)).pem();
        let no_usage = candidate(&client_only, &ca.pem())
            .verified_or_outside_validity(true)
            .expect_err("a port that accepts needs the server usage");
        assert_eq!(no_usage, refused_as(Use::Server, Rejection::WrongPurpose));
        let (_, logged) = candidate(&client_only, &ca.pem())
            .verified_or_outside_validity(false)
            .expect("a port that does not accept is not asked");
        assert!(logged.is_some_and(|fault| fault.is_outside_validity()));
    }
}

/// The moment asked about is the nearest end of the validity period, from
/// the distance the library reports; with no distance there is none, and
/// the start is refused.
#[test]
fn the_second_ask_is_at_the_nearest_end_of_the_period_or_not_at_all() {
    let at = UnixTime::since_unix_epoch(Duration::from_secs(1_000));
    let dated = |rejection| refused_as(Use::Client, rejection);
    let by = Some(Duration::from_secs(90));
    let secs = |fault: Fault| inside_validity(&fault, at).map(|time| time.as_secs());
    assert_eq!(secs(dated(Rejection::Expired { by })), Some(910));
    assert_eq!(secs(dated(Rejection::NotYetValid { by })), Some(1_090));
    assert_eq!(secs(dated(Rejection::Expired { by: None })), None);
    assert_eq!(secs(dated(Rejection::NotYetValid { by: None })), None);
    // Further back than time goes, and faults that are not the date.
    let long = Some(Duration::from_secs(1_001));
    assert_eq!(secs(dated(Rejection::Expired { by: long })), None);
    assert_eq!(secs(dated(Rejection::UnknownIssuer)), None);
    assert_eq!(secs(Fault::KeyMismatch), None);
    assert_eq!(
        secs(Fault::Refused {
            role: Use::Client,
            refusal: ScChainRefusal::NoSignatureScheme,
        }),
        None
    );

    // The ends are inside: a certificate is taken at the very second the
    // library says its period ends, and refused one second later.
    let (ca, leaf, tls) = site();
    let short = reissued(
        &ca,
        &leaf,
        Spec::names(["node"]).valid_for((2020, 1, 1), Duration::from_secs(3600)),
    );
    let candidate = tls
        .with_port_certificates(&files(&short.pem(), [&ca.pem(), ""]))
        .unwrap();
    let late = candidate.verdict_at(true, year(2022)).unwrap_err();
    let end = inside_validity(&late, year(2022)).expect("the library gives the distance");
    assert_eq!(candidate.verdict_at(true, end), Ok(()));
    let after = UnixTime::since_unix_epoch(Duration::from_secs(end.as_secs() + 1));
    assert!(candidate.verdict_at(true, after).is_err());
    let early = candidate.verdict_at(true, year(2019)).unwrap_err();
    let start = inside_validity(&early, year(2019)).expect("the library gives the distance");
    assert_eq!(candidate.verdict_at(true, start), Ok(()));
    let before = UnixTime::since_unix_epoch(Duration::from_secs(start.as_secs() - 1));
    assert!(candidate.verdict_at(true, before).is_err());
}

/// The dry run a link's `check` makes (design note §6.9): the waiting
/// certificates get both questions and the first fault comes back as the
/// port reports it; no certificates waiting pass; and a waiting write of
/// the accept setting decides whether the server role is asked, before
/// the setting in effect.
#[test]
fn the_dry_run_asks_both_questions_of_the_waiting_certificates() {
    use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier as P};
    use bacnet_types::sc_port::{ScPortCertificatePems, ScPortChanges};

    let (ca, leaf, tls) = site();
    let waiting = |operational: String, issuer: String, accept: Option<bool>| {
        let mut changes = ScPortChanges::default();
        changes.direct_accept = accept;
        changes.certificates = Some(ScPortCertificatePems::new(
            operational.into_bytes(),
            [Vec::new(), issuer.into_bytes()],
        ));
        changes
    };
    let verdict = |changes: &ScPortChanges, accepts: bool| {
        (tls.check_port_changes(changes, accepts))
            .map_err(|refusal| (refusal.error, refusal.property))
    };
    let security = |code| (ErrorClass::SECURITY, code);
    let operational = Some(P::OPERATIONAL_CERTIFICATE_FILE);

    // Nothing written to a File: nothing to ask.
    assert_eq!(verdict(&ScPortChanges::default(), true), Ok(()));
    // The running set, written back.
    assert_eq!(verdict(&waiting(leaf.pem(), ca.pem(), None), true), Ok(()));

    // The first question: one certificate each, for the held key.
    let two = format!("{}{}", leaf.pem(), ca.pem());
    assert_eq!(
        verdict(&waiting(two, ca.pem(), None), false),
        Err((security(ErrorCode::CERTIFICATE_MALFORMED), operational))
    );
    let stranger = ca.leaf(Spec::names(["node"]));
    assert_eq!(
        verdict(&waiting(stranger.pem(), ca.pem(), None), false),
        Err((security(ErrorCode::UNKNOWN_CERTIFICATE_KEY), operational))
    );
    // The second: the library's verdict on the chain and the usages.
    let invalid = Err((security(ErrorCode::CERTIFICATE_INVALID), operational));
    assert_eq!(
        verdict(&waiting(leaf.pem(), Ca::new().pem(), None), false),
        invalid
    );
    let client_only = reissued(&ca, &leaf, Spec::names(["node"]).usage(Usage::ClientAuth));
    let client_only = |accept| waiting(client_only.pem(), ca.pem(), accept);
    assert_eq!(verdict(&client_only(None), false), Ok(()));
    assert_eq!(verdict(&client_only(None), true), invalid);
    // The accept setting that waits goes before the one in effect.
    assert_eq!(verdict(&client_only(Some(false)), true), Ok(()));
    assert_eq!(verdict(&client_only(Some(true)), false), invalid);
}

/// With no certificate waiting, turning direct accept on asks whether the
/// certificate in effect serves as a server's: a port that runs on a
/// client-only certificate may not begin to accept on it.
#[test]
fn turning_accept_on_asks_the_certificate_in_effect_for_the_server_role() {
    use bacnet_types::enums::{ErrorClass, ErrorCode};
    use bacnet_types::sc_port::ScPortChanges;

    let (ca, leaf, tls) = site();
    let client_only = reissued(&ca, &leaf, Spec::names(["node"]).usage(Usage::ClientAuth));
    let running = tls
        .with_port_certificates(&files(&client_only.pem(), [&ca.pem(), ""]))
        .unwrap()
        .verified(false)
        .expect("a client's certificate, on a port that accepts nothing");
    let accept = |accept: Option<bool>| {
        let mut changes = ScPortChanges::default();
        changes.direct_accept = accept;
        changes
    };
    let verdict = |tls: &crate::sc_tls::ScNodeTlsConfig, waiting: Option<bool>| {
        (tls.check_port_changes(&accept(waiting), false)).map_err(|refusal| refusal.error)
    };
    let invalid = Err((ErrorClass::SECURITY, ErrorCode::CERTIFICATE_INVALID));
    assert_eq!(verdict(&running, Some(true)), invalid);
    assert_eq!(verdict(&running, Some(false)), Ok(()));
    assert_eq!(verdict(&running, None), Ok(()));
    // A certificate for both roles may begin to accept.
    assert_eq!(verdict(&tls, Some(true)), Ok(()));
}

/// The dry run a link makes reads the system clock: a certificate valid
/// now passes, and one that was valid only in 2020 is refused, though the
/// verdict at a time in 2020 would take it. No caller, and so no clock a
/// peer may set, chooses the time.
#[test]
fn the_dry_run_reads_the_system_clock() {
    use bacnet_types::enums::{ErrorClass, ErrorCode};
    use bacnet_types::sc_port::{ScPortCertificatePems, ScPortChanges};

    let (ca, leaf, tls) = site();
    let waiting = |operational: String| {
        let mut changes = ScPortChanges::default();
        let issuers = [ca.pem().into_bytes(), Vec::new()];
        changes.certificates = Some(ScPortCertificatePems::new(
            operational.into_bytes(),
            issuers,
        ));
        changes
    };
    assert_eq!(tls.check_port_changes(&waiting(leaf.pem()), true), Ok(()));
    let year_long = Duration::from_secs(365 * 24 * 3600);
    let old = reissued(
        &ca,
        &leaf,
        Spec::names(["node"]).valid_for((2020, 1, 1), year_long),
    );
    let in_2020 = (tls.with_port_certificates(&files(&old.pem(), [&ca.pem(), ""])))
        .and_then(|candidate| candidate.verdict_at(true, year(2020)));
    assert_eq!(in_2020, Ok(()));
    let old = waiting(old.pem());
    let refused = tls.check_port_changes(&old, true).unwrap_err();
    assert_eq!(
        refused.error,
        (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_EXPIRED)
    );
}

/// What a link prepares for an activation (#2852 PR 3b-3): the dry run's
/// answer in every case, and with certificates waiting the configuration
/// they passed for, by the system clock, which runs on the held key. With
/// none waiting the configuration in effect stays.
#[test]
fn a_preparation_answers_as_the_dry_run_and_hands_out_the_verified_configuration() {
    use bacnet_types::enums::{ErrorClass, ErrorCode};
    use bacnet_types::sc_port::{ScPortCertificatePems, ScPortChanges};

    let (ca, leaf, tls) = site();
    let waiting = |operational: String| {
        let mut changes = ScPortChanges::default();
        let issuers = [ca.pem().into_bytes(), Vec::new()];
        changes.certificates = Some(ScPortCertificatePems::new(
            operational.into_bytes(),
            issuers,
        ));
        changes
    };
    let year_long = Duration::from_secs(365 * 24 * 3600);
    let old = reissued(
        &ca,
        &leaf,
        Spec::names(["node"]).valid_for((2020, 1, 1), year_long),
    );
    let now = reissued(&ca, &leaf, Spec::names(["node"]));
    let mut accept = ScPortChanges::default();
    accept.direct_accept = Some(true);
    for changes in [
        ScPortChanges::default(),
        accept,
        waiting(now.pem()),
        waiting(old.pem()),
        waiting(Ca::new().leaf(Spec::names(["node"])).pem()),
    ] {
        let prepared = tls.prepare_port_changes(&changes, true);
        assert_eq!(
            prepared.as_ref().map(Option::is_some).map_err(Clone::clone),
            (tls.check_port_changes(&changes, true)).map(|()| changes.certificates.is_some())
        );
    }
    let built = (tls.prepare_port_changes(&waiting(now.pem()), true))
        .unwrap()
        .expect("certificates waited");
    assert_eq!(built.port_certificate_verdict(true), Ok(()));
    let refused = tls.prepare_port_changes(&waiting(old.pem()), true);
    assert_eq!(
        refused.unwrap_err().error,
        (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_EXPIRED)
    );
}

/// Every public check judges the dates by the system clock, read inside
/// it: a set valid only in 2020 passes each check at a time in 2020, and
/// each public check, which takes no time, finds it expired. The start's
/// way still comes up on it, with the date fault to log; on a set valid
/// now every public check passes and the start logs nothing.
#[test]
fn every_public_check_reads_the_system_clock() {
    let (ca, leaf, tls) = site();
    let year_long = Duration::from_secs(365 * 24 * 3600);
    let old = reissued(
        &ca,
        &leaf,
        Spec::names(["node"]).valid_for((2020, 1, 1), year_long),
    );
    let candidate = |operational: &str| {
        tls.with_port_certificates(&files(operational, [&ca.pem(), ""]))
            .expect("one certificate each, for the held key")
    };
    let expired = |fault: Fault| fault.is_outside_validity();

    let in_2020 = (candidate(&old.pem()).verified_at(true, year(2020))).expect("valid in 2020");
    assert_eq!(
        in_2020.port_certificate_verdict_at(true, year(2020)),
        Ok(())
    );
    assert!(in_2020.port_certificate_verdict(true).is_err_and(expired));
    assert_eq!(candidate(&old.pem()).verdict_at(true, year(2020)), Ok(()));
    assert!(candidate(&old.pem()).verdict(true).is_err_and(expired));
    assert!(candidate(&old.pem()).verified(true).is_err_and(expired));
    let (_, logged) = (candidate(&old.pem()).verified_or_outside_validity(true))
        .expect("the date alone does not refuse a start");
    assert!(logged.is_some_and(expired), "{logged:?}");

    assert_eq!(tls.port_certificate_verdict(true), Ok(()));
    assert_eq!(candidate(&leaf.pem()).verdict(true), Ok(()));
    assert!(candidate(&leaf.pem()).verified(true).is_ok());
    let (_, logged) = (candidate(&leaf.pem()).verified_or_outside_validity(true))
        .expect("a set valid now starts");
    assert_eq!(logged, None);
}

/// What a certificate File may hold, by the TLS library: one block that
/// its PEM reader decodes and its parser takes as a certificate. A
/// private key under a certificate label is framed as one and is none.
#[test]
fn a_key_under_a_certificate_label_is_no_certificate() {
    use crate::sc_tls::is_port_certificate;

    let (ca, leaf, _) = site();
    assert!(is_port_certificate(leaf.pem().as_bytes()));
    assert!(is_port_certificate(ca.pem().as_bytes()));
    let key = leaf.key().pem();
    assert!(key.contains("PRIVATE KEY"));
    let relabelled = key.replace("PRIVATE KEY", "CERTIFICATE");
    assert!(bacnet_types::sc_port::is_one_pem_block(
        relabelled.as_bytes(),
        "CERTIFICATE"
    ));
    assert!(!is_port_certificate(relabelled.as_bytes()));
    assert!(!is_port_certificate(key.as_bytes()));
    let two = format!("{}{}", leaf.pem(), ca.pem());
    assert!(!is_port_certificate(two.as_bytes()));
    let text = "-----BEGIN CERTIFICATE-----\nbm90IGEgY2VydGlmaWNhdGU=\n-----END CERTIFICATE-----\n";
    assert!(!is_port_certificate(text.as_bytes()));
    assert!(!is_port_certificate(b""));
}

/// What a link's start builds on a stored set comes only through the
/// candidate's start verdict, by the system clock: a set valid now runs
/// with no fault to report; one whose only fault is its date runs, with
/// CERTIFICATE_EXPIRED beside it; every other fault refuses, as the port
/// reports it, and so does a stored set with no certificates. The stored
/// accept setting goes before the link's own.
#[test]
fn a_start_builds_on_a_stored_set_through_the_start_verdict() {
    use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier};
    use bacnet_types::sc_port::{ScPortCertificatePems, ScPortChanges};

    let (ca, leaf, tls) = site();
    let stored = |operational: String, accept: Option<bool>| {
        let mut changes = ScPortChanges::default();
        changes.direct_accept = accept;
        changes.certificates = Some(ScPortCertificatePems::new(
            operational.into_bytes(),
            [ca.pem().into_bytes(), Vec::new()],
        ));
        changes
    };
    let (built, dated) = tls
        .restore_port_certificates(&stored(leaf.pem(), Some(true)), false)
        .expect("a set valid now starts");
    assert_eq!(dated, None);
    assert_eq!(built.port_certificate_verdict(true), Ok(()));

    let year_long = Duration::from_secs(365 * 24 * 3600);
    let old = reissued(
        &ca,
        &leaf,
        Spec::names(["node"]).valid_for((2020, 1, 1), year_long),
    );
    let (_, dated) = tls
        .restore_port_certificates(&stored(old.pem(), None), true)
        .expect("the date alone does not refuse a start");
    let dated = dated.expect("the date's refusal comes back");
    assert_eq!(
        dated.error,
        (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_EXPIRED)
    );
    assert_eq!(
        dated.property,
        Some(PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE)
    );

    let stranger = Ca::new().leaf(Spec::names(["node"]));
    let refused = tls
        .restore_port_certificates(&stored(stranger.pem(), None), true)
        .unwrap_err();
    assert_eq!(
        refused.error,
        (ErrorClass::SECURITY, ErrorCode::UNKNOWN_CERTIFICATE_KEY)
    );
    let unissued = reissued(&Ca::new(), &leaf, Spec::names(["node"]));
    let refused = tls
        .restore_port_certificates(&stored(unissued.pem(), None), true)
        .unwrap_err();
    assert_eq!(
        refused.error,
        (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_INVALID)
    );
    // An expired certificate no stored issuer signed is refused for the
    // issuer, not passed for its date.
    let old_stranger = reissued(
        &Ca::new(),
        &leaf,
        Spec::names(["node"]).valid_for((2020, 1, 1), year_long),
    );
    let refused = tls
        .restore_port_certificates(&stored(old_stranger.pem(), None), true)
        .unwrap_err();
    assert_eq!(
        refused.error,
        (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_INVALID)
    );

    // The stored accept setting decides the server role, not the link's.
    let client_only = reissued(&ca, &leaf, Spec::names(["node"]).usage(Usage::ClientAuth));
    assert!(
        tls.restore_port_certificates(&stored(client_only.pem(), Some(false)), true)
            .is_ok()
    );
    assert!(
        tls.restore_port_certificates(&stored(client_only.pem(), Some(true)), false)
            .is_err()
    );
    let nothing = tls
        .restore_port_certificates(&ScPortChanges::default(), true)
        .unwrap_err();
    assert_eq!(
        nothing.error,
        (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_MALFORMED)
    );
}

/// A certificate's fingerprint is the SHA-256 of its DER, of a File that
/// holds one certificate and nothing else.
#[test]
fn a_fingerprint_is_the_digest_of_the_one_certificate() {
    use crate::sc_tls::certificate_sha256;

    let (ca, leaf, _) = site();
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, leaf.der().as_ref());
    assert_eq!(
        certificate_sha256(leaf.pem().as_bytes()).map(Vec::from),
        Some(digest.as_ref().to_vec())
    );
    assert_ne!(
        certificate_sha256(leaf.pem().as_bytes()),
        certificate_sha256(ca.pem().as_bytes())
    );
    let two = format!("{}{}", leaf.pem(), ca.pem());
    assert_eq!(certificate_sha256(two.as_bytes()), None);
    assert_eq!(certificate_sha256(b""), None);
}
