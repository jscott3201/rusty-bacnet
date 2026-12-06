use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};

use super::super::chain_limit::ChainLimited;
use super::*;

#[derive(Debug)]
struct Reject;

impl ServerCertVerifier for Reject {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        Err(Error::General("original rejection".into()))
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        unreachable!()
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        unreachable!()
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![]
    }
}

fn reject(bytes: &[u8]) {
    let error = ObservingVerifier::new(Arc::new(Reject), crate::sc::ScPeerChainLimit::DEFAULT)
        .verify_server_cert(
            &CertificateDer::from(bytes),
            &[],
            &ServerName::try_from("localhost").unwrap(),
            &[],
            UnixTime::since_unix_epoch(std::time::Duration::ZERO),
        )
        .unwrap_err();
    assert_eq!(error, Error::General("original rejection".into()));
}

#[tokio::test]
async fn nested_and_cancelled_scopes_restore_the_previous_observation() {
    reject(b"outside"); // No active scope still delegates and rejects.
    let (_, outer) = capture(async {
        reject(b"outer");
        let (_, inner) = capture(async {
            tokio::task::yield_now().await;
            reject(b"inner");
        })
        .await;
        assert_eq!(inner.chain.unwrap(), vec![b"inner".to_vec()]);
        {
            let cancelled = capture(async {
                reject(b"cancelled");
                std::future::pending::<()>().await;
            });
            tokio::pin!(cancelled);
            tokio::select! {
                biased;
                _ = &mut cancelled => panic!("pending capture completed"),
                _ = std::future::ready(()) => {}
            }
        }
        assert_eq!(
            OBSERVED.with(|data| data.borrow().clone()).chain.unwrap(),
            vec![b"outer".to_vec()]
        );
    })
    .await;
    assert_eq!(outer.chain.unwrap(), vec![b"outer".to_vec()]);
    assert!(OBSERVED.try_with(|_| ()).is_err());
    assert_eq!(capture(async {}).await.1, Attempt::default());
}

#[tokio::test]
async fn interleaved_futures_on_one_task_do_not_mix_certificates() {
    let left = capture(async {
        reject(b"left");
        tokio::task::yield_now().await;
    });
    let right = capture(async {
        tokio::task::yield_now().await;
        reject(b"right");
    });
    let (((), left), ((), right)) = tokio::join!(left, right);
    assert_eq!(left.chain.unwrap(), vec![b"left".to_vec()]);
    assert_eq!(right.chain.unwrap(), vec![b"right".to_vec()]);
    assert!(OBSERVED.try_with(|_| ()).is_err());
}

/// A verifier that answers only the handshake signature: it accepts it, or
/// refuses it with an error of its own. Nothing else is asked of it here.
#[derive(Debug)]
struct Signature {
    accept: bool,
}

impl Signature {
    fn answer(&self) -> Result<HandshakeSignatureValid, Error> {
        match self.accept {
            true => Ok(HandshakeSignatureValid::assertion()),
            false => Err(Error::General("signature refused".into())),
        }
    }
}

impl ServerCertVerifier for Signature {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        unreachable!()
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        unreachable!()
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.answer()
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![]
    }
}

impl ClientCertVerifier for Signature {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        unreachable!()
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        unreachable!()
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.answer()
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![]
    }
}

/// The peer's CertificateVerify as ecdsa_secp256r1_sha256 (0x0403) over
/// three bytes.
fn p256_signature() -> DigitallySignedStruct {
    // rustls 0.23 has no public constructor for it, so a test decodes one
    // through the library's `#[doc(hidden)]` codec.
    <DigitallySignedStruct as rustls::internal::msgs::codec::Codec>::read_bytes(&[
        0x04, 0x03, 0x00, 0x03, 1, 2, 3,
    ])
    .unwrap()
}

/// The two wrappers that note the scheme (#2904): the node's, and on the
/// accepting side the peer chain limit's. Each returns the wrapped
/// verifier's answer as it came, and notes the scheme only after that
/// verifier accepted: a refusal stays the same refusal and notes nothing.
#[tokio::test]
async fn a_signature_scheme_is_noted_only_after_the_wrapped_verifier_accepts() {
    let dss = p256_signature();
    let cert = CertificateDer::from(vec![0x30]);
    let verify = |accept: bool, node: bool| {
        let inner = Arc::new(Signature { accept });
        if node {
            ObservingVerifier::new(inner, ScPeerChainLimit::DEFAULT)
                .verify_tls13_signature(b"m", &cert, &dss)
        } else {
            let accepting: ChainLimited<dyn ClientCertVerifier> =
                ChainLimited::new(ScPeerChainLimit::DEFAULT, inner as _);
            ClientCertVerifier::verify_tls13_signature(&accepting, b"m", &cert, &dss)
        }
    };
    let p256 = Some(ScSignatureScheme::EcdsaSecp256r1Sha256);
    for node in [true, false] {
        let (verdict, attempt) = capture(async { verify(true, node) }).await;
        assert!(verdict.is_ok(), "node {node}");
        assert_eq!(attempt.signature_scheme, p256, "node {node}");

        let (verdict, attempt) = capture(async { verify(false, node) }).await;
        assert_eq!(
            verdict.unwrap_err(),
            Error::General("signature refused".into()),
            "node {node}: the refusal passes through unchanged"
        );
        assert_eq!(attempt, Attempt::default(), "node {node}: nothing noted");

        // A refusal after an acceptance in one scope leaves the acceptance's
        // note as it was: a refusal is never turned into a note.
        let (refused, attempt) = capture(async {
            verify(true, node).unwrap();
            verify(false, node)
        })
        .await;
        assert!(refused.is_err(), "node {node}");
        assert_eq!(attempt.signature_scheme, p256, "node {node}");

        // Outside any scope: the same answers.
        assert!(verify(true, node).is_ok());
        assert_eq!(
            verify(false, node).unwrap_err(),
            Error::General("signature refused".into()),
            "node {node}"
        );
    }
}
