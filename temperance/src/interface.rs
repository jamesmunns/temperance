//! Interface and Interface Methods

use postcard_schema::{Item, Key, Options, Schema, schema::DataModelType};
use serde::{Deserialize, Serialize};

/// A trait containing the metadata of a given method of an method
pub trait Method {
    type Request<'rqst>: Schema + Serialize + Deserialize<'rqst>;
    type Response<'resp>: Schema + Serialize + Deserialize<'resp>;

    const NAME: &'static str;

    // `max_len` is on, so changing the bound of a bounded type changes the key.
    const KEY: Key = Key::new(
        &Options::DEFAULT.with_max_len(true),
        &[
            Item::String(Self::NAME),
            Item::Schema(<Self::Request<'static> as Schema>::SCHEMA),
            Item::Schema(<Self::Response<'static> as Schema>::SCHEMA),
        ],
    );

    const INFO: MethodInfo = MethodInfo {
        name: Self::NAME,
        key: Self::KEY,
        req_schema: <Self::Request<'static> as Schema>::SCHEMA,
        resp_schema: <Self::Response<'static> as Schema>::SCHEMA,
    };
}

/// A struct containing metadata for a given method of an interface
#[derive(Debug, Clone, Copy)]
pub struct MethodInfo {
    pub name: &'static str,
    pub key: Key,
    pub req_schema: &'static DataModelType,
    pub resp_schema: &'static DataModelType,
}

/// A struct containing metadata for a given interface
#[derive(Debug, Clone, Copy)]
pub struct InterfaceInfo {
    pub max_request_size: Option<usize>,
    pub max_response_size: Option<usize>,
    pub methods: &'static [MethodInfo],
}
