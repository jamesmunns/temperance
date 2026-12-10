//! Tests for `route_interfaces!` over UDP sockets on localhost

use std::{
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

use temperance::{
    ClientError, ClientIoError, ProxyError, ProxyLink, Request, Served, ServerError, autobuffer,
    interface,
    io::Storage,
    route_interfaces,
    wire::{Operation, WireError},
};
use temperance_udp::{UdpClient, UdpServer, client::ConnectedUdpSocket};

interface! {
    mod near {
        fn add_one(u32) -> u32;
    }
}

interface! {
    mod far {
        fn double(u32) -> u32;
    }
}

route_interfaces! {
    mod: gateway,
    server: Gateway,
    routes: [
        crate::near => local,
        crate::far => proxy(far_link),
    ]
}

autobuffer!(FarBufs, far);
autobuffer!(GatewayBufs, gateway);

use far::Client as _;
use near::Client as _;

/// The server proxied to as `far`
struct Doubler;

impl far::Server for Doubler {
    fn double(&mut self, rqst: Request<u32>) -> u32 {
        *rqst.body * 2
    }
}

/// Like [`Doubler`], but answers its first request after `delay`
struct SlowFirst {
    delay: Option<Duration>,
}

impl far::Server for SlowFirst {
    fn double(&mut self, rqst: Request<u32>) -> u32 {
        if let Some(delay) = self.delay.take() {
            std::thread::sleep(delay);
        }
        *rqst.body * 2
    }
}

/// Serves `near` locally, and proxies `far` over a UDP socket
struct Gateway {
    far_link: ProxyLink<ConnectedUdpSocket>,
}

impl Gateway {
    fn to(target: SocketAddr, timeout: Duration) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.connect(target).unwrap();
        socket.set_read_timeout(Some(timeout)).unwrap();
        Self {
            far_link: ProxyLink::new(ConnectedUdpSocket::new(socket)),
        }
    }
}

impl near::Server for Gateway {
    fn add_one(&mut self, rqst: Request<u32>) -> u32 {
        *rqst.body + 1
    }
}

/// A server on its own thread, collecting each non-idle `Served` until stopped
struct TestServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Vec<Served>>>,
}

impl TestServer {
    fn start<S, F>(storage: S, mut serve_one: F) -> Self
    where
        S: Storage + Send + 'static,
        F: FnMut(&mut UdpServer<S>) -> Served + Send + 'static,
    {
        let mut udp = UdpServer::bind("127.0.0.1:0", storage).unwrap();
        udp.set_timeout(Some(Duration::from_millis(10))).unwrap();
        let addr = udp.socket().local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let stop = stop.clone();
            move || {
                let mut served = vec![];
                while !stop.load(Ordering::Relaxed) {
                    match serve_one(&mut udp) {
                        Served::Idle => {}
                        s => served.push(s),
                    }
                }
                served
            }
        });
        Self {
            addr,
            stop,
            thread: Some(thread),
        }
    }

    fn doubler() -> Self {
        Self::start(FarBufs::new(), |udp| {
            <Doubler as far::Server>::serve_one(&mut Doubler, udp).unwrap()
        })
    }

    fn slow_first(delay: Duration) -> Self {
        let mut server = SlowFirst { delay: Some(delay) };
        Self::start(FarBufs::new(), move |udp| {
            <SlowFirst as far::Server>::serve_one(&mut server, udp).unwrap()
        })
    }

    fn gateway(mut gw: Gateway) -> Self {
        Self::start(GatewayBufs::new(), move |udp| {
            <Gateway as gateway::Server>::serve_one(&mut gw, udp).unwrap()
        })
    }

    fn stop(mut self) -> Vec<Served> {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn client(server: &TestServer) -> UdpClient<GatewayBufs> {
    let client = UdpClient::connect(server.addr, GatewayBufs::new()).unwrap();
    client.set_timeout(Some(Duration::from_secs(5))).unwrap();
    client
}

/// Over real UDP sockets, local and proxied methods both work through one
/// gateway, and the client gets its own sequence numbers back.
#[test]
fn local_and_proxied() {
    let backend = TestServer::doubler();
    let gw = TestServer::gateway(Gateway::to(backend.addr, Duration::from_secs(5)));
    let mut client = client(&gw);

    assert_eq!(client.add_one(&41).unwrap().body, 42);
    // Each proxied reply is a response with the client's own seqno (the
    // client's first seqno went to `add_one`).
    for (n, seqno) in [3u32, 100, u32::MAX / 2].into_iter().zip(1u16..) {
        let resp = client.double(&n).unwrap();
        assert_eq!(resp.hedr.op, Operation::Response);
        assert_eq!(resp.hedr.seqno, seqno);
        assert_eq!(resp.body, n * 2);
    }

    // The gateway answered all four, and only the three proxied ones reached
    // the backend.
    assert_eq!(gw.stop(), [const { Served::Responded }; 4]);
    assert_eq!(backend.stop(), [const { Served::Responded }; 3]);
}

/// A gateway can proxy to another gateway, and each hop serves only what it
/// routes locally.
#[test]
fn multi_hop() {
    let backend = TestServer::doubler();
    let inner = TestServer::gateway(Gateway::to(backend.addr, Duration::from_secs(5)));
    let outer = TestServer::gateway(Gateway::to(inner.addr, Duration::from_secs(5)));
    let mut client = client(&outer);

    assert_eq!(client.double(&21).unwrap().body, 42);
    assert_eq!(client.add_one(&1).unwrap().body, 2);

    // `add_one` stays at the outer gateway; `double` crosses both hops.
    assert_eq!(outer.stop(), [const { Served::Responded }; 2]);
    assert_eq!(inner.stop(), [Served::Responded]);
    assert_eq!(backend.stop(), [Served::Responded]);
}

/// A link that never answers times out as `SERVER_PROXY_LINK_FAILED`, and the
/// gateway keeps serving afterwards.
#[test]
fn link_timeout() {
    let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
    let gw = TestServer::gateway(Gateway::to(
        silent.local_addr().unwrap(),
        Duration::from_millis(10),
    ));
    let mut client = client(&gw);

    assert!(matches!(
        client.double(&1),
        Err(ClientIoError::Client(ClientError::Server(
            WireError::SERVER_PROXY_LINK_FAILED
        )))
    ));
    assert_eq!(client.add_one(&1).unwrap().body, 2);
    assert_eq!(
        gw.stop(),
        [
            Served::Rejected(ServerError::Proxy(ProxyError::LinkIo)),
            Served::Responded
        ]
    );
}

/// An error reply from the other server reaches the client unchanged, and the
/// gateway counts it as answered, not rejected.
#[test]
fn backend_errors_pass_through() {
    let backend = TestServer::doubler();
    let gw = TestServer::gateway(Gateway::to(backend.addr, Duration::from_secs(5)));
    let mut client = client(&gw);

    let resp = temperance::io::client::Backend::send_then_receive_raw(
        &mut client,
        <far::methods::double as temperance::interface::Method>::KEY,
        &[0x80],
    );
    assert!(matches!(
        resp,
        Err(ClientIoError::Client(ClientError::Server(
            WireError::SERVER_BAD_BODY
        )))
    ));
    // The gateway relayed the error; the backend is the one that rejected the
    // body.
    assert_eq!(gw.stop(), [Served::Responded]);
    assert!(matches!(
        backend.stop()[..],
        [Served::Rejected(ServerError::RequestBodyDeserialize(_))]
    ));
}

/// A late reply on the link, after the gateway timed out, never reaches another
/// client with the same sequence number and method.
#[test]
fn late_reply_on_link() {
    let backend = TestServer::slow_first(Duration::from_millis(250));
    let gw = TestServer::gateway(Gateway::to(backend.addr, Duration::from_millis(50)));
    let mut a = client(&gw);
    let mut b = client(&gw);

    assert!(matches!(
        a.double(&1),
        Err(ClientIoError::Client(ClientError::Server(
            WireError::SERVER_PROXY_LINK_FAILED
        )))
    ));
    // Let the late reply to A's request arrive on the link.
    std::thread::sleep(Duration::from_millis(400));

    // B's first request has the same sequence number and method as A's first,
    // so only the link's own sequence numbers tell the late reply apart.
    assert_eq!(b.double(&5).unwrap().body, 10);
    for n in [10, 11, 12] {
        assert_eq!(a.double(&n).unwrap().body, n * 2);
    }
}
