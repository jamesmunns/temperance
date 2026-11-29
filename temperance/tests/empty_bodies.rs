//! Tests for an interface whose requests and responses are all `()`, so its
//! request buffer only fits a header

mod common;

use common::{Client, Reply, serve_frame};
use postcard_schema::Schema;
use temperance::{
    ClientError, ClientIoError, Request, Served, ServerError, autobuffer, interface,
    interface::Method,
    io::client::Backend,
    wire::{HEADER_LEN, WireError},
};

interface! {
    mod unit {
        fn ping(()) -> ();
    }
}

interface! {
    mod other {
        fn nope(()) -> ();
    }
}

use unit::Client as _;

autobuffer!(Bufs, unit);

struct Impl;

impl unit::Server for Impl {
    fn ping(&mut self, _rqst: Request<()>) {}
}

fn client() -> Client<Bufs, impl FnMut(&[u8]) -> Reply> {
    Client::new(Bufs::new(), |frame: &[u8]| {
        serve_frame(Bufs::new(), frame, |side| {
            <Impl as unit::Server>::serve_one(&mut Impl, side).unwrap()
        })
    })
}

#[test]
fn buffers() {
    let bufs = Bufs::new();
    assert_eq!(bufs.rqst_buf.len(), HEADER_LEN);
    // Room for an error reply, though `()` responses are empty
    assert_eq!(
        bufs.resp_buf.len(),
        HEADER_LEN + WireError::SCHEMA.max_size().unwrap()
    );
}

#[test]
fn responds() {
    let mut client = client();
    assert_eq!(client.ping(&()).unwrap().body, ());
    assert_eq!(client.io.served, [Served::Responded]);
}

#[test]
fn error_replies_fit() {
    let mut client = client();
    let resp = client.send_then_receive_raw(<other::methods::nope as Method>::KEY, &[]);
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
fn request_bodies_do_not_fit() {
    // The client can't send a body to a method that takes `()`.
    let mut client = client();
    assert!(matches!(
        client.send_then_receive_raw(<unit::methods::ping as Method>::KEY, &[0]),
        Err(ClientIoError::Client(ClientError::RequestSerialize(_)))
    ));
    assert_eq!(client.io.served, []);
}
