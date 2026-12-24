use msgtrans::{ConnectionInfo, IngressAddr, IngressSource};

#[test]
fn original_construction_and_peer_are_preserved() {
    let mut info = ConnectionInfo::default();
    let peer = "127.0.0.1:8080".parse().unwrap();
    info.peer_addr = peer;
    let ConnectionInfo { peer_addr, .. } = info.clone();
    assert_eq!(peer_addr, peer);
    assert_eq!(info.ingress(), None);
    assert_eq!(
        info.client_addr(),
        IngressAddr {
            addr: peer,
            source: IngressSource::Direct
        }
    );
    let ingress = IngressAddr {
        addr: "[2001:db8::1]:123".parse().unwrap(),
        source: IngressSource::Custom("test-proxy"),
    };
    let info = info.with_ingress(ingress);
    assert_eq!(info.clone().client_addr(), ingress);
    assert_eq!(info.current_peer_addr(), peer);
    assert_eq!(info.peer_addr, peer);
}

#[test]
fn original_listener_builders_still_work() {
    #[cfg(feature = "tcp")]
    msgtrans::TcpServerConfig::new("127.0.0.1:9090")
        .unwrap()
        .build()
        .unwrap();
    #[cfg(feature = "websocket")]
    msgtrans::WebSocketServerConfig::new("127.0.0.1:9091")
        .unwrap()
        .path("/gate")
        .build()
        .unwrap();
}
