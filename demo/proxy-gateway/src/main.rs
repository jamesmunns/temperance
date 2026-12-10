use std::{net::UdpSocket, time::Duration};

use postcard_schema::max_len::MaxLenString;
use proxy_api::{GATEWAY_PORT, KV_PORT, MATH_PORT, hello};
use temperance::{ProxyLink, Request, Served, autobuffer, route_interfaces};
use temperance_udp::{UdpServer, client::ConnectedUdpSocket};

struct Gateway {
    math_link: ProxyLink<ConnectedUdpSocket>,
    kv_link: ProxyLink<ConnectedUdpSocket>,
}

route_interfaces! {
    mod: gateway,
    server: Gateway,
    routes: [
        proxy_api::hello => local,
        proxy_api::math => proxy(math_link),
        proxy_api::kv => proxy(kv_link),
    ]
}

autobuffer!(GatewayBufs, gateway);

impl hello::Server for Gateway {
    fn whoami(&mut self, _rqst: Request<()>) -> MaxLenString<32> {
        println!("hello/whoami (local)");
        "proxy-gateway".try_into().unwrap()
    }
}

fn link(port: u16) -> std::io::Result<ProxyLink<ConnectedUdpSocket>> {
    let socket = UdpSocket::bind("127.0.0.1:0")?;
    socket.connect(("127.0.0.1", port))?;
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;
    Ok(ProxyLink::new(ConnectedUdpSocket::new(socket)))
}

fn main() -> std::io::Result<()> {
    let mut wire = UdpServer::bind(("127.0.0.1", GATEWAY_PORT), GatewayBufs::new())?;
    let mut gw = Gateway {
        math_link: link(MATH_PORT)?,
        kv_link: link(KV_PORT)?,
    };
    println!("Gateway on {}", wire.socket().local_addr()?);
    println!("  - RQST: {}", wire.storage().rqst_buf.len());
    println!("  - RESP: {}", wire.storage().resp_buf.len());

    loop {
        match <Gateway as gateway::Server>::serve_one(&mut gw, &mut wire) {
            Ok(Served::Rejected(e)) => println!("Rejected: {e:?}"),
            Ok(_) => {}
            Err(e) => println!("Err: {e:?}"),
        }
    }
}
