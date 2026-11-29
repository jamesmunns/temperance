//! Wire types

use postcard_schema::{Item, Key, Options, Schema};
use serde::{Deserialize, Serialize};

use crate::io::server::ServerError;

/// Current header (wire format) version
///
/// * 0: header serialized with serde/postcard (varint `seqno`, key as an
///   8-tuple), 11–13 bytes
/// * 1: fixed [`HEADER_LEN`]-byte layout, see [`Header`]
/// * 2: same layout, keys use the postcard-schema v3 hash
pub const WIRE_VERSION: u8 = 2;

/// Length of an encoded [`Header`]
pub const HEADER_LEN: usize = 12;

/// The kind of frame, encoded as a single byte in the [`Header`]
#[derive(Debug, PartialEq, Clone, Copy)]
#[non_exhaustive]
pub enum Operation {
    Request,
    Response,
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
    #[error("The buffer is shorter than `HEADER_LEN`")]
    BufferTooShort,
    #[error("The version byte is not `WIRE_VERSION`, got: {0}")]
    UnsupportedVersion(u8),
    #[error("The operation byte is not a known `Operation`, got: {0}")]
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
/// The `version` is always the first byte, and is checked before anything
/// else is decoded, as the rest of the layout may differ between versions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Header {
    pub version: u8,
    pub op: Operation,
    pub seqno: u16,
    pub key: Key,
}

impl Header {
    /// Writes the header to the start of `buf`, returning the remaining bytes.
    pub fn write_to<'a>(&self, buf: &'a mut [u8]) -> Result<&'a mut [u8], HeaderError> {
        let (out, rest) = buf
            .split_first_chunk_mut::<HEADER_LEN>()
            .ok_or(HeaderError::BufferTooShort)?;
        out[0] = self.version;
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
        match buf.first() {
            None => return Err(HeaderError::BufferTooShort),
            Some(&v) if v != WIRE_VERSION => return Err(HeaderError::UnsupportedVersion(v)),
            Some(_) => {}
        }
        let (h, rest) = buf
            .split_first_chunk::<HEADER_LEN>()
            .ok_or(HeaderError::BufferTooShort)?;
        let mut key = [0u8; 8];
        key.copy_from_slice(&h[4..12]);
        let hedr = Self {
            version: h[0],
            op: Operation::from_u8(h[1]).ok_or(HeaderError::UnknownOperation(h[1]))?,
            seqno: u16::from_le_bytes([h[2], h[3]]),
            key: Key::from_bytes(key),
        };
        Ok((hedr, rest))
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Schema)]
pub struct WireError(pub u8);

impl WireError {
    // Server errors
    pub const SERVER_BAD_HEADER: Self = Self(10u8);
    pub const SERVER_UNEXPECTED_METHOD: Self = Self(11u8);
    pub const SERVER_VERSION_MISMATCH: Self = Self(12u8);
    pub const SERVER_UNKNOWN_METHOD: Self = Self(13u8);
    pub const SERVER_BAD_BODY: Self = Self(14u8);
    pub const SERVER_RESPOND_FAILED: Self = Self(15u8);

    pub const KEY: Key = Key::new(
        &Options::DEFAULT.with_max_len(true),
        &[
            Item::String("error"),
            Item::Schema(<Self as Schema>::SCHEMA),
        ],
    );
}

impl core::fmt::Display for WireError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let what = match *self {
            WireError::SERVER_BAD_HEADER => "bad header",
            WireError::SERVER_UNEXPECTED_METHOD => "unexpected operation",
            WireError::SERVER_VERSION_MISMATCH => "wire version mismatch",
            WireError::SERVER_UNKNOWN_METHOD => {
                "unknown method; does the archive match the target?"
            }
            WireError::SERVER_BAD_BODY => "bad request body",
            WireError::SERVER_RESPOND_FAILED => "failed to respond",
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
            ServerError::RequestWrongOperation => Self::SERVER_UNEXPECTED_METHOD,
            ServerError::RequestVersionMismatch => Self::SERVER_VERSION_MISMATCH,
            ServerError::UnknownMethod => Self::SERVER_UNKNOWN_METHOD,
            ServerError::RequestBodyDeserialize(_) => Self::SERVER_BAD_BODY,
            ServerError::RequestBodyTrailingBytes => Self::SERVER_BAD_BODY,
            ServerError::ResponseHeaderSerialize(_) => Self::SERVER_RESPOND_FAILED,
            ServerError::ResponseSerialize(_) => Self::SERVER_RESPOND_FAILED,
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

    #[test]
    fn header_layout() {
        let hedr = Header {
            version: WIRE_VERSION,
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
            version: WIRE_VERSION,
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
