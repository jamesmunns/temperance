use postcard_schema::max_len::MaxLenString;
use temperance::{compose_interfaces, interface};

pub const GATEWAY_PORT: u16 = 5600;
pub const MATH_PORT: u16 = 5601;
pub const KV_PORT: u16 = 5602;

interface! {
    mod hello {
        fn whoami(()) -> MaxLenString<32>;
    }
}

interface! {
    mod math {
        fn add((u32, u32)) -> u32;
        fn mul((u32, u32)) -> u32;
    }
}

interface! {
    mod kv {
        fn set_name(MaxLenString<32>) -> ();
        fn get_name(()) -> Option<MaxLenString<32>>;
    }
}

// A client reaches all three interfaces via the gateway, so it sizes its
// buffers from this composite of all of them. The gateway's own routed
// interface is defined in the gateway crate.
compose_interfaces! {
    mod: all,
    interfaces: [
        crate::hello,
        crate::math,
        crate::kv,
    ]
}
