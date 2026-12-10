//! Tests for a server response that only serializes, received by a client
//! as an owned type

mod common;

use common::{Client, Reply, serve_frame};
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};
use temperance::{Request, autobuffer, interface};

/// The firmware side, which responds with a borrow of its own state
mod firmware {
    use super::*;

    /// Only serializes: serde can't deserialize into a borrowed array
    #[derive(Serialize, Schema)]
    pub struct Readings<'a> {
        pub items: &'a [u32; 4],
    }

    interface! {
        mod sensors {
            fn readings(u8) -> Readings<'resp>;
        }
    }
}

/// The host side, which receives the readings as an owned array
///
/// The interface module has the same name as the firmware's, so its
/// method keys are the same.
mod host {
    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize, Schema)]
    pub struct Readings {
        pub items: [u32; 4],
    }

    interface! {
        mod sensors {
            fn readings(u8) -> Readings;
        }
    }
}

use host::sensors::Client as _;

autobuffer!(FirmwareBufs, firmware::sensors);
autobuffer!(HostBufs, host::sensors);

struct Sensors {
    items: [u32; 4],
}

impl firmware::sensors::Server for Sensors {
    fn readings<'rqst, 'resp>(&'resp mut self, rqst: Request<u8>) -> firmware::Readings<'resp> {
        for item in &mut self.items {
            *item += u32::from(*rqst.body);
        }
        firmware::Readings { items: &self.items }
    }
}

/// A host client served in memory by the firmware's `serve_one`
fn client() -> Client<HostBufs, impl FnMut(&[u8]) -> Reply> {
    let mut server = Sensors {
        items: [10, 20, 30, 40],
    };
    Client::new(HostBufs::new(), move |frame: &[u8]| {
        serve_frame(FirmwareBufs::new(), frame, |side| {
            <Sensors as firmware::sensors::Server>::serve_one(&mut server, side).unwrap()
        })
    })
}

/// The two sides' types have the same schema, so their keys are the same.
#[test]
fn keys_match() {
    assert_eq!(
        firmware::sensors::keys::ALL_KEYS,
        host::sensors::keys::ALL_KEYS
    );
}

/// A response that only serializes is served, and received by a client
/// as an owned type.
#[test]
fn serialize_only_response_is_served() {
    let mut client = client();
    let resp = client.readings(&1).unwrap();
    assert_eq!(
        resp.body,
        host::Readings {
            items: [11, 21, 31, 41]
        }
    );
}
