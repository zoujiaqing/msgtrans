//! A server rejected by TLS verification (an SPKI pin that does not match, a
//! certificate that does not verify) is not a transient failure: retrying the
//! same connect can never succeed. It must be reported as non-retryable, or a
//! caller's reconnect loop spins forever on it. Plain network failures stay
//! retryable.
#![cfg(any(feature = "tcp", feature = "quic"))]

use msgtrans::{TransportClientBuilder, TransportError};
use std::time::Duration;

#[cfg(any(feature = "tcp-tls", feature = "quic"))]
use async_trait::async_trait;
#[cfg(any(feature = "tcp-tls", feature = "quic"))]
use msgtrans::{
    Packet, Responder, SessionHandler, SessionId, SessionSender, TransportServerBuilder,
};
#[cfg(any(feature = "tcp-tls", feature = "quic"))]
use std::sync::Arc;

#[cfg(any(feature = "tcp-tls", feature = "quic"))]
struct Echo;

#[cfg(any(feature = "tcp-tls", feature = "quic"))]
#[async_trait]
impl SessionHandler for Echo {
    async fn on_message(&self, _id: SessionId, p: Packet, tx: SessionSender) {
        let _ = tx.send_data(p.into_payload()).await;
    }
    async fn on_request(&self, _id: SessionId, req: Packet, responder: Responder) {
        let _ = responder.respond(req.into_payload()).await;
    }
}

#[cfg(any(feature = "tcp-tls", feature = "quic"))]
fn cert_pair() -> (String, String) {
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["localhost".to_string()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    (cert.pem(), key.serialize_pem())
}

/// A pin that cannot match any real key.
#[cfg(any(feature = "tcp-tls", feature = "quic"))]
const WRONG_PIN: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

#[cfg(any(feature = "tcp-tls", feature = "quic"))]
fn free_port(udp: bool) -> u16 {
    if udp {
        std::net::UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    } else {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }
}

async fn connect_err<C: msgtrans::spi::DynClientConfig + 'static>(cfg: C) -> TransportError {
    let mut client = TransportClientBuilder::new()
        .protocol(cfg)
        .build()
        .await
        .unwrap();
    client.connect().await.expect_err("connect must fail")
}

#[cfg(feature = "tcp-tls")]
#[tokio::test(flavor = "multi_thread")]
async fn tcp_tls_pin_mismatch_is_not_retryable() {
    use msgtrans::{TcpClientConfig, TcpServerConfig};
    let (cert, key) = cert_pair();
    let addr = format!("127.0.0.1:{}", free_port(false));
    let server = TransportServerBuilder::new()
        .protocol(
            TcpServerConfig::new(&addr)
                .unwrap()
                .cert_pem(cert)
                .key_pem(key),
        )
        .build(Arc::new(Echo))
        .await
        .unwrap();
    let serving = server.clone();
    tokio::spawn(async move { serving.serve().await });
    tokio::time::sleep(Duration::from_millis(200)).await;

    let err = connect_err(
        TcpClientConfig::new(&addr)
            .unwrap()
            .spki_pins([WRONG_PIN.to_string()])
            .server_name("localhost")
            .connect_timeout(Duration::from_secs(3)),
    )
    .await;
    assert!(
        !err.is_retryable(),
        "a TLS pin mismatch must not be retryable: {err:?}"
    );
}

#[cfg(feature = "quic")]
#[tokio::test(flavor = "multi_thread")]
async fn quic_pin_mismatch_is_not_retryable() {
    use msgtrans::{QuicClientConfig, QuicServerConfig};
    let (cert, key) = cert_pair();
    let addr = format!("127.0.0.1:{}", free_port(true));
    let server = TransportServerBuilder::new()
        .protocol(
            QuicServerConfig::new(&addr)
                .unwrap()
                .cert_pem(cert)
                .key_pem(key),
        )
        .build(Arc::new(Echo))
        .await
        .unwrap();
    let serving = server.clone();
    tokio::spawn(async move { serving.serve().await });
    tokio::time::sleep(Duration::from_millis(200)).await;

    let err = connect_err(
        QuicClientConfig::new(&addr)
            .unwrap()
            .server_name("localhost")
            .spki_pins([WRONG_PIN.to_string()])
            .connect_timeout(Duration::from_secs(3)),
    )
    .await;
    assert!(
        !err.is_retryable(),
        "a QUIC pin mismatch must not be retryable: {err:?}"
    );
}

#[cfg(feature = "tcp")]
#[tokio::test(flavor = "multi_thread")]
async fn tcp_nothing_listening_stays_retryable() {
    use msgtrans::TcpClientConfig;
    // Reserve the port without listening. Dropping a temporary listener before
    // connecting lets a parallel test claim the port and accept our connection.
    let reservation = tokio::net::TcpSocket::new_v4().unwrap();
    reservation.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = reservation.local_addr().unwrap().to_string();
    let err = connect_err(
        TcpClientConfig::new(&addr)
            .unwrap()
            .connect_timeout(Duration::from_secs(3)),
    )
    .await;
    assert!(
        err.is_retryable(),
        "a refused connection must stay retryable: {err:?}"
    );
}

#[cfg(feature = "tcp-tls")]
#[tokio::test]
async fn mutual_tls_requires_trusted_client_and_checks_server_identity() {
    use msgtrans::{RequestOptions, TcpClientConfig, TcpServerConfig};
    use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap();
    let leaf = |expired| {
        let k = KeyPair::generate().unwrap();
        let mut p = CertificateParams::new(vec!["localhost".into()]).unwrap();
        if expired {
            p.not_after = rcgen::date_time_ymd(2001, 1, 1);
        }
        let cert = p.signed_by(&k, &ca).unwrap();
        (cert, k.serialize_pem())
    };
    let (server_cert, key) = leaf(false);
    let addr = format!("127.0.0.1:{}", free_port(false));
    let server = TransportServerBuilder::new()
        .protocol(
            TcpServerConfig::new(&addr)
                .unwrap()
                .cert_pem(server_cert.pem())
                .key_pem(key)
                .require_client_ca_pem(ca.pem()),
        )
        .build(Arc::new(Echo))
        .await
        .unwrap();
    let srv = server.clone();
    tokio::spawn(async move { srv.serve().await });
    tokio::time::sleep(Duration::from_millis(150)).await;
    let base = TcpClientConfig::new(&addr)
        .unwrap()
        .ca_cert_pem(ca.pem())
        .server_name("localhost");
    let (cert, key) = leaf(false);
    let valid = base.clone().client_identity_pem(cert.pem(), key);
    assert!(!format!("{valid:?}").contains("PRIVATE KEY"));
    let der = server_cert.der().clone();
    let (expired, expired_key) = leaf(true);
    let (other, other_key) = cert_pair();
    for (cfg, expected) in [
        (base.clone(), false),
        (
            base.clone().client_identity_pem(expired.pem(), expired_key),
            false,
        ),
        (base.client_identity_pem(other, other_key), false),
        (valid.clone().server_name("wrong.example"), false),
        (
            valid.clone().verify_peer_identity(|_| false).unwrap(),
            false,
        ),
        (
            valid
                .verify_peer_identity(move |leaf| leaf == der.as_ref())
                .unwrap(),
            true,
        ),
    ] {
        let mut c = TransportClientBuilder::new()
            .protocol(cfg)
            .build()
            .await
            .unwrap();
        let ok = c.connect().await.is_ok()
            && c.request_with_options(
                vec![7].into(),
                RequestOptions::default()
                    .biz_type(1)
                    .timeout(Duration::from_secs(1)),
            )
            .await
            .is_ok_and(|v| v.as_ref() == [7]);
        let _ = c.shutdown().await;
        assert_eq!(ok, expected);
    }
    server.shutdown().await;
}
