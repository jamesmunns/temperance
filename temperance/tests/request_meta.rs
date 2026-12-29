//! Servers can find out where a request came from via metadata

use core::cell::RefCell;

use temperance::{
    ProxyLink, Request, Served, autobuffer, compose_interfaces, interface,
    io::{
        client,
        server::{Backend, FromMeta, Io, ReceivedFrame, ServerIoError},
    },
    route_interfaces,
    wire::{HEADER_LEN, Header, Operation, WireVersion},
};

interface! {
    mod who {
        fn peer(()) -> u16;
    }
}

interface! {
    mod math {
        fn double(u32) -> u32;
    }
}

compose_interfaces! {
    mod: both,
    interfaces: [
        crate::who,
        crate::math,
    ]
}

autobuffer!(Bufs, both);

/// What `FakeIo` knows about a request
struct FakeMeta {
    port: u16,
}

/// The part of `FakeMeta` that's for servers
struct Port(u16);

impl FromMeta<FakeMeta> for Port {
    fn from_meta(meta: &FakeMeta) -> Self {
        Self(meta.port)
    }
}

struct FakeIo {
    rqst: Vec<u8>,
    sent: RefCell<Vec<(u16, Vec<u8>)>>,
}

impl Io for FakeIo {
    type Error = ();
    type Meta = FakeMeta;

    fn recv_one_frame_raw(
        &mut self,
        buf: &mut [u8],
    ) -> Result<Option<ReceivedFrame<FakeMeta>>, ServerIoError<()>> {
        buf[..self.rqst.len()].copy_from_slice(&self.rqst);
        Ok(Some(ReceivedFrame {
            meta: FakeMeta { port: 42 },
            len: self.rqst.len(),
        }))
    }

    fn send_one_frame_raw(
        &mut self,
        meta: FakeMeta,
        frame: &[u8],
    ) -> Result<(), ServerIoError<()>> {
        self.sent.borrow_mut().push((meta.port, frame.to_vec()));
        Ok(())
    }
}

struct FakeBackend {
    bufs: Bufs,
    io: FakeIo,
}

impl Backend for FakeBackend {
    type Storage = Bufs;
    type Io = FakeIo;

    fn parts(&mut self) -> (&mut Bufs, &mut FakeIo) {
        (&mut self.bufs, &mut self.io)
    }
}

/// A backend that receives a request for `M` with the encoded `body`
fn backend<M: temperance::interface::Method>(body: &[u8]) -> FakeBackend {
    let hedr = Header {
        version: WireVersion::CURRENT,
        op: Operation::Request,
        seqno: 7,
        key: M::KEY,
    };
    let mut rqst = vec![0; HEADER_LEN + body.len()];
    hedr.write_to(&mut rqst).unwrap().copy_from_slice(body);
    FakeBackend {
        bufs: Bufs::new(),
        io: FakeIo {
            rqst,
            sent: RefCell::new(vec![]),
        },
    }
}

/// The body of the only response that was sent, which has to have gone to the
/// client that sent the request
fn response(backend: &FakeBackend) -> Vec<u8> {
    let sent = backend.io.sent.borrow();
    let [(port, frame)] = &sent[..] else {
        panic!("expected one response, not {}", sent.len());
    };
    assert_eq!(*port, 42);
    frame[HEADER_LEN..].to_vec()
}

/// Uses the metadata for one interface, and doesn't need it for the other
struct Server;

impl who::Server<Port> for Server {
    fn peer(&mut self, rqst: Request<(), Port>) -> u16 {
        rqst.meta.0
    }
}

impl<M> math::Server<M> for Server {
    fn double(&mut self, rqst: Request<u32, M>) -> u32 {
        *rqst.body * 2
    }
}

/// Doesn't mention metadata at all
struct PlainServer;

impl math::Server for PlainServer {
    fn double(&mut self, rqst: Request<u32>) -> u32 {
        *rqst.body * 2
    }
}

struct NoLink;

impl client::Io for NoLink {
    type Error = ();

    fn send_then_receive_raw_frames(
        &mut self,
        _: &[u8],
        _: &mut [u8],
        _: Option<usize>,
    ) -> Result<usize, ()> {
        Err(())
    }

    fn receive_raw_frame(&mut self, _: &mut [u8], _: Option<usize>) -> Result<Option<usize>, ()> {
        Ok(None)
    }
}

struct Gateway {
    link: ProxyLink<NoLink>,
}

impl who::Server<Port> for Gateway {
    fn peer(&mut self, rqst: Request<(), Port>) -> u16 {
        rqst.meta.0
    }
}

route_interfaces! {
    mod: gateway,
    server: Gateway,
    meta: Port,
    routes: [
        crate::who => local,
        crate::math => proxy(link),
    ]
}

#[test]
fn method_gets_meta() {
    use who::Server as _;
    let mut backend = backend::<who::methods::peer>(&[]);
    assert_eq!(Server.serve_one(&mut backend), Ok(Served::Responded));
    assert_eq!(response(&backend), [42]);
}

#[test]
fn composed_method_gets_meta() {
    use both::Server as _;
    let mut backend = backend::<who::methods::peer>(&[]);
    assert_eq!(Server.serve_one(&mut backend), Ok(Served::Responded));
    assert_eq!(response(&backend), [42]);
}

#[test]
fn composed_method_ignores_meta() {
    use both::Server as _;
    let mut backend = backend::<math::methods::double>(&[3]);
    assert_eq!(Server.serve_one(&mut backend), Ok(Served::Responded));
    assert_eq!(response(&backend), [6]);
}

#[test]
fn plain_server_works_with_any_meta() {
    use math::Server as _;
    let mut backend = backend::<math::methods::double>(&[3]);
    assert_eq!(PlainServer.serve_one(&mut backend), Ok(Served::Responded));
    assert_eq!(response(&backend), [6]);
}

#[test]
fn local_route_gets_meta() {
    use gateway::Server as _;
    let mut backend = backend::<who::methods::peer>(&[]);
    let mut gateway = Gateway {
        link: ProxyLink::new(NoLink),
    };
    assert_eq!(gateway.serve_one(&mut backend), Ok(Served::Responded));
    assert_eq!(response(&backend), [42]);
}
