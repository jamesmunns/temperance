//! Tests for `route_interfaces!`, with fake links in place of other servers

use std::collections::VecDeque;

use postcard_schema::key::Key;
use serde::Serialize;
use temperance::{
    ClientError, ProxyError, ProxyLink, Request, RequestRaw, Served, ServerError, ServerIoError,
    autobuffer, interface,
    interface::Method,
    io::{
        client,
        server::{Backend, Io, ReceivedFrame},
    },
    route_interfaces,
    wire::{HEADER_LEN, Header, HeaderError, Operation, WIRE_VERSION, WireError, WireVersion},
};

interface! {
    mod near {
        fn add_one(u32) -> u32;
        fn sink([u8; 32]) -> ();
    }
}

interface! {
    mod far {
        fn double(u32) -> u32;
        fn halve(u32) -> u32;
        fn dump(()) -> [u8; 32];
        fn store([u8; 32]) -> ();
    }
}

interface! {
    mod other {
        fn negate(i32) -> i32;
    }
}

interface! {
    mod unrouted {
        fn nope(u8) -> u8;
    }
}

route_interfaces! {
    mod: gateway,
    server: Gateway,
    routes: [
        crate::near => local,
        crate::far => proxy(far_link),
        crate::other => proxy(other_link),
    ]
}

use gateway::Server as _;

const ADD_ONE: Key = <near::methods::add_one as Method>::KEY;
const DOUBLE: Key = <far::methods::double as Method>::KEY;
const HALVE: Key = <far::methods::halve as Method>::KEY;
const DUMP: Key = <far::methods::dump as Method>::KEY;
const STORE: Key = <far::methods::store as Method>::KEY;
const NEGATE: Key = <other::methods::negate as Method>::KEY;
const NOPE: Key = <unrouted::methods::nope as Method>::KEY;

autobuffer!(Bufs, gateway);

/// The server behind `far_link`
struct FarImpl;

impl far::Server for FarImpl {
    fn double(&mut self, rqst: Request<u32>) -> u32 {
        *rqst.body * 2
    }

    fn halve(&mut self, rqst: Request<u32>) -> u32 {
        *rqst.body / 2
    }

    fn dump(&mut self, _rqst: Request<()>) -> [u8; 32] {
        [0xAB; 32]
    }

    fn store(&mut self, _rqst: Request<[u8; 32]>) {}
}

/// The server behind `other_link`
struct OtherImpl;

impl other::Server for OtherImpl {
    fn negate(&mut self, rqst: Request<i32>) -> i32 {
        -*rqst.body
    }
}

type Reply = Box<dyn FnMut(&[u8], &mut [u8]) -> Result<usize, &'static str>>;

/// A link that answers with `reply` and records each frame sent, the buffers it
/// was given and its response size hints
///
/// Replies are queued behind any frames in `pending`, which stand in for late
/// replies to earlier requests.
struct FakeLink {
    reply: Reply,
    pending: VecDeque<Vec<u8>>,
    sent: Vec<Vec<u8>>,
    sent_ptrs: Vec<*const u8>,
    incoming_ptrs: Vec<*const u8>,
    hints: Vec<Option<usize>>,
}

impl FakeLink {
    fn new(reply: impl FnMut(&[u8], &mut [u8]) -> Result<usize, &'static str> + 'static) -> Self {
        Self {
            reply: Box::new(reply),
            pending: VecDeque::new(),
            sent: Vec::new(),
            sent_ptrs: Vec::new(),
            incoming_ptrs: Vec::new(),
            hints: Vec::new(),
        }
    }

    fn serving<S: 'static>(
        mut server: S,
        dispatch: fn(&mut S, &mut RequestRaw<'_>, &mut [u8]) -> Result<usize, ServerError>,
    ) -> Self {
        Self::new(move |outgoing, incoming| {
            let mut frame = outgoing.to_vec();
            let mut rqst = RequestRaw::from_frame(&mut frame).unwrap();
            Ok(dispatch(&mut server, &mut rqst, incoming).unwrap())
        })
    }

    /// A link that answers every request with `reply`
    fn replying(reply: Vec<u8>) -> Self {
        Self::new(move |_, incoming| {
            incoming[..reply.len()].copy_from_slice(&reply);
            Ok(reply.len())
        })
    }

    /// Delivers the front of `pending` into `incoming`
    fn deliver(&mut self, incoming: &mut [u8]) -> Option<usize> {
        let frame = self.pending.pop_front()?;
        incoming[..frame.len()].copy_from_slice(&frame);
        Some(frame.len())
    }

    fn unused() -> Self {
        Self::new(|_, _| panic!("link should not be used"))
    }
}

impl client::Io for FakeLink {
    type Error = &'static str;

    fn send_then_receive_raw_frames(
        &mut self,
        outgoing: &[u8],
        incoming: &mut [u8],
        max_resp_frame: Option<usize>,
    ) -> Result<usize, Self::Error> {
        self.sent.push(outgoing.to_vec());
        self.sent_ptrs.push(outgoing.as_ptr());
        self.incoming_ptrs.push(incoming.as_ptr());
        self.hints.push(max_resp_frame);
        let mut reply = vec![0u8; incoming.len()];
        let used = (self.reply)(outgoing, &mut reply)?;
        reply.truncate(used);
        self.pending.push_back(reply);
        Ok(self.deliver(incoming).unwrap())
    }

    fn receive_raw_frame(
        &mut self,
        incoming: &mut [u8],
        _max_resp_frame: Option<usize>,
    ) -> Result<Option<usize>, Self::Error> {
        Ok(self.deliver(incoming))
    }
}

fn far_link() -> FakeLink {
    FakeLink::serving(FarImpl, |s, rqst, out| {
        <FarImpl as far::Server>::dispatch_one(s, rqst, out).map(|r| r.len())
    })
}

fn other_link() -> FakeLink {
    FakeLink::serving(OtherImpl, |s, rqst, out| {
        <OtherImpl as other::Server>::dispatch_one(s, rqst, out).map(|r| r.len())
    })
}

/// Serves `near` locally, and proxies `far` and `other` over their links
struct Gateway {
    far_link: ProxyLink<FakeLink>,
    other_link: ProxyLink<FakeLink>,
}

impl near::Server for Gateway {
    fn add_one(&mut self, rqst: Request<u32>) -> u32 {
        *rqst.body + 1
    }

    fn sink(&mut self, _rqst: Request<[u8; 32]>) {}
}

/// Server I/O that receives at most one frame, recording the frames sent
#[derive(Default)]
struct FakeIo {
    incoming: Option<Vec<u8>>,
    outgoing: Vec<Vec<u8>>,
    outgoing_ptrs: Vec<*const u8>,
}

impl Io for FakeIo {
    type Meta = ();
    type Error = &'static str;

    fn recv_one_frame_raw(
        &mut self,
        incoming: &mut [u8],
    ) -> Result<Option<ReceivedFrame<()>>, ServerIoError<Self::Error>> {
        let Some(frame) = self.incoming.take() else {
            return Ok(None);
        };
        incoming[..frame.len()].copy_from_slice(&frame);
        Ok(Some(ReceivedFrame {
            meta: (),
            len: frame.len(),
        }))
    }

    fn send_one_frame_raw(
        &mut self,
        _meta: (),
        frame: &[u8],
    ) -> Result<(), ServerIoError<Self::Error>> {
        self.outgoing.push(frame.to_vec());
        self.outgoing_ptrs.push(frame.as_ptr());
        Ok(())
    }
}

/// A backend with the gateway's buffers and a `FakeIo`
struct TestBackend {
    bufs: Bufs,
    io: FakeIo,
}

impl Backend for TestBackend {
    type Storage = Bufs;
    type Io = FakeIo;

    fn parts(&mut self) -> (&mut Bufs, &mut FakeIo) {
        (&mut self.bufs, &mut self.io)
    }
}

impl TestBackend {
    fn new(incoming: Vec<u8>) -> Self {
        Self {
            bufs: Bufs::new(),
            io: FakeIo {
                incoming: Some(incoming),
                ..FakeIo::default()
            },
        }
    }
}

fn frame<T: Serialize>(op: Operation, seqno: u16, key: Key, body: &T) -> Vec<u8> {
    frame_v(WireVersion::CURRENT, op, seqno, key, body)
}

/// Like [`frame`], with the given header version
fn frame_v<T: Serialize>(
    version: WireVersion,
    op: Operation,
    seqno: u16,
    key: Key,
    body: &T,
) -> Vec<u8> {
    let hedr = Header {
        version,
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

#[track_caller]
fn only(frames: &[Vec<u8>]) -> &[u8] {
    let [f] = frames else {
        panic!("expected exactly one frame, got {frames:?}");
    };
    f
}

#[track_caller]
fn assert_error_frame(sent: &[Vec<u8>], seqno: u16, expected: WireError) {
    let (hedr, body) = Header::read_from(only(sent)).unwrap();
    assert_eq!(hedr.op, Operation::ErrorResponse);
    assert_eq!(hedr.seqno, seqno);
    assert_eq!(hedr.key, WireError::KEY);
    assert_eq!(postcard::from_bytes::<WireError>(body).unwrap(), expected);
}

/// A request for a `local` route is served by the gateway itself, without
/// touching any proxy link.
#[test]
fn local_route() {
    let mut gw = Gateway {
        far_link: ProxyLink::new(FakeLink::unused()),
        other_link: ProxyLink::new(FakeLink::unused()),
    };
    let mut backend = TestBackend::new(frame(Operation::Request, 3, ADD_ONE, &41u32));
    assert_eq!(gw.serve_one(&mut backend), Ok(Served::Responded));
    assert_eq!(
        only(&backend.io.outgoing),
        frame(Operation::Response, 3, ADD_ONE, &42u32)
    );
}

/// A proxied request goes over the link with the link's own sequence number,
/// from and into the gateway's buffers without copies, and the reply reaches
/// the client with the client's sequence number.
#[test]
fn proxied_route_is_zero_copy() {
    let mut gw = Gateway {
        far_link: ProxyLink::new(far_link()),
        other_link: ProxyLink::new(FakeLink::unused()),
    };
    // Both requests have the client's sequence number 7, and go over the link
    // with its own sequence numbers 1 and 2.
    for (link_seqno, (key, body, resp)) in (1..).zip([(DOUBLE, 21u32, 42u32), (HALVE, 42, 21)]) {
        let rqst = frame(Operation::Request, 7, key, &body);
        let mut backend = TestBackend::new(rqst.clone());
        assert_eq!(gw.serve_one(&mut backend), Ok(Served::Responded));

        // The link got the link's seqno, the client's frame was restored, and
        // the client got its own seqno back.
        assert_eq!(
            gw.far_link.io().sent.last().unwrap(),
            &frame(Operation::Request, link_seqno, key, &body)
        );
        assert_eq!(&backend.bufs.rqst_buf[..rqst.len()], rqst);
        assert_eq!(
            only(&backend.io.outgoing),
            frame(Operation::Response, 7, key, &resp)
        );

        // No copies: the link sends from the request buffer and receives into
        // the response buffer, which is what goes back to the client.
        assert_eq!(
            *gw.far_link.io().sent_ptrs.last().unwrap(),
            backend.bufs.rqst_buf.as_ptr()
        );
        assert_eq!(
            *gw.far_link.io().incoming_ptrs.last().unwrap(),
            backend.bufs.resp_buf.as_ptr()
        );
        assert_eq!(backend.io.outgoing_ptrs, [backend.bufs.resp_buf.as_ptr()]);
    }
}

/// With several proxy routes, a request goes over the link of its own interface
/// only.
#[test]
fn routes_to_the_right_link() {
    let mut gw = Gateway {
        far_link: ProxyLink::new(FakeLink::unused()),
        other_link: ProxyLink::new(other_link()),
    };
    let mut backend = TestBackend::new(frame(Operation::Request, 9, NEGATE, &5i32));
    assert_eq!(gw.serve_one(&mut backend), Ok(Served::Responded));
    assert_eq!(gw.other_link.io().sent.len(), 1);
    assert_eq!(
        only(&backend.io.outgoing),
        frame(Operation::Response, 9, NEGATE, &-5i32)
    );
}

fn rqst_frame_max<M: Method>() -> usize {
    HEADER_LEN + M::INFO.rqst_schema.max_size().unwrap()
}

fn resp_frame_max<M: Method>() -> usize {
    HEADER_LEN + M::INFO.resp_schema.max_size().unwrap()
}

/// The response size hint given to a link is the routed method's, not its
/// interface's largest.
#[test]
fn hint_is_per_method() {
    let mut gw = Gateway {
        far_link: ProxyLink::new(far_link()),
        other_link: ProxyLink::new(other_link()),
    };
    for rqst in [
        frame(Operation::Request, 0, DOUBLE, &1u32),
        frame(Operation::Request, 1, DUMP, &()),
        frame(Operation::Request, 2, NEGATE, &1i32),
    ] {
        let mut backend = TestBackend::new(rqst);
        assert_eq!(gw.serve_one(&mut backend), Ok(Served::Responded));
    }

    let double = resp_frame_max::<far::methods::double>();
    let dump = resp_frame_max::<far::methods::dump>();
    let negate = resp_frame_max::<other::methods::negate>();
    // `double`'s hint would differ from the interface-wide maximum, so the
    // hints below can only be per method.
    assert!(double < dump);
    assert_eq!(
        Some(dump),
        far::info::INTERFACE_INFO
            .max_response_size
            .map(|n| HEADER_LEN + n)
    );
    // Each link got the hint of the method it was sent.
    assert_eq!(gw.far_link.io().hints, [Some(double), Some(dump)]);
    assert_eq!(gw.other_link.io().hints, [Some(negate)]);
}

/// An error reply from the other server is relayed to the client, with the
/// client's sequence number.
#[test]
fn error_responses_are_forwarded() {
    let error = frame(
        Operation::ErrorResponse,
        1,
        WireError::KEY,
        &WireError::SERVER_BAD_BODY,
    );
    let mut gw = Gateway {
        far_link: ProxyLink::new(FakeLink::replying(error)),
        other_link: ProxyLink::new(FakeLink::unused()),
    };
    let mut backend = TestBackend::new(frame(Operation::Request, 11, DOUBLE, &1u32));
    assert_eq!(gw.serve_one(&mut backend), Ok(Served::Responded));
    assert_eq!(
        only(&backend.io.outgoing),
        frame(
            Operation::ErrorResponse,
            11,
            WireError::KEY,
            &WireError::SERVER_BAD_BODY,
        )
    );
}

/// An error reply with sequence number `0` is relayed as it is, not given the
/// client's sequence number.
#[test]
fn seqno_zero_errors_are_passed_on() {
    let error = frame(
        Operation::ErrorResponse,
        0,
        WireError::KEY,
        &WireError::SERVER_BAD_HEADER,
    );
    let mut gw = Gateway {
        far_link: ProxyLink::new(FakeLink::replying(error.clone())),
        other_link: ProxyLink::new(FakeLink::unused()),
    };
    let mut backend = TestBackend::new(frame(Operation::Request, 11, DOUBLE, &1u32));
    assert_eq!(gw.serve_one(&mut backend), Ok(Served::Responded));
    assert_eq!(only(&backend.io.outgoing), error);
}

/// Late replies to earlier link requests are skipped, and the reply to this
/// request is relayed.
#[test]
fn stale_replies_are_skipped() {
    let mut link = far_link();
    link.pending.extend([
        frame(Operation::Response, 9, DOUBLE, &1234u32),
        frame(
            Operation::ErrorResponse,
            9,
            WireError::KEY,
            &WireError::SERVER_BAD_BODY,
        ),
    ]);
    let mut gw = Gateway {
        far_link: ProxyLink::new(link),
        other_link: ProxyLink::new(FakeLink::unused()),
    };
    let mut backend = TestBackend::new(frame(Operation::Request, 3, DOUBLE, &21u32));
    assert_eq!(gw.serve_one(&mut backend), Ok(Served::Responded));
    assert_eq!(
        only(&backend.io.outgoing),
        frame(Operation::Response, 3, DOUBLE, &42u32)
    );
    assert!(gw.far_link.io().pending.is_empty());
}

/// A link that only gives stale replies is given up on, instead of being read
/// forever.
#[test]
fn too_many_stale_replies() {
    let mut link = far_link();
    link.pending
        .extend((0..100).map(|_| frame(Operation::Response, 9, DOUBLE, &1234u32)));
    let mut gw = Gateway {
        far_link: ProxyLink::new(link),
        other_link: ProxyLink::new(FakeLink::unused()),
    };
    let mut backend = TestBackend::new(frame(Operation::Request, 3, DOUBLE, &21u32));
    assert_eq!(
        gw.serve_one(&mut backend),
        Ok(Served::Rejected(ServerError::Proxy(
            ProxyError::BadResponse(ClientError::ResponseBadSeqno)
        )))
    );
}

/// A link I/O error is reported to the client as `SERVER_PROXY_LINK_FAILED`.
#[test]
fn link_io_error() {
    let mut gw = Gateway {
        far_link: ProxyLink::new(FakeLink::new(|_, _| Err("timed out"))),
        other_link: ProxyLink::new(FakeLink::unused()),
    };
    let mut backend = TestBackend::new(frame(Operation::Request, 5, DOUBLE, &1u32));
    assert_eq!(
        gw.serve_one(&mut backend),
        Ok(Served::Rejected(ServerError::Proxy(ProxyError::LinkIo)))
    );
    assert_error_frame(&backend.io.outgoing, 5, WireError::SERVER_PROXY_LINK_FAILED);
}

/// A reply that isn't for this request, or is in another wire version, is not
/// relayed: the client gets `SERVER_PROXY_BAD_RESPONSE` instead.
#[track_caller]
fn assert_bad_link_response(reply: Vec<u8>, expected: ClientError) {
    // Each case uses a new gateway, so the request goes over the link with
    // sequence number 1.
    let mut gw = Gateway {
        far_link: ProxyLink::new(FakeLink::replying(reply)),
        other_link: ProxyLink::new(FakeLink::unused()),
    };
    let mut backend = TestBackend::new(frame(Operation::Request, 5, DOUBLE, &1u32));
    assert_eq!(
        gw.serve_one(&mut backend),
        Ok(Served::Rejected(ServerError::Proxy(
            ProxyError::BadResponse(expected)
        )))
    );
    assert_error_frame(
        &backend.io.outgoing,
        5,
        WireError::SERVER_PROXY_BAD_RESPONSE,
    );
}

/// A reply with another sequence number than the link's is not relayed.
#[test]
fn bad_link_response_seqno() {
    assert_bad_link_response(
        frame(Operation::Response, 6, DOUBLE, &2u32),
        ClientError::ResponseBadSeqno,
    );
}

/// A reply for another method is not relayed.
#[test]
fn bad_link_response_key() {
    assert_bad_link_response(
        frame(Operation::Response, 1, HALVE, &2u32),
        ClientError::ResponseKeyMismatch,
    );
}

/// A reply that is a request is not relayed.
#[test]
fn bad_link_response_operation() {
    assert_bad_link_response(
        frame(Operation::Request, 5, DOUBLE, &2u32),
        ClientError::ResponseBadOperation,
    );
}

/// A reply in an unknown wire version is not relayed.
#[test]
fn bad_link_response_unknown_version() {
    assert_bad_link_response(
        vec![WIRE_VERSION + 1; HEADER_LEN],
        ClientError::ResponseHeaderDeserialize(HeaderError::UnsupportedVersion(WIRE_VERSION + 1)),
    );
}

/// A v1 server's version mismatch reply is not relayed.
#[test]
fn bad_link_response_v1_mismatch() {
    // A v1 server's mismatch reply isn't passed on, so the client doesn't
    // take it as the gateway's version. Only a `legacy-keys` gateway
    // recognizes it as a mismatch reply.
    let expected = if cfg!(feature = "legacy-keys") {
        ClientError::ServerVersionMismatch(WireVersion::V1)
    } else {
        ClientError::ResponseUnexpectedVersion(WireVersion::V1)
    };
    assert_bad_link_response(
        frame_v(
            WireVersion::V1,
            Operation::ErrorResponse,
            1,
            WireError::KEY_V1,
            &WireError::SERVER_VERSION_MISMATCH,
        ),
        expected,
    );
}

/// A request for an interface with no route is an unknown method, as there is
/// no wildcard route.
#[test]
fn unrouted_interface_is_unknown() {
    let mut gw = Gateway {
        far_link: ProxyLink::new(FakeLink::unused()),
        other_link: ProxyLink::new(FakeLink::unused()),
    };
    let mut backend = TestBackend::new(frame(Operation::Request, 4, NOPE, &1u8));
    assert_eq!(
        gw.serve_one(&mut backend),
        Ok(Served::Rejected(ServerError::UnknownMethod))
    );
    assert_error_frame(&backend.io.outgoing, 4, WireError::SERVER_UNKNOWN_METHOD);
}

/// The gateway's key list covers the methods of every route, local and proxied,
/// in route order.
#[test]
fn routed_info_covers_all_routes() {
    let mut expected = Vec::new();
    expected.extend_from_slice(near::keys::ALL_KEYS);
    expected.extend_from_slice(far::keys::ALL_KEYS);
    expected.extend_from_slice(other::keys::ALL_KEYS);
    assert_eq!(gateway::keys::ALL_KEYS, expected);
}

/// A request larger than its method's maximum is rejected without being
/// forwarded, even if it fits the gateway's buffer, and requests at the maximum
/// are still forwarded.
#[test]
fn oversized_requests_are_not_forwarded() {
    let double_max = rqst_frame_max::<far::methods::double>();
    let store_max = rqst_frame_max::<far::methods::store>();
    // A `double` request one byte too large still fits the gateway's buffer,
    // so only the per-method limit can reject it.
    assert!(double_max + 1 < store_max);
    assert!(Bufs::new().rqst_buf.len() >= store_max);

    let mut rqst = frame(Operation::Request, 8, DOUBLE, &1u32);
    rqst.resize(double_max + 1, 0);
    let mut gw = Gateway {
        far_link: ProxyLink::new(FakeLink::unused()),
        other_link: ProxyLink::new(FakeLink::unused()),
    };
    let mut backend = TestBackend::new(rqst);
    assert_eq!(
        gw.serve_one(&mut backend),
        Ok(Served::Rejected(ServerError::Proxy(
            ProxyError::RequestTooLarge
        )))
    );
    assert_error_frame(&backend.io.outgoing, 8, WireError::SERVER_BAD_BODY);

    let mut gw = Gateway {
        far_link: ProxyLink::new(far_link()),
        other_link: ProxyLink::new(FakeLink::unused()),
    };
    let halve_max = rqst_frame_max::<far::methods::halve>();
    for (rqst, max) in [
        (frame(Operation::Request, 9, HALVE, &u32::MAX), halve_max),
        (frame(Operation::Request, 10, STORE, &[7u8; 32]), store_max),
    ] {
        assert_eq!(rqst.len(), max);
        let mut backend = TestBackend::new(rqst);
        assert_eq!(gw.serve_one(&mut backend), Ok(Served::Responded));
    }
}
