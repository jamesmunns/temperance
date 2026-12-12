//! Interface and Interface Methods

use postcard_schema::{Item, Key, Options, Schema, schema::DataModelType};

/// The key options for [`Method::KEY`] and [`WireError::KEY`]
///
/// `max_len` is on, so changing the bound of a bounded type changes the key.
///
/// [`WireError::KEY`]: crate::wire::WireError::KEY
pub const KEY_OPTIONS: Options = Options::DEFAULT.with_max_len(true);

/// A trait containing the metadata of a given method of an interface
///
/// The request and response types only need a [`Schema`]. A server
/// deserializes requests and serializes responses, and a client does the
/// opposite. Each side requires its own direction, so a server can respond
/// with a type that only serializes, such as a borrowed slice.
pub trait Method {
    /// The request body type, which may borrow for `'rqst`
    type Request<'rqst>: Schema;
    /// The response body type, which may borrow for `'resp`
    type Response<'resp>: Schema;

    /// The method's name, as `interface/method`
    const NAME: &'static str;

    /// The key used for this method by
    /// [`WireVersion::V2`](crate::wire::WireVersion::V2) servers: a hash of
    /// [`NAME`](Self::NAME) and the request and response schemas
    const KEY: Key = Key::new(
        &KEY_OPTIONS,
        &[
            Item::String(Self::NAME),
            Item::Schema(<Self::Request<'static> as Schema>::SCHEMA),
            Item::Schema(<Self::Response<'static> as Schema>::SCHEMA),
        ],
    );

    /// The key used for this method by [`WireVersion::V1`] servers
    ///
    /// Computed like postcard-schema-ng 0.4's `hash_max_size` method key: the
    /// path, request and response schemas, with `max_len` on. As an associated
    /// const it's only evaluated where it's used.
    ///
    /// [`WireVersion::V1`]: crate::wire::WireVersion::V1
    #[cfg(feature = "legacy-keys")]
    const KEY_V1: Key = postcard_schema::legacy::key_v2::Flavor::PostcardSchemaNgV0_4.key(
        // Not `KEY_OPTIONS`. V1 servers use the options of postcard-schema-ng
        // 0.4's `hash_max_size`, so these must not change when `KEY_OPTIONS`
        // does.
        &Options::DEFAULT.with_max_len(true),
        &[
            Item::String(Self::NAME),
            Item::Schema(<Self::Request<'static> as Schema>::SCHEMA),
            Item::Schema(<Self::Response<'static> as Schema>::SCHEMA),
        ],
    );

    /// The [`MethodInfo`] of this method
    const INFO: MethodInfo = MethodInfo {
        name: Self::NAME,
        key: Self::KEY,
        rqst_schema: <Self::Request<'static> as Schema>::SCHEMA,
        resp_schema: <Self::Response<'static> as Schema>::SCHEMA,
    };
}

/// A struct containing metadata for a given method of an interface
#[derive(Debug, Clone, Copy)]
pub struct MethodInfo {
    /// The method's [`Method::NAME`]
    pub name: &'static str,
    /// The method's [`Method::KEY`]
    pub key: Key,
    /// The schema of the request body
    pub rqst_schema: &'static DataModelType,
    /// The schema of the response body
    pub resp_schema: &'static DataModelType,
}

/// A struct containing metadata for a given interface
#[derive(Debug, Clone, Copy)]
pub struct InterfaceInfo {
    /// The largest request body, or `None` if one is unbounded
    pub max_request_size: Option<usize>,
    /// The largest response body or `None` if one is unbounded. The server may
    /// reply with a [`WireError`](crate::wire::WireError) instead, so this is
    /// at least its size.
    pub max_response_size: Option<usize>,
    /// The interface's methods
    pub methods: &'static [MethodInfo],
}
