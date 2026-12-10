use postcard_schema::max_len::MaxLenString;
use proxy_api::{KV_PORT, MATH_PORT, kv, math};
use temperance::{Request, Served, ServerIoError, autobuffer};
use temperance_udp::UdpServer;

autobuffer!(MathBufs, proxy_api::math);
autobuffer!(KvBufs, proxy_api::kv);

struct MathImpl;

impl math::Server for MathImpl {
    fn add(&mut self, rqst: Request<(u32, u32)>) -> u32 {
        println!("math/add: {:?}", rqst.body);
        rqst.body.0.wrapping_add(rqst.body.1)
    }

    fn mul(&mut self, rqst: Request<(u32, u32)>) -> u32 {
        println!("math/mul: {:?}", rqst.body);
        rqst.body.0.wrapping_mul(rqst.body.1)
    }
}

struct KvImpl {
    name: Option<MaxLenString<32>>,
}

impl kv::Server for KvImpl {
    fn set_name(&mut self, rqst: Request<MaxLenString<32>>) {
        println!("kv/set_name: {}", rqst.body);
        self.name = Some(rqst.body.clone());
    }

    fn get_name(&mut self, _rqst: Request<()>) -> Option<MaxLenString<32>> {
        println!("kv/get_name");
        self.name.clone()
    }
}

fn report(res: Result<Served, ServerIoError<std::io::Error>>) {
    match res {
        Ok(Served::Rejected(e)) => println!("Rejected: {e:?}"),
        Ok(_) => {}
        Err(e) => println!("Err: {e:?}"),
    }
}

fn main() -> std::io::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("math") => {
            let mut wire = UdpServer::bind(("127.0.0.1", MATH_PORT), MathBufs::new())?;
            println!("Serving `math` on {}", wire.socket().local_addr()?);
            loop {
                report(<MathImpl as math::Server>::serve_one(
                    &mut MathImpl,
                    &mut wire,
                ));
            }
        }
        Some("kv") => {
            let mut wire = UdpServer::bind(("127.0.0.1", KV_PORT), KvBufs::new())?;
            println!("Serving `kv` on {}", wire.socket().local_addr()?);
            let mut server = KvImpl { name: None };
            loop {
                report(<KvImpl as kv::Server>::serve_one(&mut server, &mut wire));
            }
        }
        _ => {
            eprintln!("usage: proxy-backend <math|kv>");
            std::process::exit(1);
        }
    }
}
