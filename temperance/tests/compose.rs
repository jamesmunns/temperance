//! Tests for interfaces composed with `compose_interfaces!`, served in memory
//! through `serve_one`

mod common;

use common::{Client, Reply, serve_frame};
use postcard_schema::max_len::MaxLenStr;
use temperance::{
    ClientError, ClientIoError, Request, Served, ServerError, autobuffer, compose_interfaces,
    interface,
    interface::{InterfaceInfo, Method},
    io::client::Backend,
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

/// A client served in memory by an [`Impl`] through the composite's `serve_one`
fn client() -> Client<Bufs, impl FnMut(&[u8]) -> Reply> {
    let mut server = Impl {
        name: "temper".into(),
    };
    Client::new(Bufs::new(), move |frame: &[u8]| {
        serve_frame(Bufs::new(), frame, |side| {
            <Impl as composite::Server>::serve_one(&mut server, side).unwrap()
        })
    })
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
    let resp = client.send_then_receive_raw(<unrouted::methods::nope as Method>::KEY, &[1]);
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
