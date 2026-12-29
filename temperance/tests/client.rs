//! Tests for how the client handles the frames it receives

use std::collections::VecDeque;

use postcard_schema::key::Key;

use serde::Serialize;
use temperance::interface;
use temperance::{
    ClientError, ClientIoError, autobuffer,
    interface::Method,
    io::client::{Backend, ClientPolicy, Io, StandardPolicy},
    wire::{HEADER_LEN, Header, HeaderError, Operation, WIRE_VERSION, WireError, WireVersion},
};

interface! {
    mod example {
        fn double(u32) -> u32;
    }
}

use example::Client as _;

const DOUBLE: Key = <example::methods::double as Method>::KEY;

autobuffer!(Bufs, example);

/// Replies to every request with the same canned frame
///
/// The reply is queued behind any frames in `stale`, which stand in for late
/// replies to earlier requests.
struct FakeIo {
    reply: Vec<u8>,
    stale: VecDeque<Vec<u8>>,
}

impl FakeIo {
    /// Delivers the front of `stale` into `incoming`
    fn deliver(&mut self, incoming: &mut [u8]) -> Option<usize> {
        let frame = self.stale.pop_front()?;
        incoming[..frame.len()].copy_from_slice(&frame);
        Some(frame.len())
    }
}

impl Io for FakeIo {
    type Error = ();

    fn send_then_receive_raw_frames(
        &mut self,
        _outgoing: &[u8],
        incoming: &mut [u8],
        _max_resp_frame: Option<usize>,
    ) -> Result<usize, ()> {
        self.stale.push_back(self.reply.clone());
        Ok(self.deliver(incoming).unwrap())
    }

    fn receive_raw_frame(
        &mut self,
        incoming: &mut [u8],
        _max_resp_frame: Option<usize>,
    ) -> Result<Option<usize>, ()> {
        Ok(self.deliver(incoming))
    }
}

struct TestBackend {
    bufs: Bufs,
    io: FakeIo,
}

impl Backend for TestBackend {
    type Storage = Bufs;
    type Io = FakeIo;
    type Policy = StandardPolicy;

    /// Every request uses sequence number 42
    fn next_sequence_number(&mut self) -> u16 {
        42
    }

    fn parts(&mut self) -> (&mut Bufs, &mut FakeIo) {
        (&mut self.bufs, &mut self.io)
    }
}

fn frame<T: Serialize>(op: Operation, seqno: u16, key: Key, body: &T) -> Vec<u8> {
    let hedr = Header {
        version: WireVersion::CURRENT,
        op,
        seqno,
        key,
    };
    let mut buf = [0u8; 64];
    let mut out = Vec::new();
    let _remain = hedr.write_to(&mut buf).unwrap();
    out.extend_from_slice(&buf[..HEADER_LEN]);
    out.extend_from_slice(postcard::to_slice(body, &mut buf).unwrap());
    out
}

/// Call `double(21)`, receiving the given reply frame
fn call(reply: Vec<u8>) -> Result<u32, ClientIoError<()>> {
    call_after(vec![], reply)
}

/// Like [`call`], but receiving the `stale` frames before the reply
fn call_after(stale: Vec<Vec<u8>>, reply: Vec<u8>) -> Result<u32, ClientIoError<()>> {
    let mut backend = TestBackend {
        bufs: Bufs::new(),
        io: FakeIo {
            reply,
            stale: stale.into(),
        },
    };
    backend.double(&21).map(|resp| resp.body)
}

/// A backend can borrow its buffers, and use them for more than one call
#[test]
fn borrowed_storage() {
    struct Borrowing<'a> {
        bufs: &'a mut Bufs,
        io: FakeIo,
    }

    impl<'a> Backend for Borrowing<'a> {
        type Storage = &'a mut Bufs;
        type Io = FakeIo;
        type Policy = StandardPolicy;

        fn next_sequence_number(&mut self) -> u16 {
            42
        }

        fn parts(&mut self) -> (&mut &'a mut Bufs, &mut FakeIo) {
            (&mut self.bufs, &mut self.io)
        }
    }

    let mut bufs = Bufs::new();
    for n in [42u32, 43] {
        let mut backend = Borrowing {
            bufs: &mut bufs,
            io: FakeIo {
                reply: frame(Operation::Response, 42, DOUBLE, &n),
                stale: VecDeque::new(),
            },
        };
        assert_eq!(backend.double(&21).unwrap().body, n);
    }
}

#[test]
fn response() {
    let reply = frame(Operation::Response, 42, DOUBLE, &42u32);
    assert_eq!(call(reply), Ok(42));
}

#[test]
fn reject_trailing_bytes() {
    let mut reply = frame(Operation::Response, 42, DOUBLE, &42u32);
    reply.push(0);
    assert_eq!(
        call(reply),
        Err(ClientIoError::Client(
            ClientError::ResponseBodyTrailingBytes
        ))
    );

    let mut reply = frame(
        Operation::ErrorResponse,
        42,
        WireError::KEY,
        &WireError::SERVER_UNKNOWN_METHOD,
    );
    reply.push(0);
    assert_eq!(
        call(reply),
        Err(ClientIoError::Client(
            ClientError::ResponseBodyTrailingBytes
        ))
    );
}

#[test]
fn error_response() {
    let reply = frame(
        Operation::ErrorResponse,
        42,
        WireError::KEY,
        &WireError::SERVER_UNKNOWN_METHOD,
    );
    assert_eq!(
        call(reply),
        Err(ClientIoError::Client(ClientError::Server(
            WireError::SERVER_UNKNOWN_METHOD
        )))
    );
}

#[test]
fn error_response_without_seqno() {
    // The server couldn't decode our header, so doesn't know our seqno
    let reply = frame(
        Operation::ErrorResponse,
        0,
        WireError::KEY,
        &WireError::SERVER_BAD_HEADER,
    );
    assert_eq!(
        call(reply),
        Err(ClientIoError::Client(ClientError::Server(
            WireError::SERVER_BAD_HEADER
        )))
    );
}

#[test]
fn error_response_wrong_seqno() {
    let reply = frame(
        Operation::ErrorResponse,
        7,
        WireError::KEY,
        &WireError::SERVER_UNKNOWN_METHOD,
    );
    assert_eq!(
        call(reply),
        Err(ClientIoError::Client(ClientError::ResponseBadSeqno))
    );
}

#[test]
fn error_response_wrong_key() {
    let reply = frame(
        Operation::ErrorResponse,
        42,
        DOUBLE,
        &WireError::SERVER_UNKNOWN_METHOD,
    );
    assert_eq!(
        call(reply),
        Err(ClientIoError::Client(ClientError::ResponseKeyMismatch))
    );
}

#[test]
fn request_operation() {
    let reply = frame(Operation::Request, 42, DOUBLE, &42u32);
    assert_eq!(
        call(reply),
        Err(ClientIoError::Client(ClientError::ResponseBadOperation))
    );
}

#[test]
fn bad_header() {
    assert_eq!(
        call(Vec::from([WIRE_VERSION, 1])),
        Err(ClientIoError::Client(
            ClientError::ResponseHeaderDeserialize(HeaderError::BufferTooShort)
        ))
    );
}

/// Rewrites the version byte of a frame
fn with_version(mut reply: Vec<u8>, version: u8) -> Vec<u8> {
    reply[0] = version;
    reply
}

#[test]
fn garbage_version_byte() {
    // An unknown version byte is an unreadable header, not a mismatch claim
    for v in [0, 3, 0xFF] {
        let reply = with_version(frame(Operation::Response, 42, DOUBLE, &42u32), v);
        assert_eq!(
            call(reply),
            Err(ClientIoError::Client(
                ClientError::ResponseHeaderDeserialize(HeaderError::UnsupportedVersion(v))
            ))
        );
    }
}

/// A well-formed version mismatch reply from `V1`, with parts to break
fn v1_mismatch(op: Operation, seqno: u16, key: Key, body: &[u8]) -> Vec<u8> {
    let mut out = frame(op, seqno, key, &());
    out[0] = 1;
    out.extend_from_slice(body);
    out
}

fn werr(e: &WireError) -> Vec<u8> {
    postcard::to_slice(e, &mut [0u8; 8]).unwrap().to_vec()
}

fn mismatch_body() -> Vec<u8> {
    werr(&WireError::SERVER_VERSION_MISMATCH)
}

fn unexpected_v1() -> Result<u32, ClientIoError<()>> {
    Err(ClientIoError::Client(
        ClientError::ResponseUnexpectedVersion(WireVersion::V1),
    ))
}

#[cfg(feature = "legacy-keys")]
#[test]
fn confirmed_version_mismatch() {
    let mismatch = Err(ClientIoError::Client(ClientError::ServerVersionMismatch(
        WireVersion::V1,
    )));
    for seqno in [42, 0] {
        let reply = v1_mismatch(
            Operation::ErrorResponse,
            seqno,
            WireError::KEY_V1,
            &mismatch_body(),
        );
        assert_eq!(call(reply), mismatch);
    }
}

/// Without V1 keys, a mismatch reply is just a reply in another version
#[cfg(not(feature = "legacy-keys"))]
#[test]
fn version_mismatch_without_legacy_keys() {
    for seqno in [42, 0] {
        let reply = v1_mismatch(
            Operation::ErrorResponse,
            seqno,
            WireError::KEY_V1,
            &mismatch_body(),
        );
        assert_eq!(call(reply), unexpected_v1());
    }
}

/// Without V1 keys, a raw request in another version isn't sent
#[cfg(not(feature = "legacy-keys"))]
#[test]
fn raw_v1_without_legacy_keys() {
    let mut backend = TestBackend {
        bufs: Bufs::new(),
        io: FakeIo {
            reply: Vec::new(),
            stale: VecDeque::new(),
        },
    };
    assert_eq!(
        backend.send_then_receive_raw_versioned(WireVersion::V1, DOUBLE, &[21]),
        Err(ClientIoError::Client(ClientError::NoKeyForVersion(
            WireVersion::V1
        )))
    );
}

#[test]
fn unconfirmed_version_mismatch() {
    let body = mismatch_body();
    // Wrong seqno
    let r = v1_mismatch(Operation::ErrorResponse, 7, WireError::KEY_V1, &body);
    assert_eq!(call(r), unexpected_v1());
    // Wrong key: a method key, or the other version's error key
    let r = v1_mismatch(Operation::ErrorResponse, 42, DOUBLE, &body);
    assert_eq!(call(r), unexpected_v1());
    let r = v1_mismatch(Operation::ErrorResponse, 42, WireError::KEY, &body);
    assert_eq!(call(r), unexpected_v1());
    // Wrong body
    let wrong = werr(&WireError::SERVER_UNKNOWN_METHOD);
    let r = v1_mismatch(Operation::ErrorResponse, 42, WireError::KEY_V1, &wrong);
    assert_eq!(call(r), unexpected_v1());
    let r = v1_mismatch(Operation::ErrorResponse, 42, WireError::KEY_V1, &[]);
    assert_eq!(call(r), unexpected_v1());
    // Trailing bytes
    let mut long = body.clone();
    long.push(0);
    let r = v1_mismatch(Operation::ErrorResponse, 42, WireError::KEY_V1, &long);
    assert_eq!(call(r), unexpected_v1());
    // Wrong operation
    for op in [Operation::Response, Operation::Request] {
        let r = v1_mismatch(op, 42, WireError::KEY_V1, &body);
        assert_eq!(call(r), unexpected_v1());
    }
}

#[test]
fn raw_response() {
    // A raw call sees the same frame as a typed call, without (de)serializing
    let reply = frame(Operation::Response, 42, DOUBLE, &42u32);
    let mut backend = TestBackend {
        bufs: Bufs::new(),
        io: FakeIo {
            reply,
            stale: VecDeque::new(),
        },
    };
    let resp = backend.send_then_receive_raw(DOUBLE, &[21]).unwrap();
    assert_eq!(resp.hedr.key, DOUBLE);
    assert_eq!(resp.hedr.seqno, 42);
    // Small `u32`s are a single varint byte
    assert_eq!(resp.body, &[42]);
}

#[test]
fn raw_checks_header() {
    // The response header is checked against the raw request's key
    let reply = frame(Operation::Response, 42, WireError::KEY, &42u32);
    let mut backend = TestBackend {
        bufs: Bufs::new(),
        io: FakeIo {
            reply,
            stale: VecDeque::new(),
        },
    };
    assert_eq!(
        backend.send_then_receive_raw(DOUBLE, &[21]),
        Err(ClientIoError::Client(ClientError::ResponseKeyMismatch))
    );
}

#[test]
fn raw_request_too_large() {
    let mut backend = TestBackend {
        bufs: Bufs::new(),
        io: FakeIo {
            reply: vec![],
            stale: VecDeque::new(),
        },
    };
    assert_eq!(
        backend.send_then_receive_raw(DOUBLE, &[0; 64]),
        Err(ClientIoError::Client(ClientError::RequestSerialize(
            postcard::SerializerError::PushError(postcard::BufferFull)
        )))
    );
}

#[test]
fn stale_replies_are_skipped() {
    let stale = vec![
        frame(Operation::Response, 41, DOUBLE, &1234u32),
        frame(
            Operation::ErrorResponse,
            41,
            WireError::KEY,
            &WireError::SERVER_BAD_BODY,
        ),
    ];
    let reply = frame(Operation::Response, 42, DOUBLE, &42u32);
    assert_eq!(call_after(stale, reply), Ok(42));
}

#[test]
fn too_many_stale_replies() {
    let stale = (0..100)
        .map(|_| frame(Operation::Response, 41, DOUBLE, &1234u32))
        .collect();
    let reply = frame(Operation::Response, 42, DOUBLE, &42u32);
    assert_eq!(
        call_after(stale, reply),
        Err(ClientIoError::Client(ClientError::ResponseBadSeqno))
    );
}

/// Only keeps whether the `Io` or the client failed
struct WhoFailed;

#[derive(Debug, PartialEq)]
enum Failed {
    Io,
    Client,
}

impl<E> ClientPolicy<E> for WhoFailed {
    type Error = Failed;

    fn convert_error(err: ClientIoError<E>) -> Failed {
        match err {
            ClientIoError::Io(_) => Failed::Io,
            _ => Failed::Client,
        }
    }
}

/// Like [`TestBackend`], with another [`ClientPolicy`]
struct PolicyBackend(TestBackend);

impl Backend for PolicyBackend {
    type Storage = Bufs;
    type Io = FakeIo;
    type Policy = WhoFailed;

    fn next_sequence_number(&mut self) -> u16 {
        self.0.next_sequence_number()
    }

    fn parts(&mut self) -> (&mut Bufs, &mut FakeIo) {
        self.0.parts()
    }
}

#[test]
fn error_policy_converts_errors() {
    let call = |reply| {
        let mut backend = PolicyBackend(TestBackend {
            bufs: Bufs::new(),
            io: FakeIo {
                reply,
                stale: VecDeque::new(),
            },
        });
        backend.double(&21).map(|resp| resp.body)
    };

    let good = frame(Operation::Response, 42, DOUBLE, &42u32);
    assert_eq!(call(good.clone()), Ok(42));

    // one error from each source
    let mut trailing = good.clone();
    trailing.push(0);
    let bad = [
        good[..HEADER_LEN - 1].to_vec(),
        good[..HEADER_LEN].to_vec(),
        trailing,
        frame(Operation::Response, 41, DOUBLE, &42u32),
        frame(
            Operation::ErrorResponse,
            42,
            WireError::KEY,
            &WireError::SERVER_UNKNOWN_METHOD,
        ),
    ];
    for reply in bad {
        assert_eq!(call(reply), Err(Failed::Client));
    }
}
