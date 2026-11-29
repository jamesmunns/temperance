#![cfg_attr(not(feature = "std"), no_std)]

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};
use temperance::{autobuffer, compose_interfaces, interface};

/////////////////////////////////////////////////////
// API types
/////////////////////////////////////////////////////

#[derive(Schema, Deserialize, Serialize)]
pub struct Fancy {
    a: u8,         // 1
    b: u16,        // 3
    c: u32,        // 5
    d: u64,        // 10
    e: (i8, i16),  // 4
    f: (i32, i64), // 15
    g: [bool; 8],  // 8
                   // ==
                   // 46 ✔️
}

use postcard_schema::max_len::MaxLenStr;
#[cfg(feature = "std")]
use postcard_schema::max_len::MaxLenString;

/////////////////////////////////////////////////////
// Interface definitions
/////////////////////////////////////////////////////

interface! {
    mod ops {
        fn mult_three(u32) -> u32;
    }
}

interface! {
    /// This is a basic interface
    ///
    /// It's good for stuff and things.
    mod basic {
        /// Beep
        fn mult_two(u32) -> u32;
        /// Boop
        #[cfg(feature = "std")]
        fn to_stringa(u32) -> MaxLenString<8>;
        /// Boop - when used on embedded
        #[cfg(not(feature = "std"))]
        fn to_stringa(u32) -> MaxLenStr<'resp, 8>;
        /// Bib
        #[cfg(feature = "std")]
        fn to_stringb(MaxLenString<8>) -> u32;
        /// Bib - when used on embedded
        #[cfg(not(feature = "std"))]
        fn to_stringb(MaxLenStr<'rqst, 8>) -> u32;
        /// Bim - when used on a desktop
        #[cfg(feature = "std")]
        fn billy(MaxLenString<8>) -> MaxLenString<8>;
        /// Bim - when used on embedded
        #[cfg(not(feature = "std"))]
        fn billy(MaxLenStr<'rqst, 8>) -> MaxLenStr<'resp, 8>;
        /// Bap
        #[cfg(feature = "std")]
        fn to_stringd(MaxLenString<8>) -> MaxLenString<8>;
        /// Bap - when used on embedded
        #[cfg(not(feature = "std"))]
        fn to_stringd(MaxLenStr<'rqst, 8>) -> MaxLenStr<'resp, 8>;
        /// Swoop
        fn is_good(Fancy) -> bool;
        /// Scoop
        fn fancy_boi(Fancy) -> u32;
    }
}

interface! {
    mod two {
        fn one_more_thing(u32) -> bool;
    }
}

compose_interfaces! {
     mod: composite,
     interfaces: [
         crate::basic,
         crate::two,
         crate::ops,
     ]
}

// interface without auto-sizable buffers
#[cfg(feature = "std")]
interface! {
    mod unsizable {
        fn s2s(String) -> String;
    }
}

pub struct ServerImpl;
use temperance::Request;

#[cfg(feature = "std")]
impl basic::Server for ServerImpl {
    fn mult_two(&mut self, rqst: Request<u32>) -> u32 {
        rqst.body * 2
    }

    fn to_stringa(&mut self, rqst: Request<u32>) -> MaxLenString<8> {
        rqst.body.to_string().try_into().unwrap()
    }

    fn to_stringb(&mut self, rqst: Request<MaxLenString<8>>) -> u32 {
        rqst.body.len() as u32
    }

    fn to_stringd(&mut self, rqst: Request<MaxLenString<8>>) -> MaxLenString<8> {
        rqst.body.clone()
    }

    fn billy(&mut self, rqst: Request<MaxLenString<8>>) -> MaxLenString<8> {
        if rqst.body.len() > 5 {
            MaxLenString::<8>::try_from(":(").unwrap()
        } else {
            MaxLenString::<8>::try_from(":)").unwrap()
        }
    }

    fn is_good(&mut self, rqst: Request<Fancy>) -> bool {
        let mut good = true;
        for g in rqst.body.g {
            good &= g;
        }
        good
    }

    fn fancy_boi(&mut self, rqst: Request<Fancy>) -> u32 {
        rqst.body.c * 5
    }
}

impl ops::Server for ServerImpl {
    fn mult_three(&mut self, _req: temperance::Request<u32>) -> u32 {
        todo!()
    }
}

impl two::Server for ServerImpl {
    fn one_more_thing(&mut self, rqst: Request<u32>) -> bool {
        rqst.body.is_multiple_of(2)
    }
}

interface! {
    mod borrow {
        fn fancy_boi2(Fancy) -> MaxLenStr<'resp, 8>;
        fn fancy_boi4(MaxLenStr<'rqst, 8>) -> Fancy;
        fn bypass(MaxLenStr<'rqst, 8>) -> MaxLenStr<'resp, 8>;
    }
}

autobuffer!(BorrowBuf, borrow);

// TODO: I think the syntax for proxying could work by overriding
// `Server::dispatch_one`, something like:
//
// impl borrow::Server for ServerImpl {
//     proxy! {
//         fn fancy_boi2 -> self.packrat;
//         fn fancy_boi4 -> self.packrat;
//         fn bypass -> self.packrat;
//     }
// }

#[cfg(test)]
mod test {
    use std::ops::Deref;

    use temperance::{
        RequestRaw, ServerError, autobuffer,
        io::client::{Backend, Io},
        wire::{Header, Operation},
    };

    use crate::basic::Client;

    use super::*;

    // Automatically sized buffers for the composite interface
    autobuffer!(CompBuffers, crate::composite);

    struct ServerAsClient {
        #[allow(clippy::type_complexity)]
        inner:
            Box<dyn for<'a> FnMut(RequestRaw<'_>, &'a mut [u8]) -> Result<&'a [u8], ServerError>>,
    }
    impl Io for ServerAsClient {
        type Error = ServerError;
        fn send_then_receive_raw_frames<'a>(
            &mut self,
            outgoing: &[u8],
            incoming: &'a mut [u8],
        ) -> Result<&'a [u8], Self::Error> {
            println!("=> {:?}", outgoing);
            let (hedr, body) = Header::read_from(outgoing).unwrap();
            println!("-> {:?}", hedr.key);
            let raw = RequestRaw { hedr: &hedr, body };
            (self.inner)(raw, incoming)
        }
    }

    struct TestClient {
        buf: CompBuffers,
        intfc: ServerAsClient,
        seq: u16,
    }

    impl TestClient {
        /// Silly fake client that implements its "interface" by taking ownership
        /// of the server and shoving the incoming requests into it, then spitting
        /// the responses back out
        #[allow(clippy::type_complexity)]
        pub fn new(
            hdlr: Box<
                dyn for<'a> FnMut(RequestRaw<'_>, &'a mut [u8]) -> Result<&'a [u8], ServerError>,
            >,
        ) -> Self {
            TestClient {
                buf: CompBuffers::new(),
                intfc: ServerAsClient { inner: hdlr },
                seq: 0,
            }
        }
    }

    impl Backend for TestClient {
        type Storage = CompBuffers;
        type Io = ServerAsClient;

        fn next_sequence_number(&mut self) -> u16 {
            let now = self.seq;
            self.seq = self.seq.wrapping_add(1);
            now
        }

        fn parts(&mut self) -> (&mut Self::Storage, &mut Self::Io) {
            let Self { buf, intfc, seq: _ } = self;
            (buf, intfc)
        }
    }

    #[test]
    pub fn exercise_manual() {
        let mut x = ServerImpl;
        let mut cli = TestClient::new(Box::new(move |raw, out| {
            // TODO: if the server errors here, we should reserialize the error
            // and put that back into `out`
            Ok(<ServerImpl as composite::Server>::dispatch_one(&mut x, raw, out).unwrap())
        }));

        let res = cli
            .send_then_receive_typed_frames::<basic::methods::mult_two>(&200)
            .unwrap();

        assert_eq!(res.body, 400u32);
    }

    #[test]
    pub fn exercise() {
        // Make a Server...
        let mut x = ServerImpl;

        // ...then make a client with a Backend that wraps the whole server and
        // just shuttles responses into and out of it (instead of transiting over
        // a wire).
        let mut cli = TestClient::new(Box::new(move |raw, out| {
            Ok(<ServerImpl as composite::Server>::dispatch_one(&mut x, raw, out).unwrap())
        }));

        let res = cli.mult_two(&200).unwrap();
        assert_eq!(res.hedr.op, Operation::Response);
        assert_eq!(res.hedr.seqno, 0);
        assert_eq!(res.body, 400u32);

        let res = cli.to_stringa(&123).unwrap();
        assert_eq!(res.hedr.op, Operation::Response);
        assert_eq!(res.hedr.seqno, 1);
        assert_eq!(res.body.deref(), "123");
    }

    #[test]
    pub fn exercise_borrowed() {
        let mut x = ServerImpl;
        let mut cli = TestClient::new(Box::new(move |raw, out| {
            Ok(<ServerImpl as composite::Server>::dispatch_one(&mut x, raw, out).unwrap())
        }));

        let res = cli
            .send_then_receive_typed_frames::<basic::methods::billy>(
                &MaxLenString::<8>::try_from("boop").unwrap(),
            )
            .unwrap();

        assert_eq!(res.body.deref(), ":)");
    }

    #[test]
    pub fn composite_dispatch() {
        use temperance::{
            RequestRaw, ServerError,
            interface::Method,
            wire::{Header, WIRE_VERSION},
        };

        let mut x = ServerImpl;
        let mut out = [0u8; 32];
        let mut body = [0u8; 8];
        let body = postcard::to_slice(&4u32, &mut body).unwrap();

        // `two` is not the first composed interface, so `basic` has to pass
        // on the request (and the output buffer) first.
        let hedr = Header {
            version: WIRE_VERSION,
            op: Operation::Request,
            seqno: 7,
            key: two::methods::one_more_thing::KEY,
        };
        let raw = RequestRaw { hedr: &hedr, body };
        let resp = <ServerImpl as composite::Server>::dispatch_one(&mut x, raw, &mut out).unwrap();
        let (resp_hedr, resp_body) = Header::read_from(resp).unwrap();
        assert_eq!(resp_hedr.op, Operation::Response);
        assert_eq!(resp_hedr.seqno, 7);
        assert!(postcard::from_bytes::<bool>(resp_body).unwrap());

        // A key that none of the composed interfaces know
        let hedr = Header {
            key: unsizable::methods::s2s::KEY,
            ..hedr
        };
        let raw = RequestRaw { hedr: &hedr, body };
        assert_eq!(
            <ServerImpl as composite::Server>::dispatch_one(&mut x, raw, &mut out),
            Err(ServerError::UnknownMethod),
        );
    }

    #[test]
    pub fn sizes() {
        println!();
        for k in composite::keys::ALL_KEYS {
            println!("{k:?}");
        }

        const H: usize = temperance::wire::HEADER_LEN;
        const A: usize = composite::info::INTERFACE_INFO.max_request_size.unwrap();
        const B: usize = composite::info::INTERFACE_INFO.max_response_size.unwrap();

        // Fixed layout: version + op + seqno (u16) + key (8 bytes)
        assert_eq!(H, 12);
        assert_eq!(A, 46);
        assert_eq!(B, 9);
        // panic to print...
        // panic!();
    }

    #[test]
    pub fn info() {
        for info in composite::info::ALL_METHOD_INFOS {
            println!("{info:?}");
        }
    }
}
