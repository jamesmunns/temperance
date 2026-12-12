//! Wire types

use postcard_schema::{Item, Key, Schema};
use serde::{Deserialize, Serialize};

use crate::io::{proxy::ProxyError, server::ServerError};

/// Current header (wire format) version
///
/// * 0: header serialized with serde/postcard (varint `seqno`, key as an
///   8-tuple), 11–13 bytes
/// * 1: fixed [`HEADER_LEN`]-byte layout, see [`Header`]
/// * 2: same layout, keys use the postcard-schema v3 hash
pub const WIRE_VERSION: u8 = WireVersion::CURRENT.to_u8();

/// A wire version that uses the [`HEADER_LEN`]-byte [`Header`] layout
///
/// Versions 1 and 2 only differ in how [`Key`]s are made. The version is part
/// of the header so that peers that disagree on keys get a clear version
/// mismatch, rather than an "unknown method".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WireVersion {
    /// Keys made by postcard-schema-ng 0.4, as spoken by `nprpc` 2.x
    V1,
    /// Keys made by postcard-schema v3 keys
    V2,
}

impl WireVersion {
    /// The version servers speak, and clients speak by default
    pub const CURRENT: Self = WireVersion::V2;

    /// The byte used for this version in an encoded [`Header`]
    pub const fn to_u8(self) -> u8 {
        match self {
            WireVersion::V1 => 1,
            WireVersion::V2 => 2,
        }
    }

    /// The version for a byte from an encoded [`Header`], or `None` if it
    /// is not a version with the [`HEADER_LEN`]-byte layout.
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(WireVersion::V1),
            2 => Some(WireVersion::V2),
            _ => None,
        }
    }
}

/// Length of an encoded [`Header`]
pub const HEADER_LEN: usize = 12;

/// The kind of frame, encoded as a single byte in the [`Header`]
#[derive(Debug, PartialEq, Clone, Copy)]
#[non_exhaustive]
pub enum Operation {
    /// A request from a client
    Request,
    /// A response from a server
    Response,
    /// A [`WireError`] response from a server that couldn't serve a request
    ErrorResponse,
}

impl Operation {
    /// The byte used for this operation in an encoded [`Header`]
    pub const fn to_u8(self) -> u8 {
        match self {
            Operation::Request => 0,
            Operation::Response => 1,
            Operation::ErrorResponse => 2,
        }
    }

    /// The operation for a byte from an encoded [`Header`], or `None` if
    /// the byte is not a known operation.
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Operation::Request),
            1 => Some(Operation::Response),
            2 => Some(Operation::ErrorResponse),
            _ => None,
        }
    }
}

/// Errors when encoding or decoding a [`Header`]
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum HeaderError {
    /// The buffer is shorter than [`HEADER_LEN`]
    #[error("the buffer is shorter than `HEADER_LEN`")]
    BufferTooShort,
    /// The version byte is not a known [`WireVersion`]. [`Header::read_from`]
    /// also requires [`WireVersion::CURRENT`].
    #[error("the version byte {0} is not a supported wire version")]
    UnsupportedVersion(u8),
    /// The operation byte is not an [`Operation`]
    #[error("the operation byte {0} is not a known `Operation`")]
    UnknownOperation(u8),
}

/// Frame header, present on every request and response
///
/// The header is not encoded with serde: it has a fixed [`HEADER_LEN`]-byte
/// layout, which is much smaller to encode and decode on small targets than
/// a derived (and often inlined) postcard implementation.
///
/// | offset | size | field             |
/// | :----- | :--- | :----             |
/// | 0      | 1    | `version`         |
/// | 1      | 1    | `op`              |
/// | 2      | 2    | `seqno` u16, LE   |
/// | 4      | 8    | `key` u64, LE     |
///
/// The `version` is always the first byte. It is checked before anything else
/// is decoded because the rest of the layout may differ between versions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Header {
    /// The wire version of the frame
    pub version: WireVersion,
    /// The kind of frame
    pub op: Operation,
    /// The sequence number the client chose for the request. The server
    /// copies it into its response.
    pub seqno: u16,
    /// The method's key. An error response has the error key of `version`
    /// instead.
    pub key: Key,
}

impl Header {
    /// Writes the header to the start of `buf`, returning the remaining bytes
    pub fn write_to<'out>(&self, buf: &'out mut [u8]) -> Result<&'out mut [u8], HeaderError> {
        let (out, rest) = buf
            .split_first_chunk_mut::<HEADER_LEN>()
            .ok_or(HeaderError::BufferTooShort)?;
        out[0] = self.version.to_u8();
        out[1] = self.op.to_u8();
        out[2..4].copy_from_slice(&self.seqno.to_le_bytes());
        out[4..12].copy_from_slice(&self.key.to_bytes());
        Ok(rest)
    }

    /// Reads a header from the start of `buf`, returning it and the remaining
    /// (body) bytes.
    ///
    /// Fails with [`HeaderError::UnsupportedVersion`] if the header is for a
    /// version other than [`WIRE_VERSION`], before checking anything else.
    pub fn read_from(buf: &[u8]) -> Result<(Self, &[u8]), HeaderError> {
        let &v = buf.first().ok_or(HeaderError::BufferTooShort)?;
        if v != WIRE_VERSION {
            return Err(HeaderError::UnsupportedVersion(v));
        }
        Self::read_from_any(buf)
    }

    /// Like [`Header::read_from`], but accepts any [`WireVersion`]
    ///
    /// Used by clients, which may speak an older version to an older server.
    /// Callers must check the returned `version` themselves.
    pub fn read_from_any(buf: &[u8]) -> Result<(Self, &[u8]), HeaderError> {
        let &v = buf.first().ok_or(HeaderError::BufferTooShort)?;
        let version = WireVersion::from_u8(v).ok_or(HeaderError::UnsupportedVersion(v))?;
        let (h, rest) = buf
            .split_first_chunk::<HEADER_LEN>()
            .ok_or(HeaderError::BufferTooShort)?;
        let mut key = [0u8; 8];
        key.copy_from_slice(&h[4..12]);
        let hedr = Self {
            version,
            op: Operation::from_u8(h[1]).ok_or(HeaderError::UnknownOperation(h[1]))?,
            seqno: u16::from_le_bytes([h[2], h[3]]),
            key: Key::from_bytes(key),
        };
        Ok((hedr, rest))
    }

    /// Writes `seqno` over the sequence number of the header at the start
    /// of `frame`, which should be at least [`HEADER_LEN`] bytes long. A
    /// shorter `frame` is left as-is.
    pub(crate) fn write_seqno(frame: &mut [u8], seqno: u16) {
        if let Some(bytes) = frame.get_mut(2..4) {
            bytes.copy_from_slice(&seqno.to_le_bytes());
        }
    }
}

/// The body of an error response: a code for why the server could not serve a
/// request
///
/// The known codes are associated consts. Other codes are displayed as "unknown
/// error".
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Schema)]
pub struct WireError(pub u8);

impl WireError {
    // Server errors
    /// The request header could not be read
    pub const SERVER_BAD_HEADER: Self = Self(10u8);
    /// The frame was not a request
    pub const SERVER_UNEXPECTED_OPERATION: Self = Self(11u8);
    /// The request's wire version is not the server's
    pub const SERVER_VERSION_MISMATCH: Self = Self(12u8);
    /// The server has no method with the request's key
    pub const SERVER_UNKNOWN_METHOD: Self = Self(13u8);
    /// The request body could not be deserialized or is larger than its method
    /// allows
    pub const SERVER_BAD_BODY: Self = Self(14u8);
    /// The server failed to produce a response
    pub const SERVER_RESPOND_FAILED: Self = Self(15u8);
    /// The link to the server the request was forwarded to failed
    pub const SERVER_PROXY_LINK_FAILED: Self = Self(16u8);
    /// The server the request was forwarded to sent a reply that doesn't match
    /// the request
    pub const SERVER_PROXY_BAD_RESPONSE: Self = Self(17u8);

    /// The key of error responses for [`WireVersion::V2`]
    pub const KEY: Key = Key::new(
        &crate::interface::KEY_OPTIONS,
        &[
            Item::String("error"),
            Item::Schema(<Self as Schema>::SCHEMA),
        ],
    );

    /// The key of error responses for [`WireVersion::V1`]
    ///
    /// A fixed value: `Key::for_path::<WireError>("error")` of
    /// postcard-schema-ng 0.4, which used the default options.
    ///
    /// It's a literal so it doesn't need the `legacy-keys` feature to compute.
    /// Only `legacy-keys` clients use it.
    pub const KEY_V1: Key = Key::from_bytes([155, 78, 97, 158, 158, 77, 205, 58]);

    /// The key of error responses for the given version
    pub const fn key_for(version: WireVersion) -> Key {
        match version {
            WireVersion::V2 => Self::KEY,
            WireVersion::V1 => Self::KEY_V1,
        }
    }
}

impl core::fmt::Display for WireError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let what = match *self {
            WireError::SERVER_BAD_HEADER => "bad header",
            WireError::SERVER_UNEXPECTED_OPERATION => "unexpected operation",
            WireError::SERVER_VERSION_MISMATCH => "wire version mismatch",
            WireError::SERVER_UNKNOWN_METHOD => {
                "unknown method; does the archive match the target?"
            }
            WireError::SERVER_BAD_BODY => "bad request body",
            WireError::SERVER_RESPOND_FAILED => "failed to respond",
            WireError::SERVER_PROXY_LINK_FAILED => "proxy link failed",
            WireError::SERVER_PROXY_BAD_RESPONSE => "bad response from proxied server",
            _ => "unknown error",
        };
        write!(f, "{what} ({})", self.0)
    }
}

impl core::error::Error for WireError {}

impl From<&ServerError> for WireError {
    fn from(value: &ServerError) -> Self {
        match value {
            ServerError::RequestHeaderDeserialize(_) => Self::SERVER_BAD_HEADER,
            ServerError::RequestWrongOperation => Self::SERVER_UNEXPECTED_OPERATION,
            ServerError::RequestVersionMismatch => Self::SERVER_VERSION_MISMATCH,
            ServerError::UnknownMethod => Self::SERVER_UNKNOWN_METHOD,
            ServerError::RequestBodyDeserialize(_) => Self::SERVER_BAD_BODY,
            ServerError::RequestBodyTrailingBytes => Self::SERVER_BAD_BODY,
            ServerError::ResponseHeaderSerialize(_) => Self::SERVER_RESPOND_FAILED,
            ServerError::ResponseSerialize(_) => Self::SERVER_RESPOND_FAILED,
            ServerError::RequestOutsideBuffer => Self::SERVER_RESPOND_FAILED,
            ServerError::Proxy(ProxyError::RequestTooLarge) => Self::SERVER_BAD_BODY,
            ServerError::Proxy(ProxyError::LinkIo) => Self::SERVER_PROXY_LINK_FAILED,
            ServerError::Proxy(ProxyError::BadResponse(_)) => Self::SERVER_PROXY_BAD_RESPONSE,
        }
    }
}

impl From<ServerError> for WireError {
    fn from(value: ServerError) -> Self {
        Self::from(&value)
    }
}

#[cfg(test)]
mod test {
    use super::*;

    /// The literal `KEY_V1` is what postcard-schema-ng 0.4 computed
    #[cfg(feature = "legacy-keys")]
    #[test]
    fn error_key_v1_is_computed_key() {
        let computed = postcard_schema::legacy::key_v2::Flavor::PostcardSchemaNgV0_4.key(
            &postcard_schema::Options::DEFAULT,
            &[
                Item::String("error"),
                Item::Schema(<WireError as Schema>::SCHEMA),
            ],
        );
        assert_eq!(WireError::KEY_V1, computed);
    }

    #[test]
    fn header_layout() {
        let hedr = Header {
            version: WireVersion::CURRENT,
            op: Operation::Response,
            seqno: 0x1234,
            key: Key::from_bytes([1, 2, 3, 4, 5, 6, 7, 8]),
        };
        let mut buf = [0xFFu8; 16];
        assert_eq!(hedr.write_to(&mut buf), Ok([0xFF; 4].as_mut_slice()));
        assert_eq!(
            buf[..HEADER_LEN],
            [WIRE_VERSION, 1, 0x34, 0x12, 1, 2, 3, 4, 5, 6, 7, 8]
        );

        buf[HEADER_LEN] = 0xAA;
        let (back, rest) = Header::read_from(&buf[..HEADER_LEN + 1]).unwrap();
        assert_eq!(back, hedr);
        assert_eq!(rest, &[0xAA]);
    }

    #[test]
    fn header_errors() {
        let hedr = Header {
            version: WireVersion::CURRENT,
            op: Operation::Request,
            seqno: 0,
            key: WireError::KEY,
        };
        // Too short to write or read
        assert_eq!(
            hedr.write_to(&mut [0u8; HEADER_LEN - 1]),
            Err(HeaderError::BufferTooShort)
        );
        assert_eq!(
            Header::read_from(&[WIRE_VERSION; HEADER_LEN - 1]),
            Err(HeaderError::BufferTooShort)
        );
        // Unknown operation
        let mut buf = [0u8; HEADER_LEN];
        hedr.write_to(&mut buf).unwrap();
        buf[1] = 3;
        assert_eq!(
            Header::read_from(&buf),
            Err(HeaderError::UnknownOperation(3))
        );
        // The version is checked first: the rest of the header can't be
        // decoded without knowing the version.
        assert_eq!(
            Header::read_from(&[WIRE_VERSION + 1]),
            Err(HeaderError::UnsupportedVersion(WIRE_VERSION + 1))
        );
        buf[0] = WIRE_VERSION + 1;
        assert_eq!(
            Header::read_from(&buf),
            Err(HeaderError::UnsupportedVersion(WIRE_VERSION + 1))
        );
    }
}
