use bytes::{Bytes, BytesMut};

const MAX_DECOMPRESSED_PAYLOAD_SIZE: usize = 16 * 1024 * 1024;

/// Packet types - simplified to 3 core types
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PacketType {
    /// One-way message (no reply required)
    OneWay = 0,
    /// Request (reply required)
    Request = 1,
    /// Response message
    Response = 2,
}

impl PacketType {
    /// Backward compatibility: Data type alias
    pub const Data: PacketType = PacketType::OneWay;
}

impl TryFrom<u8> for PacketType {
    type Error = PacketError;
    /// Strict wire decoding: an unknown packet type is a protocol error, not
    /// a silent OneWay. (The 1.x `From<u8>` fallback let corrupt or foreign
    /// frames masquerade as valid messages.)
    fn try_from(value: u8) -> Result<Self, PacketError> {
        match value {
            0 => Ok(PacketType::OneWay),
            1 => Ok(PacketType::Request),
            2 => Ok(PacketType::Response),
            other => Err(PacketError::InvalidHeader(format!(
                "invalid packet_type: {other}"
            ))),
        }
    }
}

impl From<PacketType> for u8 {
    fn from(packet_type: PacketType) -> Self {
        packet_type as u8
    }
}

/// Compression types
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CompressionType {
    None = 0,
    Zstd = 1,
    Zlib = 2,
}

impl TryFrom<u8> for CompressionType {
    type Error = PacketError;
    /// Strict wire decoding: an unknown compression id is a protocol error,
    /// not a silent None (which would deliver undecompressed garbage).
    fn try_from(value: u8) -> Result<Self, PacketError> {
        match value {
            0 => Ok(CompressionType::None),
            1 => Ok(CompressionType::Zstd),
            2 => Ok(CompressionType::Zlib),
            other => Err(PacketError::InvalidHeader(format!(
                "invalid compression: {other}"
            ))),
        }
    }
}

impl From<CompressionType> for u8 {
    fn from(compression: CompressionType) -> Self {
        compression as u8
    }
}

/// How a protocol adapter treats a frame it cannot decode as a msgtrans packet.
///
/// The default is `Strict` (2.0): undecodable frames — including WebSocket
/// text frames — are a protocol error and close the connection, matching how
/// the TCP adapter has always handled a malformed first packet and matching
/// the TypeScript SDK's defaults. `Lenient` preserves the 1.x WebSocket/QUIC
/// behavior of delivering undecodable bytes as a raw one-way message and is
/// opt-in for debugging/legacy peers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum FramePolicy {
    /// Deliver undecodable bytes as a raw one-way message (1.x behavior).
    Lenient = 0,
    /// Treat undecodable frames as a protocol error and close the connection
    /// (default).
    #[default]
    Strict = 1,
}

impl FramePolicy {
    /// Internal-only round-trip helper. The adapters stash the active policy in
    /// an `AtomicU8` and read it back on the hot path; the stored byte is always
    /// a value produced by `self as u8`, so the fallback is never reached in
    /// practice. Kept `pub(crate)` (not a public `From<u8>`) so no external
    /// caller can silently downgrade an unknown byte to `Lenient`.
    pub(crate) fn from_u8(value: u8) -> Self {
        match value {
            1 => FramePolicy::Strict,
            _ => FramePolicy::Lenient,
        }
    }
}

/// Limits enforced while decoding frames from untrusted input.
///
/// The declared lengths in a header are attacker-controlled: without a cap, a
/// 16-byte header claiming a ~4 GiB payload would make a streaming caller
/// buffer forever (and on 32-bit targets, unchecked length arithmetic could
/// overflow). Exceeding the limit is a hard [`PacketError::FrameTooLarge`],
/// never "keep waiting for more bytes".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeLimits {
    /// Maximum total frame size in bytes (fixed header + metadata + payload).
    pub max_frame_size: usize,
    /// Maximum payload size in bytes. Checked from the fixed header alone, so
    /// an oversized frame is refused BEFORE its payload is awaited/buffered.
    pub max_payload_size: usize,
    /// Maximum metadata size in bytes (the wire field is u16, so
    /// values above 65535 cannot occur; a tighter cap rejects earlier).
    pub max_ext_header_size: usize,
}

/// Default frame cap: matches the decompression bomb cap.
pub const DEFAULT_MAX_FRAME_SIZE: usize = 16 * 1024 * 1024;

/// The fixed header is 16 bytes (see `WIRE_FORMAT.md`). Named here so the
/// framing caps can be derived from payload/metadata caps instead of being
/// three independent numbers that can disagree.
pub(crate) const FIXED_HEADER_SIZE: usize = 16;

impl Default for DecodeLimits {
    fn default() -> Self {
        Self {
            max_frame_size: DEFAULT_MAX_FRAME_SIZE,
            max_payload_size: DEFAULT_MAX_FRAME_SIZE,
            max_ext_header_size: u16::MAX as usize,
        }
    }
}

/// Reserved field flags
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReservedFlags(u16);

impl ReservedFlags {
    /// Create empty flags
    pub fn new() -> Self {
        Self(0)
    }

    /// Set fragmentation flag
    pub fn fragmented(mut self, fragmented: bool) -> Self {
        if fragmented {
            self.0 |= 0x0001;
        } else {
            self.0 &= !0x0001;
        }
        self
    }

    /// Check if fragmented
    pub fn is_fragmented(&self) -> bool {
        (self.0 & 0x0001) != 0
    }

    /// Set priority flag
    pub fn priority(mut self, high_priority: bool) -> Self {
        if high_priority {
            self.0 |= 0x0002;
        } else {
            self.0 &= !0x0002;
        }
        self
    }

    /// Check if high priority
    pub fn is_high_priority(&self) -> bool {
        (self.0 & 0x0002) != 0
    }

    /// Set route tag
    pub fn route_tag(mut self, has_route: bool) -> Self {
        if has_route {
            self.0 |= 0x0004;
        } else {
            self.0 &= !0x0004;
        }
        self
    }

    /// Check if has route tag
    pub fn has_route_tag(&self) -> bool {
        (self.0 & 0x0004) != 0
    }

    /// Get raw value
    pub fn raw(&self) -> u16 {
        self.0
    }

    /// Create from raw value
    pub fn from_raw(value: u16) -> Self {
        Self(value)
    }
}

impl Default for ReservedFlags {
    fn default() -> Self {
        Self::new()
    }
}

/// 16-byte fixed header - optimized field order
/// Fixed-size wire header metadata.
///
/// 2.0: the redundant `metadata_length`/`payload_len` fields were REMOVED — they
/// are derived from the actual `metadata`/`payload` at encode time, so the
/// header can no longer disagree with the body it describes (the old public
/// fields let a caller truncate a length while the body kept its full bytes,
/// producing a frame the strict decoder rejected). Internal-only; the public
/// surface is the accessors on [`Packet`].
#[repr(C)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FixedHeader {
    pub version: u8,
    pub compression: CompressionType,
    pub packet_type: PacketType,
    pub biz_type: u8,
    pub message_id: u32,
    pub reserved: ReservedFlags,
}

impl FixedHeader {
    pub fn new(packet_type: PacketType, message_id: u32) -> Self {
        Self {
            version: 1,
            compression: CompressionType::None,
            packet_type,
            biz_type: 0,
            message_id,
            reserved: ReservedFlags::new(),
        }
    }

    /// Serialize to 16 wire bytes, with the two length fields supplied by the
    /// caller from the ACTUAL body lengths (validated by `Packet::try_encode`).
    pub fn to_bytes(&self, metadata_length: u16, payload_len: u32) -> [u8; 16] {
        let mut bytes = [0u8; 16];
        bytes[0] = self.version;
        bytes[1] = u8::from(self.compression);
        bytes[2] = u8::from(self.packet_type);
        bytes[3] = self.biz_type;
        bytes[4..8].copy_from_slice(&self.message_id.to_be_bytes());
        bytes[8..10].copy_from_slice(&metadata_length.to_be_bytes());
        bytes[10..14].copy_from_slice(&payload_len.to_be_bytes());
        bytes[14..16].copy_from_slice(&self.reserved.raw().to_be_bytes());
        bytes
    }

    /// Parse the 16-byte header, returning it alongside the declared metadata
    /// and payload lengths (the caller uses them to bound the body).
    pub fn from_bytes(bytes: &[u8]) -> Result<(Self, u16, u32), PacketError> {
        if bytes.len() < 16 {
            return Err(PacketError::InvalidHeader("Header too short".to_string()));
        }

        let version = bytes[0];
        if version != 1 {
            return Err(PacketError::UnsupportedVersion(version));
        }

        let compression = CompressionType::try_from(bytes[1])?;
        let packet_type = PacketType::try_from(bytes[2])?;
        let biz_type = bytes[3];

        let message_id = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let metadata_length = u16::from_be_bytes([bytes[8], bytes[9]]);
        let payload_len = u32::from_be_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]);
        let reserved = ReservedFlags::from_raw(u16::from_be_bytes([bytes[14], bytes[15]]));

        Ok((
            Self {
                version,
                compression,
                packet_type,
                biz_type,
                message_id,
                reserved,
            },
            metadata_length,
            payload_len,
        ))
    }
}

/// Packet structure
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// Fixed header metadata. Crate-internal; external access is via the
    /// accessor methods (`message_id()`, `packet_type()`, `biz_type()`, ...).
    pub(crate) header: FixedHeader,
    /// Metadata. `Bytes` so `decode_one_from` can slice it from an
    /// owned buffer and encoding can hand it over without a copy.
    pub(crate) metadata: Bytes,
    /// Payload data. `Bytes` so `decode_one_from` slices it from an owned
    /// buffer (zero-copy) and encoding hands the buffer over without a copy.
    /// The borrowed `decode_one`/`from_bytes` path copies the body out.
    pub(crate) payload: Bytes,
}

/// The validated on-wire layout of one frame (header + body ranges).
struct FrameLayout {
    header: FixedHeader,
    metadata_length: u16,
    payload_len: u32,
    ext_end: usize,
    total: usize,
}

impl Packet {
    /// Create new packet
    pub fn new(packet_type: PacketType, message_id: u32) -> Self {
        Self {
            header: FixedHeader::new(packet_type, message_id),
            metadata: Bytes::new(),
            payload: Bytes::new(),
        }
    }

    /// Create one-way message
    pub fn one_way(message_id: u32, payload: impl Into<Bytes>) -> Self {
        let mut packet = Self::new(PacketType::OneWay, message_id);
        packet.set_payload(payload);
        packet
    }

    /// Create request message
    pub fn request(message_id: u32, payload: impl Into<Bytes>) -> Self {
        let mut packet = Self::new(PacketType::Request, message_id);
        packet.set_payload(payload);
        packet
    }

    /// Create response message
    pub fn response(message_id: u32, payload: impl Into<Bytes>) -> Self {
        let mut packet = Self::new(PacketType::Response, message_id);
        packet.set_payload(payload);
        packet
    }

    /// Create response message carrying the request's biz_type.
    pub fn response_with_biz(message_id: u32, biz_type: u8, payload: impl Into<Bytes>) -> Self {
        let mut packet = Self::response(message_id, payload);
        packet.header.biz_type = biz_type;
        packet
    }

    /// Set payload.
    pub fn set_payload(&mut self, payload: impl Into<Bytes>) {
        self.payload = payload.into();
    }

    /// Set message ID
    pub fn set_message_id(&mut self, message_id: u32) {
        self.header.message_id = message_id;
    }

    /// Set packet type
    pub fn set_packet_type(&mut self, packet_type: PacketType) {
        self.header.packet_type = packet_type;
    }

    /// Set metadata. Oversized values are rejected at `try_encode`,
    /// never silently truncated (the 1.x `as u16` cast is gone).
    pub fn set_metadata(&mut self, metadata: impl Into<Bytes>) {
        self.metadata = metadata.into();
    }

    /// Compatibility alias for [`Self::set_metadata`].
    pub fn set_ext_header(&mut self, metadata: impl Into<Bytes>) {
        self.set_metadata(metadata)
    }

    /// Set compression type
    pub fn set_compression(&mut self, compression: CompressionType) {
        self.header.compression = compression;
    }

    /// Set fragmentation flag
    pub fn set_fragmented(&mut self, fragmented: bool) {
        self.header.reserved = self.header.reserved.fragmented(fragmented);
    }

    /// Set priority
    pub fn set_priority(&mut self, high_priority: bool) {
        self.header.reserved = self.header.reserved.priority(high_priority);
    }

    /// Set business type
    pub fn set_biz_type(&mut self, biz_type: u8) {
        self.header.biz_type = biz_type;
    }

    /// Get business type
    pub fn biz_type(&self) -> u8 {
        self.header.biz_type
    }

    /// Get compression type
    pub fn compression(&self) -> CompressionType {
        self.header.compression
    }

    /// Check if fragmented
    pub fn is_fragmented(&self) -> bool {
        self.header.reserved.is_fragmented()
    }

    /// Check if high priority
    pub fn is_high_priority(&self) -> bool {
        self.header.reserved.is_high_priority()
    }

    /// Set route tag
    pub fn set_route_tag(&mut self, has_route: bool) {
        self.header.reserved = self.header.reserved.route_tag(has_route);
    }

    /// Set the raw reserved flags directly.
    pub fn set_reserved(&mut self, reserved: ReservedFlags) {
        self.header.reserved = reserved;
    }

    /// Check if has route tag
    pub fn has_route_tag(&self) -> bool {
        self.header.reserved.has_route_tag()
    }

    /// Compress payload
    pub fn compress_payload(&mut self) -> Result<(), PacketError> {
        let compression = self.header.compression;
        if compression == CompressionType::None {
            return Ok(());
        }

        self.payload = Bytes::from(Self::compress_data(&self.payload, compression)?);
        Ok(())
    }

    /// Decompress payload
    pub fn decompress_payload(&mut self) -> Result<(), PacketError> {
        self.decompress_payload_with_limit(MAX_DECOMPRESSED_PAYLOAD_SIZE)
    }

    pub(crate) fn decompress_payload_with_limit(
        &mut self,
        max_size: usize,
    ) -> Result<(), PacketError> {
        let compression = self.header.compression;
        if compression == CompressionType::None {
            return Ok(());
        }

        self.payload = Bytes::from(Self::decompress_data_with_limit(
            &self.payload,
            compression,
            max_size,
        )?);
        Ok(())
    }

    /// The single, fallible encoder: serialize to wire `Bytes`.
    ///
    /// The header's length fields are written from the ACTUAL `metadata`/
    /// `payload` lengths, and metadata above `u16::MAX` or a payload above
    /// `u32::MAX` is a hard [`PacketError::FrameTooLarge`] — never a silent
    /// truncation that would desync the header from the body. This is the only
    /// public encoding entry point (the infallible 1.x `to_bytes` is gone).
    pub fn try_encode(&self) -> Result<Bytes, PacketError> {
        let ext_len = self.metadata.len();
        if ext_len > u16::MAX as usize {
            return Err(PacketError::FrameTooLarge {
                declared: ext_len as u64,
                limit: u16::MAX as usize,
            });
        }
        let payload_len = self.payload.len();
        if payload_len > u32::MAX as usize {
            return Err(PacketError::FrameTooLarge {
                declared: payload_len as u64,
                limit: u32::MAX as usize,
            });
        }

        let mut buf = BytesMut::with_capacity(16 + ext_len + payload_len);
        buf.extend_from_slice(&self.header.to_bytes(ext_len as u16, payload_len as u32));
        if !self.metadata.is_empty() {
            buf.extend_from_slice(&self.metadata);
        }
        buf.extend_from_slice(&self.payload);
        Ok(buf.freeze())
    }

    /// Deserialize from byte array
    /// Decode exactly one packet: the buffer must contain one complete packet
    /// and NOTHING else. Trailing bytes are a protocol error — a datagram or
    /// message frame carrying extra bytes is malformed, not "a packet plus
    /// noise to ignore". Framed transports (WebSocket messages, QUIC length-
    /// prefixed frames) use this; byte streams use [`Self::decode_one`].
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PacketError> {
        Self::decode_exact(bytes)
    }

    /// See [`Self::from_bytes`] (alias with the explicit 2.0 name).
    pub fn decode_exact(bytes: &[u8]) -> Result<Self, PacketError> {
        Self::decode_exact_with(bytes, &DecodeLimits::default())
    }

    /// [`Self::decode_exact`] with explicit limits.
    pub fn decode_exact_with(bytes: &[u8], limits: &DecodeLimits) -> Result<Self, PacketError> {
        match Self::decode_one_with(bytes, limits)? {
            Some((packet, consumed)) => {
                if consumed != bytes.len() {
                    return Err(PacketError::InvalidPacket(format!(
                        "trailing bytes after packet: consumed {consumed} of {}",
                        bytes.len()
                    )));
                }
                Ok(packet)
            }
            None => Err(PacketError::InvalidPacket(format!(
                "packet incomplete: {} bytes",
                bytes.len()
            ))),
        }
    }

    /// Try to decode ONE packet from the front of a byte stream.
    ///
    /// - `Ok(Some((packet, consumed)))` — a complete packet was decoded from
    ///   `bytes[..consumed]`; the caller advances its buffer by `consumed`.
    /// - `Ok(None)` — not enough bytes yet for a complete packet (need more).
    /// - `Err(..)` — the front of the buffer is not a valid packet (bad
    ///   version / packet_type / compression); the stream is unrecoverable.
    pub fn decode_one(bytes: &[u8]) -> Result<Option<(Self, usize)>, PacketError> {
        Self::decode_one_with(bytes, &DecodeLimits::default())
    }

    /// [`Self::decode_one`] with explicit limits.
    pub fn decode_one_with(
        bytes: &[u8],
        limits: &DecodeLimits,
    ) -> Result<Option<(Self, usize)>, PacketError> {
        // Copies the body out of the borrowed slice. For a true zero-copy
        // decode from an owned buffer, use [`Self::decode_one_from`].
        let Some(layout) = Self::frame_layout(bytes, limits)? else {
            return Ok(None);
        };
        let metadata = if layout.metadata_length > 0 {
            Bytes::copy_from_slice(&bytes[16..layout.ext_end])
        } else {
            Bytes::new()
        };
        let payload = if layout.payload_len > 0 {
            Bytes::copy_from_slice(&bytes[layout.ext_end..layout.total])
        } else {
            Bytes::new()
        };
        Ok(Some((
            Self {
                header: layout.header,
                metadata,
                payload,
            },
            layout.total,
        )))
    }

    /// Decode ONE packet from an owned [`Bytes`] buffer, slicing the body
    /// instead of copying it — the true zero-copy decode path.
    ///
    /// Semantics match [`Self::decode_one`]: `Ok(Some((packet, consumed)))`,
    /// `Ok(None)` when more bytes are needed, `Err` on an invalid/oversized
    /// frame. The returned packet's `metadata`/`payload` are `Bytes` slices
    /// that share `buf`'s allocation (ref-counted), so no payload copy occurs.
    pub fn decode_one_from(
        buf: &Bytes,
        limits: &DecodeLimits,
    ) -> Result<Option<(Self, usize)>, PacketError> {
        let Some(layout) = Self::frame_layout(buf, limits)? else {
            return Ok(None);
        };
        let metadata = if layout.metadata_length > 0 {
            buf.slice(16..layout.ext_end)
        } else {
            Bytes::new()
        };
        let payload = if layout.payload_len > 0 {
            buf.slice(layout.ext_end..layout.total)
        } else {
            Bytes::new()
        };
        Ok(Some((
            Self {
                header: layout.header,
                metadata,
                payload,
            },
            layout.total,
        )))
    }

    /// The total on-wire length of the frame at the front of `bytes`, or
    /// `Ok(None)` when the buffer does not yet hold a complete frame. Lets a
    /// framed byte-stream reader (e.g. TCP) split exactly one frame off an
    /// owned buffer and then decode it zero-copy with [`Self::decode_exact_from`].
    pub fn frame_len(bytes: &[u8], limits: &DecodeLimits) -> Result<Option<usize>, PacketError> {
        Ok(Self::frame_layout(bytes, limits)?.map(|l| l.total))
    }

    /// Zero-copy decode of a `Bytes` holding EXACTLY one frame: the body is
    /// sliced from `frame` (ref-counted, no copy), and trailing bytes are a
    /// protocol error. Pair with [`Self::frame_len`] to carve the frame off a
    /// stream buffer.
    pub fn decode_exact_from(frame: &Bytes, limits: &DecodeLimits) -> Result<Self, PacketError> {
        match Self::decode_one_from(frame, limits)? {
            Some((packet, consumed)) => {
                if consumed != frame.len() {
                    return Err(PacketError::InvalidPacket(format!(
                        "trailing bytes after packet: consumed {consumed} of {}",
                        frame.len()
                    )));
                }
                Ok(packet)
            }
            None => Err(PacketError::InvalidPacket(format!(
                "packet incomplete: {} bytes",
                frame.len()
            ))),
        }
    }

    /// Parse and limit-check the fixed header, returning the frame layout, or
    /// `Ok(None)` when the buffer does not yet hold a complete frame. Shared by
    /// the borrowed ([`Self::decode_one_with`]) and owned
    /// ([`Self::decode_one_from`]) decoders.
    fn frame_layout(
        bytes: &[u8],
        limits: &DecodeLimits,
    ) -> Result<Option<FrameLayout>, PacketError> {
        if bytes.len() < 16 {
            return Ok(None);
        }
        // Parse fixed header (validates version, packet_type, compression) and
        // the two declared body lengths (no longer stored in the header).
        let (header, metadata_length, payload_len) = FixedHeader::from_bytes(&bytes[0..16])?;

        // Length arithmetic in u64: the declared lengths are attacker-
        // controlled, and `16 + ext + payload` in usize wraps on 32-bit
        // targets for payload_len near u32::MAX (reversed slice range =>
        // panic). u64 cannot overflow here (16 + u16::MAX + u32::MAX).
        let declared = 16u64 + metadata_length as u64 + payload_len as u64;
        // All limits are enforced from the fixed header alone, BEFORE any
        // Ok(None): a frame that must never be accepted is refused up front,
        // not buffered toward its declared size first. Hard errors, not
        // "incomplete".
        if payload_len as u64 > limits.max_payload_size as u64 {
            return Err(PacketError::FrameTooLarge {
                declared: payload_len as u64,
                limit: limits.max_payload_size,
            });
        }
        if metadata_length as usize > limits.max_ext_header_size {
            return Err(PacketError::FrameTooLarge {
                declared: metadata_length as u64,
                limit: limits.max_ext_header_size,
            });
        }
        if declared > limits.max_frame_size as u64 {
            return Err(PacketError::FrameTooLarge {
                declared,
                limit: limits.max_frame_size,
            });
        }
        // Fits in usize: bounded by max_frame_size, which is a usize.
        let total = declared as usize;
        let ext_end = 16 + metadata_length as usize;
        if bytes.len() < total {
            return Ok(None);
        }
        Ok(Some(FrameLayout {
            header,
            metadata_length,
            payload_len,
            ext_end,
            total,
        }))
    }

    /// Get packet type
    pub fn packet_type(&self) -> PacketType {
        self.header.packet_type
    }

    /// Get message ID
    pub fn message_id(&self) -> u32 {
        self.header.message_id
    }

    /// Get payload size
    pub fn payload_len(&self) -> usize {
        self.payload.len()
    }

    /// Protocol version.
    pub fn version(&self) -> u8 {
        self.header.version
    }

    /// Reserved flags (fragmentation / priority / route tag).
    pub fn reserved(&self) -> ReservedFlags {
        self.header.reserved
    }

    /// Payload bytes (read-only, zero-copy handle).
    pub fn payload(&self) -> &Bytes {
        &self.payload
    }

    /// Take ownership of the payload bytes, consuming the packet — the
    /// zero-copy way to forward a received payload into a response.
    pub fn into_payload(self) -> Bytes {
        self.payload
    }

    /// Metadata bytes (empty when absent).
    pub fn metadata(&self) -> &[u8] {
        &self.metadata
    }

    /// Compatibility alias for [`Self::metadata`].
    pub fn ext_header(&self) -> &[u8] {
        self.metadata()
    }

    /// Metadata size.
    pub fn metadata_length(&self) -> usize {
        self.metadata.len()
    }

    /// Compatibility alias for [`Self::metadata_length`].
    pub fn ext_header_len(&self) -> usize {
        self.metadata_length()
    }

    /// Get total size
    pub fn total_len(&self) -> usize {
        16 + self.metadata.len() + self.payload.len()
    }

    /// Get string representation of payload (if valid UTF-8)
    pub fn payload_as_string(&self) -> Option<String> {
        String::from_utf8(self.payload.to_vec()).ok()
    }

    /// Compress data
    fn compress_data(data: &[u8], compression: CompressionType) -> Result<Vec<u8>, PacketError> {
        match compression {
            CompressionType::None => Ok(data.to_vec()),
            CompressionType::Zlib => {
                #[cfg(feature = "flate2")]
                {
                    use flate2::{write::ZlibEncoder, Compression};
                    use std::io::Write;

                    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
                    encoder
                        .write_all(data)
                        .map_err(|e| PacketError::CompressionError(e.to_string()))?;
                    encoder
                        .finish()
                        .map_err(|e| PacketError::CompressionError(e.to_string()))
                }
                #[cfg(not(feature = "flate2"))]
                Err(PacketError::UnsupportedCompression(
                    "flate2 feature not enabled".to_string(),
                ))
            }
            CompressionType::Zstd => {
                #[cfg(feature = "zstd")]
                {
                    zstd::bulk::compress(data, 3)
                        .map_err(|e| PacketError::CompressionError(e.to_string()))
                }
                #[cfg(not(feature = "zstd"))]
                Err(PacketError::UnsupportedCompression(
                    "zstd feature not enabled".to_string(),
                ))
            }
        }
    }

    /// Decompress data
    #[cfg(test)]
    fn decompress_data(data: &[u8], compression: CompressionType) -> Result<Vec<u8>, PacketError> {
        Self::decompress_data_with_limit(data, compression, MAX_DECOMPRESSED_PAYLOAD_SIZE)
    }

    fn decompress_data_with_limit(
        data: &[u8],
        compression: CompressionType,
        max_size: usize,
    ) -> Result<Vec<u8>, PacketError> {
        let _ = max_size; // Codec features can both be disabled.
        match compression {
            CompressionType::None => Ok(data.to_vec()),
            CompressionType::Zlib => {
                #[cfg(feature = "flate2")]
                {
                    use flate2::read::ZlibDecoder;
                    use std::io::Read;

                    let decoder = ZlibDecoder::new(data);
                    let mut result = Vec::new();
                    let limit = (max_size as u64).saturating_add(1);
                    decoder
                        .take(limit)
                        .read_to_end(&mut result)
                        .map_err(|e| PacketError::CompressionError(e.to_string()))?;
                    if result.len() > max_size {
                        return Err(PacketError::CompressionError(format!(
                            "decompressed payload exceeds {} bytes",
                            max_size
                        )));
                    }
                    Ok(result)
                }
                #[cfg(not(feature = "flate2"))]
                Err(PacketError::UnsupportedCompression(
                    "flate2 feature not enabled".to_string(),
                ))
            }
            CompressionType::Zstd => {
                #[cfg(feature = "zstd")]
                {
                    zstd::bulk::decompress(data, max_size)
                        .map_err(|e| PacketError::CompressionError(e.to_string()))
                }
                #[cfg(not(feature = "zstd"))]
                Err(PacketError::UnsupportedCompression(
                    "zstd feature not enabled".to_string(),
                ))
            }
        }
    }
}

/// Packet error type
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PacketError {
    #[error("Invalid header: {0}")]
    InvalidHeader(String),

    #[error("Invalid packet: {0}")]
    InvalidPacket(String),

    #[error("Unsupported version: {0}")]
    UnsupportedVersion(u8),

    #[error("Frame too large: declared {declared} bytes exceeds limit {limit}")]
    FrameTooLarge { declared: u64, limit: usize },

    #[error("Compression error: {0}")]
    CompressionError(String),

    #[error("Unsupported compression: {0}")]
    UnsupportedCompression(String),

    #[error("Serialization error: {0}")]
    SerializationError(String),
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_packet_type_conversion() {
        assert_eq!(u8::from(PacketType::OneWay), 0);
        assert_eq!(u8::from(PacketType::Request), 1);
        assert_eq!(u8::from(PacketType::Response), 2);

        assert_eq!(PacketType::try_from(0).unwrap(), PacketType::OneWay);
        assert_eq!(PacketType::try_from(1).unwrap(), PacketType::Request);
        assert_eq!(PacketType::try_from(2).unwrap(), PacketType::Response);
        // Strict: unknown values are protocol errors, never a silent OneWay.
        assert!(PacketType::try_from(3).is_err());
        assert!(PacketType::try_from(255).is_err());
    }

    #[test]
    fn test_compression_type_conversion() {
        assert_eq!(u8::from(CompressionType::None), 0);
        assert_eq!(u8::from(CompressionType::Zstd), 1);
        assert_eq!(u8::from(CompressionType::Zlib), 2);

        assert_eq!(CompressionType::try_from(0).unwrap(), CompressionType::None);
        assert_eq!(CompressionType::try_from(1).unwrap(), CompressionType::Zstd);
        assert_eq!(CompressionType::try_from(2).unwrap(), CompressionType::Zlib);
        // Strict: unknown values are protocol errors, never a silent None.
        assert!(CompressionType::try_from(3).is_err());
        assert!(CompressionType::try_from(255).is_err());
    }

    #[test]
    fn decode_one_from_slices_without_copying() {
        use bytes::Bytes;
        let p = Packet::request(7, b"payload".to_vec());
        let encoded = Bytes::from(p.try_encode().unwrap().to_vec());
        let (decoded, used) = Packet::decode_one_from(&encoded, &DecodeLimits::default())
            .unwrap()
            .expect("complete");
        assert_eq!(used, encoded.len());
        assert_eq!(decoded.message_id(), 7);
        assert_eq!(decoded.payload().as_ref(), b"payload");
        // The decoded payload shares the source allocation (zero-copy slice):
        // its pointer lies inside the source buffer's range.
        let base = encoded.as_ptr() as usize;
        let pl = decoded.payload().as_ptr() as usize;
        assert!(
            pl >= base && pl < base + encoded.len(),
            "payload must be a slice into the owned buffer, not a copy"
        );
        // Incomplete owned buffer -> Ok(None).
        assert!(
            Packet::decode_one_from(&encoded.slice(0..10), &DecodeLimits::default())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn decode_one_streams_and_reports_incomplete() {
        let a = Packet::one_way(1, b"aa".to_vec());
        let b = Packet::request(2, b"bbb".to_vec());
        let mut stream = a.try_encode().unwrap().to_vec();
        stream.extend_from_slice(&b.try_encode().unwrap());

        let (p1, used1) = Packet::decode_one(&stream).unwrap().expect("first");
        assert_eq!(p1.message_id(), 1);
        let (p2, used2) = Packet::decode_one(&stream[used1..])
            .unwrap()
            .expect("second");
        assert_eq!(p2.message_id(), 2);
        assert_eq!(used1 + used2, stream.len());

        // Truncated tail: incomplete, not an error.
        assert!(
            Packet::decode_one(&stream[..used1 + 5]).unwrap().is_none()
                || Packet::decode_one(&stream[used1..used1 + 5])
                    .unwrap()
                    .is_none()
        );
        assert!(Packet::decode_one(&[]).unwrap().is_none());
    }

    #[test]
    fn oversized_declared_frame_is_a_hard_error_not_incomplete() {
        // Header claims ~4 GiB payload: must be FrameTooLarge immediately —
        // Ok(None) would tell a streaming caller to keep buffering, and on
        // 32-bit targets the unchecked arithmetic used to wrap and panic.
        let mut bytes = Packet::request(1, b"hi".to_vec())
            .try_encode()
            .unwrap()
            .to_vec();
        bytes[10] = 0xFF;
        bytes[11] = 0xFF;
        bytes[12] = 0xFF;
        bytes[13] = 0xFF;
        assert!(matches!(
            Packet::decode_one(&bytes),
            Err(PacketError::FrameTooLarge { .. })
        ));
        assert!(matches!(
            Packet::decode_exact(&bytes),
            Err(PacketError::FrameTooLarge { .. })
        ));

        // A frame just over a custom limit errs; at the limit it decodes.
        let p = Packet::one_way(1, vec![0u8; 100]);
        let encoded = p.try_encode().unwrap();
        let tight = DecodeLimits {
            max_frame_size: encoded.len(),
            ..DecodeLimits::default()
        };
        assert!(Packet::decode_one_with(&encoded, &tight).unwrap().is_some());
        let too_tight = DecodeLimits {
            max_frame_size: encoded.len() - 1,
            ..DecodeLimits::default()
        };
        assert!(matches!(
            Packet::decode_one_with(&encoded, &too_tight),
            Err(PacketError::FrameTooLarge { .. })
        ));
    }

    #[test]
    fn per_field_limits_reject_from_the_header_alone() {
        // Payload one byte over the cap, only the 16-byte header present: the
        // decoder must refuse immediately instead of reporting "incomplete"
        // and letting the caller buffer the whole oversized payload.
        let limits = DecodeLimits {
            max_frame_size: 2 * 1024 * 1024,
            max_payload_size: 1024 * 1024,
            max_ext_header_size: 64 * 1024,
        };
        let mut header_only = Packet::one_way(1, Vec::new())
            .try_encode()
            .unwrap()
            .to_vec();
        let over = (1024 * 1024 + 1u32).to_be_bytes();
        header_only[10..14].copy_from_slice(&over);
        assert!(matches!(
            Packet::decode_one_with(&header_only, &limits),
            Err(PacketError::FrameTooLarge { declared, limit })
                if declared == 1024 * 1024 + 1 && limit == 1024 * 1024
        ));

        // Metadata over its own cap is likewise refused from the header
        // (the wire field is u16, so the cap must be below 65535 to bite).
        let mut header_only = Packet::one_way(1, Vec::new())
            .try_encode()
            .unwrap()
            .to_vec();
        header_only[8..10].copy_from_slice(&2048u16.to_be_bytes());
        let tight_ext = DecodeLimits {
            max_ext_header_size: 1024,
            ..limits
        };
        assert!(matches!(
            Packet::decode_one_with(&header_only, &tight_ext),
            Err(PacketError::FrameTooLarge { .. })
        ));

        // At the payload cap with the payload actually present: decodes.
        let p = Packet::one_way(2, vec![0u8; 1024]);
        let capped = DecodeLimits {
            max_payload_size: 1024,
            ..limits
        };
        assert!(Packet::decode_one_with(&p.try_encode().unwrap(), &capped)
            .unwrap()
            .is_some());
    }

    #[test]
    fn decode_exact_rejects_trailing_bytes_and_bad_headers() {
        let p = Packet::one_way(7, b"payload".to_vec());
        let mut bytes = p.try_encode().unwrap().to_vec();
        assert_eq!(Packet::decode_exact(&bytes).unwrap().message_id(), 7);

        bytes.push(0xFF); // trailing garbage
        assert!(Packet::decode_exact(&bytes).is_err());

        // Invalid packet_type on the wire is an error end-to-end.
        let mut bad = p.try_encode().unwrap().to_vec();
        bad[2] = 9;
        assert!(Packet::decode_exact(&bad).is_err());
        assert!(Packet::decode_one(&bad).is_err());
        // Invalid compression id likewise.
        let mut bad = p.try_encode().unwrap().to_vec();
        bad[1] = 9;
        assert!(Packet::decode_exact(&bad).is_err());
    }

    #[test]
    fn test_fixed_header_serialization() {
        let header = FixedHeader {
            version: 1,
            compression: CompressionType::Zstd,
            packet_type: PacketType::Request,
            biz_type: 0,
            message_id: 12345,
            reserved: ReservedFlags::new(),
        };

        // Lengths are supplied at encode and returned separately at decode.
        let bytes = header.to_bytes(8, 1024);
        let (recovered, ext_len, payload_len) = FixedHeader::from_bytes(&bytes).unwrap();

        assert_eq!(header, recovered);
        assert_eq!(ext_len, 8);
        assert_eq!(payload_len, 1024);
        assert_eq!(bytes.len(), 16);
    }

    #[test]
    fn test_packet_creation() {
        let mut packet = Packet::one_way(123, b"hello world".to_vec());
        packet.set_compression(CompressionType::Zstd);
        packet.set_fragmented(true);

        assert_eq!(packet.header.packet_type, PacketType::OneWay);
        assert_eq!(packet.header.message_id, 123);
        assert_eq!(packet.payload_len(), 11);
        assert_eq!(packet.header.compression, CompressionType::Zstd);
        assert!(packet.header.reserved.is_fragmented());
    }

    #[test]
    fn test_packet_serialization() {
        let packet = Packet::request(456, "test message");
        let bytes = packet.try_encode().unwrap();
        let recovered = Packet::from_bytes(&bytes).unwrap();

        assert_eq!(packet, recovered);
    }

    #[test]
    fn test_packet_with_ext_header() {
        let mut packet = Packet::response(789, "response data");
        packet.set_metadata(b"extension".to_vec());

        let bytes = packet.try_encode().unwrap();
        let recovered = Packet::from_bytes(&bytes).unwrap();

        assert_eq!(packet, recovered);
        assert_eq!(recovered.metadata(), b"extension");
    }

    #[test]
    fn test_compression() {
        let original_data = b"Hello, World! This is a test message for compression.".repeat(10);

        // Test no compression
        let compressed = Packet::compress_data(&original_data, CompressionType::None).unwrap();
        let decompressed = Packet::decompress_data(&compressed, CompressionType::None).unwrap();
        assert_eq!(original_data, decompressed);

        // Test Zlib compression (if enabled)
        #[cfg(feature = "flate2")]
        {
            let compressed = Packet::compress_data(&original_data, CompressionType::Zlib).unwrap();
            let decompressed = Packet::decompress_data(&compressed, CompressionType::Zlib).unwrap();
            assert_eq!(original_data, decompressed);
        }

        // Test Zstd compression (if enabled)
        #[cfg(feature = "zstd")]
        {
            let compressed = Packet::compress_data(&original_data, CompressionType::Zstd).unwrap();
            let decompressed = Packet::decompress_data(&compressed, CompressionType::Zstd).unwrap();
            assert_eq!(original_data, decompressed);
        }
    }

    #[cfg(feature = "flate2")]
    #[test]
    fn zlib_decompress_rejects_payload_over_limit() {
        // S3 regression: a small compressed blob that inflates past the 16MB cap
        // must be rejected instead of exhausting memory via unbounded read_to_end.
        use flate2::{write::ZlibEncoder, Compression};
        use std::io::Write;

        let bomb_input = vec![0u8; 17 * 1024 * 1024];
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&bomb_input).unwrap();
        let compressed = encoder.finish().unwrap();

        assert!(
            Packet::decompress_data(&compressed, CompressionType::Zlib).is_err(),
            "zlib decompression exceeding the cap must be rejected"
        );
    }

    #[cfg(feature = "zstd")]
    #[test]
    fn zstd_decompress_rejects_payload_over_limit() {
        // S3 regression for the zstd path (previously capped at 1MB, now 16MB).
        let bomb_input = vec![0u8; 17 * 1024 * 1024];
        let compressed = zstd::bulk::compress(&bomb_input, 3).unwrap();

        assert!(
            Packet::decompress_data(&compressed, CompressionType::Zstd).is_err(),
            "zstd decompression exceeding the cap must be rejected"
        );
    }

    #[test]
    fn test_reserved_flags() {
        let mut flags = ReservedFlags::new();
        assert!(!flags.is_fragmented());
        assert!(!flags.is_high_priority());
        assert!(!flags.has_route_tag());

        flags = flags.fragmented(true);
        assert!(flags.is_fragmented());

        flags = flags.priority(true);
        assert!(flags.is_high_priority());

        flags = flags.route_tag(true);
        assert!(flags.has_route_tag());
    }

    #[test]
    fn test_packet_creation_with_new_fields() {
        let mut packet = Packet::one_way(123, b"hello world".to_vec());
        packet.set_compression(CompressionType::Zstd);
        packet.set_biz_type(42); // Custom business layer type
        packet.set_fragmented(true);
        packet.set_priority(true);
        packet.set_route_tag(true);

        assert_eq!(packet.header.packet_type, PacketType::OneWay);
        assert_eq!(packet.header.message_id, 123);
        assert_eq!(packet.payload_len(), 11);
        assert_eq!(packet.header.compression, CompressionType::Zstd);
        assert_eq!(packet.header.biz_type, 42);
        assert!(packet.header.reserved.is_fragmented());
        assert!(packet.header.reserved.is_high_priority());
        assert!(packet.header.reserved.has_route_tag());
    }

    #[test]
    fn test_packet_serialization_with_new_format() {
        let mut packet = Packet::request(456, "test message");
        packet.set_biz_type(123); // Custom business layer type
        packet.set_compression(CompressionType::Zlib);

        let bytes = packet.try_encode().unwrap();
        let recovered = Packet::from_bytes(&bytes).unwrap();

        assert_eq!(packet, recovered);
        assert_eq!(recovered.biz_type(), 123);
        assert_eq!(recovered.compression(), CompressionType::Zlib);
    }

    #[test]
    fn test_new_byte_order_format() {
        let mut packet = Packet::request(0x12345678, "test");
        packet.set_biz_type(255); // Maximum business type value
        packet.set_compression(CompressionType::Zstd);

        let bytes = packet.try_encode().unwrap();

        // Verify new field order
        assert_eq!(bytes[0], 1); // version
        assert_eq!(bytes[1], 1); // compression = Zstd
        assert_eq!(bytes[2], 1); // packet_type = Request
        assert_eq!(bytes[3], 255); // biz_type = 255

        // message_id at bytes 4-7 position, big endian
        assert_eq!(bytes[4], 0x12);
        assert_eq!(bytes[5], 0x34);
        assert_eq!(bytes[6], 0x56);
        assert_eq!(bytes[7], 0x78);

        // metadata_length at bytes 8-9
        assert_eq!(bytes[8], 0x00);
        assert_eq!(bytes[9], 0x00);

        // payload_len at bytes 10-13
        assert_eq!(bytes[10], 0x00);
        assert_eq!(bytes[11], 0x00);
        assert_eq!(bytes[12], 0x00);
        assert_eq!(bytes[13], 0x04); // "test" = 4 bytes
    }

    #[test]
    fn test_big_endian_format() {
        let packet = Packet::request(0x12345678, "test");
        let bytes = packet.try_encode().unwrap();

        // Verify big endian format
        // message_id should be at bytes 4-7 position in new field order, big endian
        assert_eq!(bytes[4], 0x12);
        assert_eq!(bytes[5], 0x34);
        assert_eq!(bytes[6], 0x56);
        assert_eq!(bytes[7], 0x78);
    }

    #[test]
    fn test_protocol_format_stability() {
        // Protocol format stability test - ensure cross-version compatibility

        // Create complex packet containing all fields
        let mut packet = Packet::new(PacketType::Request, 0xDEADBEEF);
        packet.set_biz_type(0xFF);
        packet.set_compression(CompressionType::Zlib);
        packet.set_fragmented(true);
        packet.set_priority(true);
        packet.set_route_tag(true);
        packet.set_metadata(b"complex_ext_header".to_vec());
        packet.set_payload(b"complex_payload_data_for_testing".to_vec());

        // Packet serialization
        let packet_bytes = packet.try_encode().unwrap();

        // Round-trip must reproduce the packet exactly.
        let recovered = Packet::from_bytes(&packet_bytes).unwrap();
        assert_eq!(recovered, packet);
    }
}
