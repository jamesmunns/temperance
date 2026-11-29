//! Tests for interfaces composed with `compose_interfaces!`, served in memory
//! through `serve_one`

use postcard_schema::max_len::MaxLenStr;
use temperance::{
    ClientError, ClientIoError, Request, Served, ServerError, ServerIoError, autobuffer,
    compose_interfaces, interface,
    interface::{InterfaceInfo, Method},
    io::{client, server},
    wire::WireError,
};

interface! {
    mod first {
        fn double(u32) -> u32;
        fn name(()) -> MaxLenStr<'resp, 8>;
    }
}

interface! {
    mod second {
        fn negate(i32) -> i32;
        fn store([u8; 32]) -> ();
    }
}

interface! {
    mod unrouted {
        fn nope(u8) -> u8;
    }
}

compose_interfaces! {
    mod: composite,
    interfaces: [crate::first, crate::second]
}

use first::Client as _;
use second::Client as _;

autobuffer!(Bufs, composite);

/// Serves both interfaces, with a name to borrow responses from
struct Impl {
    name: String,
}

impl first::Server for Impl {
    fn double(&mut self, rqst: Request<u32>) -> u32 {
        *rqst.body * 2
    }

    fn name(&mut self, _rqst: Request<()>) -> MaxLenStr<'_, 8> {
        MaxLenStr::try_from(self.name.as_str()).unwrap()
    }
}

impl second::Server for Impl {
    fn negate(&mut self, rqst: Request<i32>) -> i32 {
        -*rqst.body
    }

    fn store(&mut self, _rqst: Request<[u8; 32]>) {}
}

/// Server I/O that receives one frame, and keeps the frame sent back
struct OneFrame {
    incoming: Option<Vec<u8>>,
    outgoing: Option<Vec<u8>>,
}

impl server::Io for OneFrame {
    type Meta = ();
    type Error = ();

    fn recv_one_frame_raw(
        &mut self,
        incoming: &mut [u8],
    ) -> Result<Option<server::ReceivedFrame<()>>, ServerIoError<()>> {
        let Some(frame) = self.incoming.take() else {
            return Ok(None);
        };
        incoming[..frame.len()].copy_from_slice(&frame);
        Ok(Some(server::ReceivedFrame {
            meta: (),
            len: frame.len(),
        }))
    }

    fn send_one_frame_raw(
        &mut self,
        outgoing: server::RawIoFrame<'_, ()>,
    ) -> Result<(), ServerIoError<()>> {
        self.outgoing = Some(outgoing.raw.to_vec());
        Ok(())
    }
}

struct ServerSide {
    bufs: Bufs,
    io: OneFrame,
}

impl server::Backend for ServerSide {
    type Storage = Bufs;
    type Io = OneFrame;

    fn parts(&mut self) -> (&mut Bufs, &mut OneFrame) {
        (&mut self.bufs, &mut self.io)
    }
}

struct Loopback {
    server: Impl,
    served: Vec<Served>,
}

impl client::Io for Loopback {
    type Error = ();

    fn send_then_receive_raw_frames(
        &mut self,
        outgoing: &[u8],
        incoming: &mut [u8],
        _max_resp_frame: Option<usize>,
    ) -> Result<usize, ()> {
        let mut side = ServerSide {
            bufs: Bufs::new(),
            io: OneFrame {
                incoming: Some(outgoing.to_vec()),
                outgoing: None,
            },
        };
        let served = <Impl as composite::Server>::serve_one(&mut self.server, &mut side).unwrap();
        self.served.push(served);
        let reply = side.io.outgoing.ok_or(())?;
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
    io: Loopback,
    seqno: u16,
}

impl client::Backend for Client {
    type Storage = Bufs;
    type Io = Loopback;

    fn next_sequence_number(&mut self) -> u16 {
        self.seqno = self.seqno.wrapping_add(1);
        self.seqno
    }

    fn parts(&mut self) -> (&mut Bufs, &mut Loopback) {
        (&mut self.bufs, &mut self.io)
    }
}

fn client() -> Client {
    Client {
        bufs: Bufs::new(),
        io: Loopback {
            server: Impl {
                name: "temper".into(),
            },
            served: Vec::new(),
        },
        seqno: 0,
    }
}

#[test]
fn dispatches_to_each_interface() {
    let mut client = client();

    let resp = client.double(&21).unwrap();
    assert_eq!((resp.hedr.seqno, resp.body), (1, 42));

    // `second` is reached only after `first` passes the request on.
    let resp = client.negate(&5).unwrap();
    assert_eq!((resp.hedr.seqno, resp.body), (2, -5));

    assert!(client.store(&[7; 32]).is_ok());
    assert_eq!(&*client.name(&()).unwrap().body, "temper");

    assert_eq!(client.io.served, [const { Served::Responded }; 4]);
}

#[test]
fn unknown_method() {
    let mut client = client();
    let resp = client::Backend::send_then_receive_raw(
        &mut client,
        <unrouted::methods::nope as Method>::KEY,
        &[1],
    );
    assert_eq!(
        resp,
        Err(ClientIoError::Client(ClientError::Server(
            WireError::SERVER_UNKNOWN_METHOD
        )))
    );
    assert_eq!(
        client.io.served,
        [Served::Rejected(ServerError::UnknownMethod)]
    );
}

#[test]
fn sizes_cover_every_interface() {
    const COMPOSITE: InterfaceInfo = composite::info::INTERFACE_INFO;
    const FIRST: InterfaceInfo = first::info::INTERFACE_INFO;
    const SECOND: InterfaceInfo = second::info::INTERFACE_INFO;

    // The largest request is in `second`, and the largest response in `first`,
    // so the composite has to look at both.
    assert!(FIRST.max_request_size < SECOND.max_request_size);
    assert!(FIRST.max_response_size > SECOND.max_response_size);
    assert_eq!(COMPOSITE.max_request_size, SECOND.max_request_size);
    assert_eq!(COMPOSITE.max_response_size, FIRST.max_response_size);

    let keys = |info: &InterfaceInfo| info.methods.iter().map(|m| m.key).collect::<Vec<_>>();
    assert_eq!(keys(&COMPOSITE), [keys(&FIRST), keys(&SECOND)].concat());
    assert_eq!(composite::keys::ALL_KEYS, keys(&COMPOSITE));
}
