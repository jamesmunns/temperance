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

// Checks the sum above
const _: () = assert!(matches!(<Fancy as Schema>::SCHEMA.max_size(), Some(46)));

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
