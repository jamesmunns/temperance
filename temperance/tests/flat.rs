//! Tests for flattening interfaces, and decoding them again

use std::collections::BTreeMap;

use postcard_schema::{
    Schema,
    max_len::{MaxLenStr, MaxLenString},
    schema::OwnedDataModelType,
};
use serde::{Deserialize, Serialize};

use temperance::{
    compose_interfaces,
    flat::{DecodeError, FLAT_VERSION, OwnedFlatInterface, OwnedInterfaceInfo, OwnedMethodInfo},
    flat_interface, interface,
    interface::InterfaceInfo,
    wire::WireVersion,
};

#[derive(Serialize, Deserialize, Schema)]
pub struct Unit;

#[derive(Serialize, Deserialize, Schema)]
pub struct Newtype(pub i16);

#[derive(Serialize, Deserialize, Schema)]
pub struct TupleStruct(pub u8, pub Option<char>);

#[derive(Serialize, Deserialize, Schema)]
pub struct Fields {
    pub a: u64,
    pub b: [u8; 3],
    pub c: (bool, f32),
}

#[derive(Serialize, Deserialize, Schema)]
pub enum Everything {
    Unit,
    Newtype(Fields),
    Tuple(i32, Newtype),
    Struct { x: TupleStruct, y: Unit },
}

interface! {
    mod iface_one {
        fn nothing(()) -> ();
        fn every(Everything) -> Option<Everything>;
        fn strs(MaxLenStr<'rqst, 8>) -> MaxLenString<16>;
        fn unbounded(Vec<u128>) -> BTreeMap<String, Vec<u8>>;
        fn same_again(Everything) -> Fields;
    }
}

interface! {
    mod iface_two {
        fn wide(i128) -> (u16, i64, f64);
    }
}

compose_interfaces! {
    mod: composite,
    interfaces: [crate::iface_one, crate::iface_two]
}

flat_interface! {
    static ONE = iface_one;
}

flat_interface! {
    #[used]
    pub static COMPOSITE = composite;
}

flat_interface! {
    static ONE_BYTES: [u8; _] = bytes(iface_one);
}

flat_interface! {
    pub static COMPOSITE_BYTES: [u8; _] = bytes(composite);
}

/// What we expect decoding a flat interface to produce
fn expected(name: &str, info: &InterfaceInfo) -> OwnedInterfaceInfo {
    OwnedInterfaceInfo {
        name: name.to_string(),
        wire_version: WireVersion::CURRENT,
        max_request_size: info.max_request_size,
        max_response_size: info.max_response_size,
        methods: info
            .methods
            .iter()
            .map(|m| OwnedMethodInfo {
                name: m.name.to_string(),
                key: m.key,
                rqst_schema: OwnedDataModelType::from(m.rqst_schema),
                resp_schema: OwnedDataModelType::from(m.resp_schema),
            })
            .collect(),
    }
}

fn from_bytes(bytes: &[u8]) -> OwnedFlatInterface {
    postcard::from_bytes(bytes).unwrap()
}

#[test]
fn round_trip() {
    assert_eq!(
        ONE.decode().unwrap(),
        expected("iface_one", &iface_one::info::INTERFACE_INFO),
    );
    assert_eq!(
        COMPOSITE.decode().unwrap(),
        expected("composite", &composite::info::INTERFACE_INFO),
    );
}

#[test]
fn keys_match() {
    let decoded = COMPOSITE.decode().unwrap();
    assert_eq!(decoded.methods.len(), 6);
    for (d, m) in decoded
        .methods
        .iter()
        .zip(composite::info::ALL_METHOD_INFOS)
    {
        assert_eq!(d.key, m.key);
    }
    assert_eq!(
        decoded.methods[1].key,
        <iface_one::methods::every as temperance::interface::Method>::KEY
    );
}

#[test]
fn layout() {
    assert_eq!(ONE.version, FLAT_VERSION);
    assert_eq!(ONE.wire_version, WireVersion::CURRENT);
    assert_eq!(ONE.methods.len(), 5);
    assert_eq!(COMPOSITE.methods.len(), 6);

    assert_eq!(ONE.name_str(ONE.name), Some("iface_one"));
    assert_eq!(ONE.name_str(ONE.methods[2].name), Some("iface_one/strs"));

    // `nothing` takes and returns `()`, which is the same node
    let nothing = ONE.methods[0];
    assert_eq!(nothing.rqst, nothing.resp);

    // `every` and `same_again` take the same `Everything` node
    let every = ONE.methods[1];
    let again = ONE.methods[4];
    assert_eq!(every.rqst, again.rqst);
    assert_ne!(every.resp, again.resp);

    // Every method's types are roots of the table
    for m in ONE.methods {
        assert!(ONE.table.roots.contains(&m.rqst));
        assert!(ONE.table.roots.contains(&m.resp));
    }
}

#[test]
fn bytes_match_serialization() {
    let mut buf = [0u8; 4096];
    let used = postcard::to_slice(&ONE, &mut buf).unwrap();
    assert_eq!(used, ONE_BYTES);
    assert_eq!(ONE.encoded_len(), ONE_BYTES.len());

    let used = postcard::to_slice(&COMPOSITE, &mut buf).unwrap();
    assert_eq!(used, COMPOSITE_BYTES);
}

#[test]
fn decode_bytes() {
    let one = from_bytes(&ONE_BYTES);
    assert_eq!(
        one.decode().unwrap(),
        expected("iface_one", &iface_one::info::INTERFACE_INFO),
    );
    let composite = from_bytes(&COMPOSITE_BYTES);
    assert_eq!(
        composite.decode().unwrap(),
        expected("composite", &composite::info::INTERFACE_INFO),
    );
    // The owned form serializes back to the same bytes
    let mut buf = [0u8; 4096];
    assert_eq!(
        postcard::to_slice(&composite, &mut buf).unwrap(),
        COMPOSITE_BYTES
    );
}

#[test]
fn schema_of_owned_matches() {
    use postcard_schema::schema::{Data, DataModelType};
    // The derived schema is a struct of the five encoded fields
    let DataModelType::Struct {
        data: Data::Struct(fields),
        ..
    } = <OwnedFlatInterface as Schema>::SCHEMA
    else {
        panic!("not a struct");
    };
    assert_eq!(fields.len(), 5);
}

#[test]
fn bad_input() {
    let good = from_bytes(&ONE_BYTES);
    let nodes = good.table.nodes().len() as u32;

    let mut bad = good.clone();
    bad.version += 1;
    assert_eq!(
        bad.decode(),
        Err(DecodeError::UnsupportedVersion(FLAT_VERSION + 1))
    );

    let mut bad = good.clone();
    bad.wire_version = 99;
    assert_eq!(bad.decode(), Err(DecodeError::UnsupportedWireVersion(99)));

    // A method pointing past the end of the nodes
    let mut bad = good.clone();
    bad.methods[0].rqst = nodes;
    assert_eq!(bad.decode(), Err(DecodeError::BadNode(nodes)));

    // A method pointing at a node that isn't a root, such as a field type
    let mut bad = good.clone();
    let non_root = (0..nodes)
        .find(|n| !good.table.roots().contains(n))
        .unwrap();
    bad.methods[1].resp = non_root;
    assert_eq!(bad.decode(), Err(DecodeError::NotARoot(non_root)));

    // Corrupt bytes: an invalid table is rejected when deserializing
    let mut bytes = ONE_BYTES.to_vec();
    let last = bytes.len() - 1;
    bytes.truncate(last);
    assert!(postcard::from_bytes::<OwnedFlatInterface>(&bytes).is_err());
}

#[test]
fn limits() {
    use postcard_schema::table::TableLimits;
    let mut limits = TableLimits::default();
    limits.max_nodes = 3;
    assert!(matches!(
        ONE.decode_with_limits(&limits),
        Err(DecodeError::Table(_))
    ));
}
