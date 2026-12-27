use crate::SessionId;

/// How a listener obtained an address. No wire encoding is implied.
/// Custom labels should be stable application constants, never request data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum IngressSource {
    Direct,
    ProxyV1,
    ProxyV2,
    XForwardedFor,
    XRealIp,
    Forwarded,
    Custom(&'static str),
}

/// Address and provenance supplied by the application after validating the peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IngressAddr {
    pub addr: std::net::SocketAddr,
    pub source: IngressSource,
}

/// What is actually known about one connection.
///
/// Every field here is real and set by the adapter that owns the socket. 2.0
/// deleted the `last_activity`/`packets_sent`/`packets_received`/`bytes_sent`/
/// `bytes_received` fields: no adapter ever updated them, so a handler reading
/// them got a constant zero that looked like a live counter. If per-connection
/// traffic accounting is needed, it belongs in a metrics facility that is
/// actually wired, not in a struct that silently reports zero.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ConnectionInfo {
    /// Session ID
    pub session_id: SessionId,
    /// Local address
    pub local_addr: std::net::SocketAddr,
    /// Remote address
    pub peer_addr: std::net::SocketAddr,
    pub(crate) ingress: Option<IngressAddr>,
    /// TCP TLS leaf presented by the peer, after handshake verification.
    #[cfg(feature = "tcp-tls")]
    pub tcp_peer_certificate: Option<std::sync::Arc<[u8]>>,
    #[cfg(feature = "quic")]
    pub(crate) path: Option<quinn::Connection>,
    /// Protocol type
    pub protocol: String,
    /// Connection state
    pub state: ConnectionState,
    /// Established time
    pub established_at: std::time::SystemTime,
    /// Closed time
    pub closed_at: Option<std::time::SystemTime>,
}

impl Default for ConnectionInfo {
    fn default() -> Self {
        let now = std::time::SystemTime::now();
        Self {
            session_id: SessionId::new(0),
            local_addr: "0.0.0.0:0".parse().unwrap(),
            peer_addr: "0.0.0.0:0".parse().unwrap(),
            ingress: None,
            #[cfg(feature = "tcp-tls")]
            tcp_peer_certificate: None,
            #[cfg(feature = "quic")]
            path: None,
            protocol: "tcp".to_string(),
            state: ConnectionState::Connecting,
            established_at: now,
            closed_at: None,
        }
    }
}

impl ConnectionInfo {
    /// Application override, if supplied. Does not replace the socket peer.
    pub fn ingress(&self) -> Option<IngressAddr> {
        self.ingress
    }

    /// Attach validated provenance to a synthetic or forwarded connection.
    pub fn with_ingress(mut self, ingress: IngressAddr) -> Self {
        self.ingress = Some(ingress);
        self
    }

    /// Effective address, following the current transport path for direct connections.
    pub fn client_addr(&self) -> IngressAddr {
        self.ingress.unwrap_or_else(|| IngressAddr {
            addr: self.current_peer_addr(),
            source: IngressSource::Direct,
        })
    }

    /// Snapshot the transport's current remote address (QUIC can migrate).
    pub fn current_peer_addr(&self) -> std::net::SocketAddr {
        #[cfg(feature = "quic")]
        if let Some(path) = &self.path {
            return path.remote_address();
        }
        self.peer_addr
    }

    /// How long this connection has been up.
    pub fn connection_duration(&self) -> std::time::Duration {
        self.established_at.elapsed().unwrap_or_default()
    }
}

/// Connection state
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConnectionState {
    /// Connecting
    Connecting,
    /// Connected
    Connected,
    /// Closing
    Closing,
    /// Closed
    Closed,
    /// Paused
    Paused,
    /// Error state
    Error,
}

impl std::fmt::Display for ConnectionState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectionState::Connecting => write!(f, "Connecting"),
            ConnectionState::Connected => write!(f, "Connected"),
            ConnectionState::Closing => write!(f, "Closing"),
            ConnectionState::Closed => write!(f, "Closed"),
            ConnectionState::Paused => write!(f, "Paused"),
            ConnectionState::Error => write!(f, "Error"),
        }
    }
}
