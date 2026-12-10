use std::time::Duration;

use proxy_api::GATEWAY_PORT;
use temperance::autobuffer;
use temperance_udp::UdpClient;

use proxy_api::hello::Client as _;
use proxy_api::kv::Client as _;
use proxy_api::math::Client as _;

autobuffer!(ApiBufs, proxy_api::all);

fn main() {
    let addr = ([127, 0, 0, 1], GATEWAY_PORT).into();
    let mut client = UdpClient::connect(addr, ApiBufs::new()).expect("couldn't connect");
    client
        .set_timeout(Some(Duration::from_secs(1)))
        .expect("couldn't set timeout");

    println!("hello/whoami: {:?}", client.whoami(&()).map(|r| r.body));
    println!("math/add:     {:?}", client.add(&(2, 3)).map(|r| r.body));
    println!("math/mul:     {:?}", client.mul(&(6, 7)).map(|r| r.body));
    println!("kv/get_name:  {:?}", client.get_name(&()).map(|r| r.body));
    let name = "via the gateway".try_into().unwrap();
    println!("kv/set_name:  {:?}", client.set_name(&name).map(|r| r.body));
    println!("kv/get_name:  {:?}", client.get_name(&()).map(|r| r.body));
}
