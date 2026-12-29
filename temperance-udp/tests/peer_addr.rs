//! A server can find out the address that a request came from

use std::{
    net::{SocketAddr, UdpSocket},
    time::Duration,
};

use temperance::{
    Request, Served, autobuffer, interface,
    interface::Method,
    wire::{HEADER_LEN, Header, Operation, WireVersion},
};
use temperance_udp::UdpServer;

interface! {
    mod example {
        fn port(()) -> u16;
    }
}

autobuffer!(Bufs, example);

/// Records the address that it was last called from
struct Recorder {
    peer: Option<SocketAddr>,
}

impl example::Server<SocketAddr> for Recorder {
    fn port(&mut self, rqst: Request<(), SocketAddr>) -> u16 {
        self.peer = Some(*rqst.meta);
        rqst.meta.port()
    }
}

#[test]
fn method_gets_peer_addr() {
    use example::Server as _;

    let mut udp = UdpServer::bind("127.0.0.1:0", Bufs::new()).unwrap();
    let client = UdpSocket::bind("127.0.0.1:0").unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();

    let mut rqst = [0; HEADER_LEN];
    let hedr = Header {
        version: WireVersion::CURRENT,
        op: Operation::Request,
        seqno: 1,
        key: example::methods::port::KEY,
    };
    hedr.write_to(&mut rqst).unwrap();
    client
        .send_to(&rqst, udp.socket().local_addr().unwrap())
        .unwrap();

    let mut server = Recorder { peer: None };
    // The request may take a moment to arrive
    let served = loop {
        match server.serve_one(&mut udp).unwrap() {
            Served::Idle => std::thread::sleep(Duration::from_millis(1)),
            served => break served,
        }
    };
    assert_eq!(served, Served::Responded);
    assert_eq!(server.peer, Some(client.local_addr().unwrap()));
}
