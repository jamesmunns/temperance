//! Tests for clients talking to servers of each `WireVersion`, using `nprpc`
//! 2.1.1 as a `WireVersion::V1` server.

use std::cell::RefCell;
use std::rc::Rc;

use temperance::{
    ClientError, ClientIoError, Request, autobuffer,
    io::client::{Backend, Io, VersionSelect},
    wire::{Header, Operation, WireError, WireVersion},
};

#[cfg(feature = "legacy-keys")]
use temperance::interface::Method;

temperance::interface! {
    mod example {
        fn double(u32) -> u32;
    }
}

temperance::interface! {
    /// Doesn't have `double`, so a server for it replies with an error
    mod other {
        fn triple(u32) -> u32;
    }
}

mod old {
    nprpc::interface! {
        mod example {
            fn double(u32) -> u32;
        }
    }
}

/// Types hashed with `postcard-schema` (new) and `postcard-schema-ng` (old),
/// which must give the same `WireVersion::V1` keys.
mod shapes_new {
    use postcard_schema::{
        Schema,
        max_len::{MaxLenStr, MaxLenString},
    };
    use serde::{Deserialize, Serialize};

    #[derive(Serialize, Deserialize, Schema)]
    pub struct Point {
        pub x: i32,
        pub y: Option<u8>,
    }

    #[derive(Serialize, Deserialize, Schema)]
    pub enum Shape {
        Dot,
        Circle(u16),
        Line { a: i8, b: [u8; 4] },
    }

    temperance::interface! {
        mod bounded {
            fn strs(MaxLenStr<'rqst, 8>) -> MaxLenString<16>;
            fn point(Point) -> Shape;
            fn text(&'rqst str) -> Vec<Option<(bool, char)>>;
            fn unit(()) -> u64;
        }
    }
}

mod shapes_old {
    use postcard_schema_ng::{
        Schema,
        max_len::{MaxLenStr, MaxLenString},
    };
    use serde::{Deserialize, Serialize};

    #[derive(Serialize, Deserialize, Schema)]
    pub struct Point {
        pub x: i32,
        pub y: Option<u8>,
    }

    #[derive(Serialize, Deserialize, Schema)]
    pub enum Shape {
        Dot,
        Circle(u16),
        Line { a: i8, b: [u8; 4] },
    }

    nprpc::interface! {
        mod bounded {
            fn strs(MaxLenStr<'rqst, 8>) -> MaxLenString<16>;
            fn point(Point) -> Shape;
            fn text(&'rqst str) -> Vec<Option<(bool, char)>>;
            fn unit(()) -> u64;
        }
    }
}

use example::Client as _;

autobuffer!(Bufs, example);

struct Doubler;

impl example::Server for Doubler {
    fn double(&mut self, rqst: Request<u32>) -> u32 {
        *rqst.body * 2
    }
}

impl other::Server for Doubler {
    fn triple(&mut self, rqst: Request<u32>) -> u32 {
        *rqst.body * 3
    }
}

impl old::example::Server for Doubler {
    fn double(&mut self, rqst: nprpc::Request<u32>) -> u32 {
        *rqst.body * 2
    }
}

/// Which server answers the client's requests
#[derive(Clone, Copy)]
enum Server {
    /// `temperance`, `WireVersion::V2`
    New,
    /// `temperance`, without `example::double`
    NewOther,
    /// `nprpc` 2.1.1, `WireVersion::V1`
    Old,
}

/// Runs one request through a server, returning the response frame
fn serve(server: Server, rqst: &[u8]) -> Vec<u8> {
    match server {
        Server::New | Server::NewOther => {
            use temperance::io::server as s;
            struct Io2(Option<Vec<u8>>, Vec<u8>);
            impl s::Io for Io2 {
                type Meta = ();
                type Error = ();
                fn recv_one_frame_raw(
                    &mut self,
                    buf: &mut [u8],
                ) -> Result<Option<s::ReceivedFrame<()>>, s::ServerIoError<()>> {
                    let Some(f) = self.0.take() else {
                        return Ok(None);
                    };
                    buf[..f.len()].copy_from_slice(&f);
                    Ok(Some(s::ReceivedFrame {
                        meta: (),
                        len: f.len(),
                    }))
                }
                fn send_one_frame_raw(
                    &mut self,
                    _meta: (),
                    frame: &[u8],
                ) -> Result<(), s::ServerIoError<()>> {
                    self.1 = frame.to_vec();
                    Ok(())
                }
            }
            struct B2(Bufs, Io2);
            impl s::Backend for B2 {
                type Storage = Bufs;
                type Io = Io2;
                fn parts(&mut self) -> (&mut Bufs, &mut Io2) {
                    (&mut self.0, &mut self.1)
                }
            }
            let mut b = B2(Bufs::new(), Io2(Some(rqst.to_vec()), Vec::new()));
            match server {
                Server::New => {
                    let _ = example::Server::serve_one(&mut Doubler, &mut b).unwrap();
                }
                _ => {
                    let _ = other::Server::serve_one(&mut Doubler, &mut b).unwrap();
                }
            }
            b.1.1
        }
        Server::Old => {
            use nprpc::io::server as s;
            struct OldBufs(Vec<u8>, Vec<u8>);
            impl nprpc::io::Storage for OldBufs {
                fn buffers(&mut self) -> nprpc::io::StorageView<'_> {
                    nprpc::io::StorageView {
                        rqst_buf: &mut self.0,
                        resp_buf: &mut self.1,
                    }
                }
            }
            struct OldIo(Option<Vec<u8>>, Vec<u8>);
            impl s::Io for OldIo {
                type Meta = ();
                type Error = ();
                fn recv_one_frame_raw<'d>(
                    &mut self,
                    buf: &'d mut [u8],
                ) -> Result<Option<s::RawIoFrame<'d, ()>>, s::ServerIoError<()>> {
                    let Some(f) = self.0.take() else {
                        return Ok(None);
                    };
                    let raw = &mut buf[..f.len()];
                    raw.copy_from_slice(&f);
                    Ok(Some(s::RawIoFrame { meta: (), raw }))
                }
                fn send_one_frame_raw(
                    &mut self,
                    out: s::RawIoFrame<'_, ()>,
                ) -> Result<(), s::ServerIoError<()>> {
                    self.1 = out.raw.to_vec();
                    Ok(())
                }
            }
            struct OldBackend(OldBufs, OldIo);
            impl s::Backend for OldBackend {
                type Storage = OldBufs;
                type Io = OldIo;
                fn parts(&mut self) -> (&mut OldBufs, &mut OldIo) {
                    (&mut self.0, &mut self.1)
                }
            }
            let mut b = OldBackend(
                OldBufs(vec![0; 64], vec![0; 64]),
                OldIo(Some(rqst.to_vec()), Vec::new()),
            );
            let _ = old::example::Server::serve_one(&mut Doubler, &mut b).unwrap();
            b.1.1
        }
    }
}

/// Sends each request to `server`, and records the versions of the requests
struct LoopIo {
    server: Server,
    sent: Rc<RefCell<Vec<u8>>>,
    /// Report a reply longer than the response buffer
    too_long: bool,
}

impl Io for LoopIo {
    type Error = ();

    fn send_then_receive_raw_frames(
        &mut self,
        outgoing: &[u8],
        incoming: &mut [u8],
        _max_resp_frame: Option<usize>,
    ) -> Result<usize, ()> {
        self.sent.borrow_mut().push(outgoing[0]);
        let reply = serve(self.server, outgoing);
        if self.too_long {
            return Ok(incoming.len() + 1);
        }
        incoming[..reply.len()].copy_from_slice(&reply);
        Ok(reply.len())
    }

    fn receive_raw_frame(
        &mut self,
        _incoming: &mut [u8],
        _max_resp_frame: Option<usize>,
    ) -> Result<Option<usize>, Self::Error> {
        Ok(None)
    }
}

struct Client {
    bufs: Bufs,
    io: LoopIo,
    select: Option<VersionSelect>,
}

impl Backend for Client {
    type Storage = Bufs;
    type Io = LoopIo;
    type Policy = temperance::io::client::StandardPolicy;

    fn next_sequence_number(&mut self) -> u16 {
        42
    }

    fn parts(&mut self) -> (&mut Bufs, &mut LoopIo) {
        (&mut self.bufs, &mut self.io)
    }

    fn version_select(&mut self) -> Option<&mut VersionSelect> {
        self.select.as_mut()
    }
}

/// A client for `server`, and the versions of the requests it sends
fn client(server: Server, select: Option<VersionSelect>) -> (Client, Rc<RefCell<Vec<u8>>>) {
    let sent = Rc::new(RefCell::new(Vec::new()));
    let client = Client {
        bufs: Bufs::new(),
        io: LoopIo {
            server,
            sent: sent.clone(),
            too_long: false,
        },
        select,
    };
    (client, sent)
}

fn double(c: &mut Client, n: u32) -> Result<u32, ClientIoError<()>> {
    c.double(&n).map(|r| r.body)
}

#[test]
fn v1_error_key_matches_nprpc() {
    assert_eq!(
        WireError::KEY_V1.to_bytes(),
        nprpc::wire::WireError::KEY.to_bytes()
    );
    assert_ne!(WireError::KEY, WireError::KEY_V1);
    assert_eq!(WireError::key_for(WireVersion::V1), WireError::KEY_V1);
    assert_eq!(WireError::key_for(WireVersion::V2), WireError::KEY);
}

#[cfg(feature = "legacy-keys")]
#[test]
fn v1_keys_match_nprpc() {
    assert_eq!(
        <example::methods::double as Method>::KEY_V1.to_bytes(),
        <old::example::methods::double as nprpc::interface::Method>::KEY.to_bytes(),
    );
    assert_ne!(
        <example::methods::double as Method>::KEY,
        <example::methods::double as Method>::KEY_V1,
    );
}

/// Bounded types, derived types, and other shapes
#[cfg(feature = "legacy-keys")]
#[test]
fn v1_keys_match_nprpc_bounded() {
    macro_rules! same {
        ($($m:ident),*) => {$(
            assert_eq!(
                <shapes_new::bounded::methods::$m as Method>::KEY_V1.to_bytes(),
                <shapes_old::bounded::methods::$m as nprpc::interface::Method>::KEY.to_bytes(),
                stringify!($m),
            );
        )*};
    }
    same!(strs, point, text, unit);
}

#[test]
fn default_new_server() {
    let (mut c, sent) = client(Server::New, None);
    assert_eq!(double(&mut c, 21), Ok(42));
    assert_eq!(*sent.borrow(), [2]);
}

#[test]
fn default_old_server() {
    let (mut c, sent) = client(Server::Old, None);
    // Only a `legacy-keys` client confirms the mismatch reply. Without it, any
    // reply in another version is unexpected.
    let expected = if cfg!(feature = "legacy-keys") {
        ClientError::ServerVersionMismatch(WireVersion::V1)
    } else {
        ClientError::ResponseUnexpectedVersion(WireVersion::V1)
    };
    assert_eq!(double(&mut c, 21), Err(ClientIoError::Client(expected)));
    assert_eq!(*sent.borrow(), [2]);
}

/// What `Auto` becomes once a `V2` server has replied: resolved with
/// `legacy-keys`, and left as is without it, where it means `CURRENT`
const AUTO_AFTER_V2: VersionSelect = if cfg!(feature = "legacy-keys") {
    VersionSelect::Fixed(WireVersion::V2)
} else {
    VersionSelect::Auto
};

#[test]
fn auto_new_server() {
    let (mut c, sent) = client(Server::New, Some(VersionSelect::Auto));
    assert_eq!(double(&mut c, 21), Ok(42));
    assert_eq!(c.select, Some(AUTO_AFTER_V2));
    assert_eq!(double(&mut c, 2), Ok(4));
    assert_eq!(*sent.borrow(), [2, 2]);
}

/// A server error in our version also shows which version the server speaks
#[test]
fn auto_new_server_error() {
    let (mut c, sent) = client(Server::NewOther, Some(VersionSelect::Auto));
    assert_eq!(
        double(&mut c, 21),
        Err(ClientIoError::Client(ClientError::Server(
            WireError::SERVER_UNKNOWN_METHOD
        )))
    );
    assert_eq!(c.select, Some(AUTO_AFTER_V2));
    assert_eq!(*sent.borrow(), [2]);
}

#[test]
fn reply_longer_than_buffer() {
    for select in [None, Some(VersionSelect::Auto)] {
        let (mut c, _sent) = client(Server::New, select);
        c.io.too_long = true;
        assert_eq!(
            double(&mut c, 21),
            Err(ClientIoError::Client(ClientError::ResponseOutsideBuffer))
        );
    }
}

#[cfg(feature = "legacy-keys")]
#[test]
fn raw_versioned_old_server() {
    let (mut c, sent) = client(Server::Old, None);
    let key = <example::methods::double as Method>::KEY_V1;
    let resp = c
        .send_then_receive_raw_versioned(WireVersion::V1, key, &[21])
        .unwrap();
    assert_eq!(resp.hedr.version, WireVersion::V1);
    assert_eq!(resp.body, [42]);
    assert_eq!(*sent.borrow(), [1]);
}

#[cfg(feature = "legacy-keys")]
#[test]
fn raw_versioned_new_server() {
    let (mut c, _sent) = client(Server::New, None);
    let key = <example::methods::double as Method>::KEY_V1;
    assert_eq!(
        c.send_then_receive_raw_versioned(WireVersion::V1, key, &[21]),
        Err(ClientIoError::Client(ClientError::ServerVersionMismatch(
            WireVersion::V2
        )))
    );
}

/// A response in another version that isn't a version mismatch error
#[test]
fn other_version_response() {
    struct Canned(Vec<u8>);
    impl Io for Canned {
        type Error = ();
        fn send_then_receive_raw_frames(
            &mut self,
            _: &[u8],
            incoming: &mut [u8],
            _max_resp_frame: Option<usize>,
        ) -> Result<usize, ()> {
            incoming[..self.0.len()].copy_from_slice(&self.0);
            Ok(self.0.len())
        }

        fn receive_raw_frame(
            &mut self,
            _incoming: &mut [u8],
            _max_resp_frame: Option<usize>,
        ) -> Result<Option<usize>, Self::Error> {
            Ok(None)
        }
    }
    struct CannedClient(Bufs, Canned);
    impl Backend for CannedClient {
        type Storage = Bufs;
        type Io = Canned;
        type Policy = temperance::io::client::StandardPolicy;
        fn next_sequence_number(&mut self) -> u16 {
            42
        }
        fn parts(&mut self) -> (&mut Bufs, &mut Canned) {
            (&mut self.0, &mut self.1)
        }
    }

    // A v1 response to `double`, as if the client had sent a v1 request
    let mut frame = [0u8; 13];
    Header {
        version: WireVersion::V1,
        op: Operation::Response,
        seqno: 42,
        key: postcard_schema::Key::from_bytes([1, 2, 3, 4, 5, 6, 7, 8]),
    }
    .write_to(&mut frame)
    .unwrap();
    frame[12] = 42;

    let mut c = CannedClient(Bufs::new(), Canned(frame.to_vec()));
    assert_eq!(
        c.double(&21).map(|r| r.body),
        Err(ClientIoError::Client(
            ClientError::ResponseUnexpectedVersion(WireVersion::V1)
        ))
    );
}

#[cfg(feature = "legacy-keys")]
mod legacy {
    use super::*;

    #[test]
    fn auto_old_server() {
        let (mut c, sent) = client(Server::Old, Some(VersionSelect::Auto));
        assert_eq!(double(&mut c, 21), Ok(42));
        assert_eq!(c.select, Some(VersionSelect::Fixed(WireVersion::V1)));
        assert_eq!(double(&mut c, 2), Ok(4));
        assert_eq!(*sent.borrow(), [2, 1, 1]);
    }

    #[test]
    fn fixed_v1_old_server() {
        let (mut c, sent) = client(Server::Old, Some(VersionSelect::Fixed(WireVersion::V1)));
        assert_eq!(double(&mut c, 21), Ok(42));
        assert_eq!(*sent.borrow(), [1]);
    }

    #[test]
    fn fixed_v1_new_server() {
        let (mut c, _sent) = client(Server::New, Some(VersionSelect::Fixed(WireVersion::V1)));
        assert_eq!(
            double(&mut c, 21),
            Err(ClientIoError::Client(ClientError::ServerVersionMismatch(
                WireVersion::V2
            )))
        );
    }
}

#[cfg(not(feature = "legacy-keys"))]
mod no_legacy {
    use super::*;

    #[test]
    fn auto_old_server() {
        let (mut c, sent) = client(Server::Old, Some(VersionSelect::Auto));
        // Without V1 keys, the old server's reply is just unexpected.
        assert_eq!(
            double(&mut c, 21),
            Err(ClientIoError::Client(
                ClientError::ResponseUnexpectedVersion(WireVersion::V1)
            ))
        );
        assert_eq!(c.select, Some(VersionSelect::Auto));
        assert_eq!(*sent.borrow(), [2]);
    }

    #[test]
    fn fixed_v1() {
        let (mut c, sent) = client(Server::Old, Some(VersionSelect::Fixed(WireVersion::V1)));
        assert_eq!(
            double(&mut c, 21),
            Err(ClientIoError::Client(ClientError::NoKeyForVersion(
                WireVersion::V1
            )))
        );
        assert!(sent.borrow().is_empty());
    }
}
