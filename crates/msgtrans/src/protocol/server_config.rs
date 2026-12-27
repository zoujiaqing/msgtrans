//! Server configuration module - Separated server configuration implementation

#[cfg(any(feature = "tcp", feature = "websocket", feature = "quic"))]
use crate::protocol::adapter::DynProtocolConfig;
#[cfg(any(feature = "tcp", feature = "websocket", feature = "quic"))]
use crate::protocol::{ConfigError, ProtocolConfig};
#[cfg(any(feature = "tcp", feature = "websocket", feature = "quic"))]
use serde::{Deserialize, Serialize};
#[cfg(any(feature = "tcp", feature = "websocket", feature = "quic"))]
use std::time::Duration;

#[cfg(feature = "tcp-tls")]
type PrefixHook = std::sync::Arc<
    dyn for<'a> Fn(
            &'a mut tokio::net::TcpStream,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = std::io::Result<crate::IngressAddr>> + Send + 'a>,
        > + Send
        + Sync,
>;

#[cfg(feature = "websocket")]
type UpgradeCallback = std::sync::Arc<
    dyn Fn(
            std::net::SocketAddr,
            &tokio_tungstenite::tungstenite::http::HeaderMap,
        ) -> Option<crate::IngressAddr>
        + Send
        + Sync,
>;
#[cfg(feature = "websocket")]
#[derive(Clone)]
pub(crate) struct UpgradeHook(pub UpgradeCallback);
#[cfg(feature = "websocket")]
impl std::fmt::Debug for UpgradeHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UpgradeHook")
    }
}

/// TCP server configuration
///
/// NOTE: `key_pem` holds a real private key. `Debug` is implemented manually to
/// redact it, and it is excluded from `Serialize`. Do not add `#[derive(Debug)]`
/// or re-enable serialization of the key.
#[cfg(feature = "tcp")]
#[derive(Clone, Serialize, Deserialize)]
pub struct TcpServerConfig {
    #[cfg(feature = "tcp-tls")]
    #[serde(skip)]
    pub(crate) before_tls: Option<PrefixHook>,
    /// Bind address
    pub(crate) bind_address: std::net::SocketAddr,
    /// TLS certificate chain (PEM). When set together with `key_pem`, accepted
    /// connections perform a TLS handshake immediately; there is no STARTTLS
    /// and no plaintext fallback.
    #[cfg(feature = "tcp-tls")]
    pub(crate) cert_pem: Option<String>,
    #[cfg(feature = "tcp-tls")]
    #[serde(default)]
    pub(crate) client_ca: Option<String>,
    /// TLS private key (PEM). See the note on the struct about redaction.
    #[cfg(feature = "tcp-tls")]
    #[serde(default, skip_serializing)]
    pub(crate) key_pem: Option<String>,
    /// TCP_NODELAY option
    pub(crate) nodelay: bool,
    /// Keepalive time
    pub(crate) keepalive: Option<Duration>,
    /// Connection idle timeout
    pub(crate) idle_timeout: Option<Duration>,
    /// Whether to allow address reuse
    pub(crate) reuse_addr: bool,
}

/// Manual `Debug` so the private key can never reach a log line, a panic
/// message, or a config dump.
#[cfg(feature = "tcp")]
impl std::fmt::Debug for TcpServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut d = f.debug_struct("TcpServerConfig");
        d.field("bind_address", &self.bind_address);
        #[cfg(feature = "tcp-tls")]
        {
            d.field("cert_pem", &self.cert_pem.as_ref().map(|_| "[present]"));
            d.field("key_pem", &self.key_pem.as_ref().map(|_| "[REDACTED]"));
        }
        d.field("nodelay", &self.nodelay)
            .field("keepalive", &self.keepalive)
            .field("idle_timeout", &self.idle_timeout)
            .field("reuse_addr", &self.reuse_addr)
            .finish()
    }
}

#[cfg(feature = "tcp")]
impl Default for TcpServerConfig {
    fn default() -> Self {
        Self {
            bind_address: "127.0.0.1:8080".parse().unwrap(),
            #[cfg(feature = "tcp-tls")]
            before_tls: None,
            #[cfg(feature = "tcp-tls")]
            cert_pem: None,
            #[cfg(feature = "tcp-tls")]
            client_ca: None,
            #[cfg(feature = "tcp-tls")]
            key_pem: None,
            nodelay: true,
            keepalive: Some(Duration::from_secs(60)),
            idle_timeout: Some(Duration::from_secs(300)),
            reuse_addr: true,
        }
    }
}

#[cfg(feature = "tcp")]
impl ProtocolConfig for TcpServerConfig {
    fn validate(&self) -> Result<(), ConfigError> {
        Ok(())
    }
}

#[cfg(feature = "tcp")]
impl DynProtocolConfig for TcpServerConfig {
    fn protocol_name(&self) -> &'static str {
        "tcp"
    }

    fn validate_dyn(&self) -> Result<(), ConfigError> {
        ProtocolConfig::validate(self)
    }
}

/// CONFIG New: Implement server-specific configuration
#[cfg(feature = "tcp")]
impl crate::protocol::adapter::DynServerConfig for TcpServerConfig {
    fn build_server_dyn(
        &self,
        limits: crate::transport::limits::ConnectionLimits,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        Box<dyn crate::connection::Server>,
                        crate::error::TransportError,
                    >,
                > + Send
                + '_,
        >,
    > {
        Box::pin(async move {
            let server = crate::protocol::adapter::ServerConfig::build_server(self, limits).await?;
            Ok(Box::new(server) as Box<dyn crate::connection::Server>)
        })
    }

    fn get_bind_address(&self) -> std::net::SocketAddr {
        self.bind_address
    }

    fn clone_server_dyn(&self) -> Box<dyn crate::protocol::adapter::DynServerConfig> {
        Box::new(self.clone())
    }
}

#[cfg(feature = "tcp")]
impl TcpServerConfig {
    /// Consume an optional application preamble inside the bounded TLS handshake pump.
    /// Returning an error rejects the connection before TLS.
    #[cfg(feature = "tcp-tls")]
    pub fn before_tls(mut self, hook: PrefixHook) -> Self {
        self.before_tls = Some(hook);
        self
    }

    /// Create new TCP server configuration
    pub fn new(bind_address: &str) -> Result<Self, ConfigError> {
        let addr = bind_address
            .parse()
            .map_err(|e| ConfigError::InvalidAddress {
                address: bind_address.to_string(),
                reason: format!("Invalid bind address: {}", e),
                source: Some(Box::new(e)),
            })?;

        Ok(Self {
            bind_address: addr,
            ..Self::default()
        })
    }

    /// Create default configuration (for scenarios requiring default address)
    pub fn default_config() -> Self {
        Self::default()
    }

    /// Set bind address
    pub fn bind_address<A: Into<std::net::SocketAddr>>(mut self, addr: A) -> Self {
        self.bind_address = addr.into();
        self
    }

    /// Set TCP_NODELAY option
    pub fn nodelay(mut self, nodelay: bool) -> Self {
        self.nodelay = nodelay;
        self
    }

    /// Set keepalive time
    pub fn keepalive(mut self, keepalive: Option<Duration>) -> Self {
        self.keepalive = keepalive;
        self
    }

    /// Set connection idle timeout
    pub fn idle_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.idle_timeout = timeout;
        self
    }

    /// Set address reuse
    pub fn reuse_addr(mut self, reuse: bool) -> Self {
        self.reuse_addr = reuse;
        self
    }

    /// Set the TLS certificate chain (PEM).
    #[cfg(feature = "tcp-tls")]
    pub fn cert_pem<S: Into<String>>(mut self, cert_pem: S) -> Self {
        self.cert_pem = Some(cert_pem.into());
        self
    }

    /// Set the TLS private key (PEM).
    #[cfg(feature = "tcp-tls")]
    pub fn key_pem<S: Into<String>>(mut self, key_pem: S) -> Self {
        self.key_pem = Some(key_pem.into());
        self
    }

    /// Require a client certificate issued by one of these PEM roots.
    #[cfg(feature = "tcp-tls")]
    pub fn require_client_ca_pem(mut self, roots: impl Into<String>) -> Self {
        self.client_ca = Some(roots.into());
        self
    }

    /// Whether this listener will negotiate TLS.
    #[cfg(feature = "tcp-tls")]
    pub fn is_tls_enabled(&self) -> bool {
        self.client_ca.is_some() || self.cert_pem.is_some() || self.key_pem.is_some()
    }

    /// Build configuration
    pub fn build(self) -> Result<Self, ConfigError> {
        self.validate()?;
        Ok(self)
    }
}

/// WebSocket server configuration
#[cfg(feature = "websocket")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebSocketServerConfig {
    #[serde(skip)]
    pub(crate) upgrade_hook: Option<UpgradeHook>,
    /// Bind address
    pub(crate) bind_address: std::net::SocketAddr,
    /// WebSocket path
    pub(crate) path: String,
    /// Supported sub-protocols
    pub(crate) subprotocols: Vec<String>,
    /// Ping interval
    pub(crate) ping_interval: Option<Duration>,
    /// Pong timeout
    pub(crate) pong_timeout: Duration,
    /// Connection idle timeout
    pub(crate) idle_timeout: Option<Duration>,
}

#[cfg(feature = "websocket")]
impl Default for WebSocketServerConfig {
    fn default() -> Self {
        Self {
            bind_address: "127.0.0.1:8080".parse().unwrap(),
            upgrade_hook: None,
            path: "/".to_string(),
            subprotocols: vec![crate::protocol::client_config::WS_SUBPROTOCOL_MSGTRANS.to_string()],
            ping_interval: Some(Duration::from_secs(30)),
            pong_timeout: Duration::from_secs(10),
            idle_timeout: Some(Duration::from_secs(300)),
        }
    }
}

#[cfg(feature = "websocket")]
impl ProtocolConfig for WebSocketServerConfig {
    fn validate(&self) -> Result<(), ConfigError> {
        Ok(())
    }
}

#[cfg(feature = "websocket")]
impl DynProtocolConfig for WebSocketServerConfig {
    fn protocol_name(&self) -> &'static str {
        "websocket"
    }

    fn validate_dyn(&self) -> Result<(), ConfigError> {
        ProtocolConfig::validate(self)
    }
}

/// CONFIG New: Implement WebSocket server-specific configuration
#[cfg(feature = "websocket")]
impl crate::protocol::adapter::DynServerConfig for WebSocketServerConfig {
    fn build_server_dyn(
        &self,
        limits: crate::transport::limits::ConnectionLimits,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        Box<dyn crate::connection::Server>,
                        crate::error::TransportError,
                    >,
                > + Send
                + '_,
        >,
    > {
        Box::pin(async move {
            let server = crate::protocol::adapter::ServerConfig::build_server(self, limits).await?;
            Ok(Box::new(server) as Box<dyn crate::connection::Server>)
        })
    }

    fn get_bind_address(&self) -> std::net::SocketAddr {
        self.bind_address
    }

    fn clone_server_dyn(&self) -> Box<dyn crate::protocol::adapter::DynServerConfig> {
        Box::new(self.clone())
    }
}

#[cfg(feature = "websocket")]
impl WebSocketServerConfig {
    /// Validate a peer and its upgrade headers. None rejects the upgrade.
    pub fn on_upgrade(
        mut self,
        hook: impl Fn(
                std::net::SocketAddr,
                &tokio_tungstenite::tungstenite::http::HeaderMap,
            ) -> Option<crate::IngressAddr>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        self.upgrade_hook = Some(UpgradeHook(std::sync::Arc::new(hook)));
        self
    }

    /// Create new WebSocket server configuration
    pub fn new(bind_address: &str) -> Result<Self, ConfigError> {
        let addr = bind_address
            .parse()
            .map_err(|e| ConfigError::InvalidAddress {
                address: bind_address.to_string(),
                reason: format!("Invalid bind address: {}", e),
                source: Some(Box::new(e)),
            })?;

        Ok(Self {
            bind_address: addr,
            ..Self::default()
        })
    }

    /// Create default configuration (for scenarios requiring default address)
    pub fn default_config() -> Self {
        Self::default()
    }

    /// Set bind address
    pub fn bind_address<A: Into<std::net::SocketAddr>>(mut self, addr: A) -> Self {
        self.bind_address = addr.into();
        self
    }

    /// Set WebSocket path
    pub fn path<S: Into<String>>(mut self, path: S) -> Self {
        self.path = path.into();
        self
    }

    /// Set supported sub-protocols
    pub fn subprotocols(mut self, protocols: Vec<String>) -> Self {
        self.subprotocols = protocols;
        self
    }

    /// Add sub-protocol
    pub fn add_subprotocol<S: Into<String>>(mut self, protocol: S) -> Self {
        self.subprotocols.push(protocol.into());
        self
    }

    /// Set ping interval
    pub fn ping_interval(mut self, interval: Option<Duration>) -> Self {
        self.ping_interval = interval;
        self
    }

    /// Set pong timeout
    pub fn pong_timeout(mut self, timeout: Duration) -> Self {
        self.pong_timeout = timeout;
        self
    }

    /// Set connection idle timeout
    pub fn idle_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.idle_timeout = timeout;
        self
    }

    /// Build configuration
    pub fn build(self) -> Result<Self, ConfigError> {
        self.validate()?;
        Ok(self)
    }
}

/// QUIC server configuration
///
/// NOTE: `key_pem` holds a real private key. `Debug` is implemented manually to
/// redact it, and it is excluded from `Serialize`. Do not add `#[derive(Debug)]`
/// or re-enable serialization of the key.
#[cfg(feature = "quic")]
#[derive(Clone, Serialize, Deserialize)]
pub struct QuicServerConfig {
    /// Bind address
    pub(crate) bind_address: std::net::SocketAddr,
    /// TLS certificate PEM content (optional, if None, auto-generate self-signed certificate)
    pub(crate) cert_pem: Option<String>,
    /// TLS private key PEM content (optional, if None, auto-generate self-signed certificate)
    #[serde(default, skip_serializing)]
    pub(crate) key_pem: Option<String>,
    /// Maximum concurrent streams
    pub(crate) max_concurrent_streams: u64,
    /// Maximum idle timeout
    pub(crate) max_idle_timeout: Duration,
    /// Keep-alive interval
    pub(crate) keep_alive_interval: Option<Duration>,
    /// Initial RTT estimate
    pub(crate) initial_rtt: Duration,
    /// Receive window size
    pub(crate) receive_window: u32,
    /// Send window size
    pub(crate) send_window: u32,
}

/// Manual `Debug` so the private key can never reach a log line, a panic
/// message, or a config dump. Only whether a key is present is reported.
#[cfg(feature = "quic")]
impl std::fmt::Debug for QuicServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuicServerConfig")
            .field("bind_address", &self.bind_address)
            .field("cert_pem", &self.cert_pem.as_ref().map(|_| "[present]"))
            .field("key_pem", &self.key_pem.as_ref().map(|_| "[REDACTED]"))
            .field("max_concurrent_streams", &self.max_concurrent_streams)
            .field("max_idle_timeout", &self.max_idle_timeout)
            .field("keep_alive_interval", &self.keep_alive_interval)
            .field("initial_rtt", &self.initial_rtt)
            .field("receive_window", &self.receive_window)
            .field("send_window", &self.send_window)
            .finish()
    }
}

#[cfg(feature = "quic")]
impl Default for QuicServerConfig {
    fn default() -> Self {
        Self {
            bind_address: "127.0.0.1:8080".parse().unwrap(),
            cert_pem: None,
            key_pem: None,
            max_concurrent_streams: 100,
            max_idle_timeout: Duration::from_secs(30),
            keep_alive_interval: Some(Duration::from_secs(15)),
            initial_rtt: Duration::from_millis(100),
            receive_window: 1024 * 1024, // 1MB
            send_window: 1024 * 1024,    // 1MB
        }
    }
}

#[cfg(feature = "quic")]
impl ProtocolConfig for QuicServerConfig {
    fn validate(&self) -> Result<(), ConfigError> {
        // Idle timeout must be representable as a QUIC transport parameter —
        // previously an absurd value panicked deep inside the factory path.
        if quinn::IdleTimeout::try_from(self.max_idle_timeout).is_err() {
            return Err(ConfigError::InvalidValue {
                field: "max_idle_timeout".to_string(),
                value: format!("{:?}", self.max_idle_timeout),
                reason: "exceeds the QUIC varint range".to_string(),
                suggestion: "use an idle timeout below ~2^62 milliseconds".to_string(),
            });
        }
        crate::protocol::client_config::validate_quic_stream_count(self.max_concurrent_streams)?;
        // A certificate without its key (or vice versa) is a configuration
        // mistake — previously it silently fell back to a self-signed cert.
        // Empty strings are the legacy spelling of "no PEM" (insecure()).
        let cert = self.cert_pem.as_deref().filter(|s| !s.is_empty());
        let key = self.key_pem.as_deref().filter(|s| !s.is_empty());
        match (cert, key) {
            (Some(_), None) | (None, Some(_)) => {
                return Err(ConfigError::MissingRequiredField {
                    field: "cert_pem/key_pem".to_string(),
                    suggestion: "provide both PEM strings, or neither (self-signed)".to_string(),
                });
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(feature = "quic")]
impl DynProtocolConfig for QuicServerConfig {
    fn protocol_name(&self) -> &'static str {
        "quic"
    }

    fn validate_dyn(&self) -> Result<(), ConfigError> {
        ProtocolConfig::validate(self)
    }
}

/// 🔧 New addition: Implement QUIC server-specific configuration
#[cfg(feature = "quic")]
impl crate::protocol::adapter::DynServerConfig for QuicServerConfig {
    fn build_server_dyn(
        &self,
        limits: crate::transport::limits::ConnectionLimits,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        Box<dyn crate::connection::Server>,
                        crate::error::TransportError,
                    >,
                > + Send
                + '_,
        >,
    > {
        Box::pin(async move {
            let server = crate::protocol::adapter::ServerConfig::build_server(self, limits).await?;
            Ok(Box::new(server) as Box<dyn crate::connection::Server>)
        })
    }

    fn get_bind_address(&self) -> std::net::SocketAddr {
        self.bind_address
    }

    fn clone_server_dyn(&self) -> Box<dyn crate::protocol::adapter::DynServerConfig> {
        Box::new(self.clone())
    }
}

#[cfg(feature = "quic")]
impl QuicServerConfig {
    /// Create new QUIC server configuration
    pub fn new(bind_address: &str) -> Result<Self, ConfigError> {
        let addr = bind_address
            .parse()
            .map_err(|e| ConfigError::InvalidAddress {
                address: bind_address.to_string(),
                reason: format!("Invalid bind address: {}", e),
                source: Some(Box::new(e)),
            })?;

        Ok(Self {
            bind_address: addr,
            ..Self::default()
        })
    }

    /// Create default configuration (for scenarios requiring default address)
    pub fn default_config() -> Self {
        Self::default()
    }

    /// Set bind address
    pub fn bind_address<A: Into<std::net::SocketAddr>>(mut self, addr: A) -> Self {
        self.bind_address = addr.into();
        self
    }

    /// Set TLS certificate PEM
    pub fn cert_pem<S: Into<String>>(mut self, cert_pem: S) -> Self {
        self.cert_pem = Some(cert_pem.into());
        self
    }

    /// Set TLS private key PEM
    pub fn key_pem<S: Into<String>>(mut self, key_pem: S) -> Self {
        self.key_pem = Some(key_pem.into());
        self
    }

    /// 设置最大并发流数
    pub fn max_concurrent_streams(mut self, count: u64) -> Self {
        self.max_concurrent_streams = count;
        self
    }

    /// 设置最大空闲超时
    pub fn max_idle_timeout(mut self, timeout: Duration) -> Self {
        self.max_idle_timeout = timeout;
        self
    }

    /// 设置keepalive间隔
    pub fn keep_alive_interval(mut self, interval: Option<Duration>) -> Self {
        self.keep_alive_interval = interval;
        self
    }

    /// 设置初始RTT估值
    pub fn initial_rtt(mut self, rtt: Duration) -> Self {
        self.initial_rtt = rtt;
        self
    }

    /// 设置接收窗口大小
    pub fn receive_window(mut self, window: u32) -> Self {
        self.receive_window = window;
        self
    }

    /// 设置发送窗口大小
    pub fn send_window(mut self, window: u32) -> Self {
        self.send_window = window;
        self
    }

    /// 构建配置
    pub fn build(self) -> Result<Self, ConfigError> {
        self.validate()?;
        Ok(self)
    }

    /// 创建测试用的不安全配置
    pub fn insecure(bind_address: &str) -> Result<Self, ConfigError> {
        Ok(Self::new(bind_address)?
            .cert_pem("") // 空证书表示使用自签名
            .key_pem("")) // 空私钥表示使用自签名
    }
}

#[cfg(all(test, feature = "websocket", feature = "quic"))]
mod merge_and_validate_tests {
    use super::*;
    use crate::protocol::ProtocolConfig;

    /// User configuration must be REJECTED by validate, never panic later in
    /// the factory path.
    #[test]
    fn quic_validate_rejects_invalid_user_config() {
        let huge_idle = QuicServerConfig::default().max_idle_timeout(Duration::MAX);
        assert!(
            huge_idle.validate().is_err(),
            "oversized idle must be rejected"
        );

        let zero_streams = QuicServerConfig::default().max_concurrent_streams(0);
        assert!(
            zero_streams.validate().is_err(),
            "zero streams must be rejected"
        );

        let partial = QuicServerConfig::default().cert_pem("---CERT---");
        assert!(
            partial.validate().is_err(),
            "cert without key must be rejected"
        );

        // Legacy empty-PEM spelling of self-signed stays valid.
        let legacy = QuicServerConfig::insecure("127.0.0.1:0").expect("cfg");
        assert!(legacy.validate().is_ok(), "empty-PEM self-signed must pass");
        assert!(QuicServerConfig::default().validate().is_ok());
    }

    /// RFC 9000 caps stream-count transport parameters at 2^60. The varint
    /// range goes to 2^62-1, so values in the gap used to pass validation and
    /// then be rejected by the PEER during the handshake.
    #[test]
    fn quic_stream_count_cap_is_rfc9000_2_pow_60_on_both_sides() {
        use crate::protocol::client_config::QuicClientConfig;
        let cap = 1u64 << 60;

        let at_cap = QuicServerConfig::default().max_concurrent_streams(cap);
        assert!(at_cap.validate().is_ok(), "2^60 exactly is legal");
        let over = QuicServerConfig::default().max_concurrent_streams(cap + 1);
        assert!(over.validate().is_err(), "2^60+1 must be rejected");
        let in_gap = QuicServerConfig::default().max_concurrent_streams(1u64 << 61);
        assert!(
            in_gap.validate().is_err(),
            "varint-range-but-over-cap must be rejected"
        );

        // Client side shares the validator (previously it only checked zero).
        let client_over = QuicClientConfig::default().max_concurrent_streams(cap + 1);
        assert!(client_over.validate().is_err());
        let client_zero = QuicClientConfig::default().max_concurrent_streams(0);
        assert!(client_zero.validate().is_err());
        assert!(QuicClientConfig::default().validate().is_ok());
    }
}

#[cfg(all(test, feature = "quic"))]
mod quic_key_redaction_tests {
    use super::QuicServerConfig;

    const KEY: &str =
        "-----BEGIN PRIVATE KEY-----\nSUPERSECRETKEYMATERIAL\n-----END PRIVATE KEY-----";

    /// The private key must never reach a log line or panic message via `Debug`.
    #[test]
    fn debug_redacts_private_key() {
        let cfg = QuicServerConfig::new("127.0.0.1:9001")
            .expect("config")
            .cert_pem("-----BEGIN CERTIFICATE-----\nX\n-----END CERTIFICATE-----")
            .key_pem(KEY);
        let rendered = format!("{cfg:?}");
        assert!(!rendered.contains("SUPERSECRETKEYMATERIAL"));
        assert!(!rendered.contains("BEGIN PRIVATE KEY"));
        assert!(rendered.contains("[REDACTED]"));
    }

    /// The private key must not be serialized into any config dump.
    #[test]
    fn serialization_omits_private_key() {
        let cfg = QuicServerConfig::new("127.0.0.1:9001")
            .expect("config")
            .key_pem(KEY);
        let json = serde_json::to_string(&cfg).expect("serialize");
        assert!(!json.contains("SUPERSECRETKEYMATERIAL"));
        assert!(!json.contains("key_pem"));
    }
}
