//! Flattened interface descriptions, built on schema tables
//!
//! [`InterfaceInfo`] and the `DataModelType`s it contains are a graph of
//! `&'static` references, so putting one in a `static` also puts everything it
//! refers to in `.rodata`, even if the `static` is in a non-loaded (debug only)
//! linker section.
//!
//! A [`FlatInterface`] has the same information with no references. Instead it
//! contains a de-duplicated list of the method names and a postcard-schema
//! [`SchemaTable`] holding the request and response types.
//!
//! Each method refers to its types by index into the table's nodes. Keys and
//! maximum sizes are not stored, as both can be derived from the schemas.
//!
//! Build one with [`flat_interface!`]. The same macro can also build the "flat
//! bytes": the postcard encoding of the [`FlatInterface`] as a byte array.
//!
//! With the `std` feature, [`OwnedFlatInterface`] is the deserializable form of
//! the flat bytes. [`OwnedFlatInterface::decode()`] turns it into an
//! [`OwnedInterfaceInfo`] and recomputes each method's key. A [`FlatInterface`]
//! can be decoded directly with [`FlatInterface::decode()`].
//!
//! [`SchemaTable`]: postcard_schema::table::SchemaTable
//! [`flat_interface!`]: crate::flat_interface

use postcard_schema::table::{SchemaTable, node::NameRef};
use serde::{Serialize, Serializer, ser::SerializeStruct};

use crate::interface::InterfaceInfo;
use crate::wire::WireVersion;

#[cfg(feature = "std")]
pub use decode::*;

/// Current [`FlatInterface`] layout version
///
/// Incremented whenever the layout of the flat types or their encoding changes.
pub const FLAT_VERSION: u32 = 2;

/// A method of a [`FlatInterface`]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlatMethod {
    /// The method's name, in [`FlatInterface::names`]
    pub name: NameRef,
    /// Index of the request type in `table.nodes`
    pub rqst: u32,
    /// Index of the response type in `table.nodes`
    pub resp: u32,
}

/// An interface with no references, which can be put in a `static`
///
/// The const parameters are the numbers of methods and name bytes. `T` is the
/// type of the table, a [`SchemaTable`]. Use [`flat_interface!`] rather than
/// writing the type out.
///
/// Reading or encoding one with an out of range name or table panics. This
/// can't happen for one built by this crate.
///
/// [`flat_interface!`]: crate::flat_interface
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlatInterface<const METHODS: usize, const NAMES: usize, T> {
    /// Always [`FLAT_VERSION`]
    pub version: u32,
    /// The [`WireVersion`], which says how keys are computed
    pub wire_version: WireVersion,
    /// The interface's name, in `names`
    pub name: NameRef,
    /// The methods, in interface order
    pub methods: [FlatMethod; METHODS],
    /// The UTF-8 bytes of the interface name and method names
    pub names: [u8; NAMES],
    /// Schema table of every request and response type
    pub table: T,
}

/// Copies `s` into `names` at `*pos`, advancing `pos`
const fn push_name(names: &mut [u8], pos: &mut usize, s: &str) -> NameRef {
    let bytes = s.as_bytes();
    let offset = *pos;
    let mut i = 0;
    while i < bytes.len() {
        names[offset + i] = bytes[i];
        i += 1;
    }
    *pos += bytes.len();
    assert!(*pos < u32::MAX as usize, "names too large");
    NameRef {
        offset: offset as u32,
        len: bytes.len() as u32,
    }
}

impl<
    const METHODS: usize,
    const NAMES: usize,
    const ROOTS: usize,
    const NODES: usize,
    const CHILDREN: usize,
    const VARIANTS: usize,
    const FIELDS: usize,
    const NAME_BYTES: usize,
> FlatInterface<METHODS, NAMES, SchemaTable<ROOTS, NODES, CHILDREN, VARIANTS, FIELDS, NAME_BYTES>>
{
    /// Builds an interface from its info and the table of its schemas
    ///
    /// `table` must be built from [`flat_schemas()`], which is `[req0, resp0,
    /// req1, resp1, ..]`. `inputs` holds the node index of each of those
    /// schemas. Fails at compile time in const context if the const parameters
    /// or the length of `inputs` don't match. Use [`flat_interface!`] rather
    /// than calling this directly.
    ///
    /// [`flat_schemas()`]: crate::__private::flat_schemas
    /// [`flat_interface!`]: crate::flat_interface
    #[doc(hidden)]
    pub const fn new(
        name: &str,
        info: &InterfaceInfo,
        table: &SchemaTable<ROOTS, NODES, CHILDREN, VARIANTS, FIELDS, NAME_BYTES>,
        inputs: &[u32],
    ) -> Self {
        assert!(info.methods.len() == METHODS, "wrong method count");
        assert!(inputs.len() == 2 * METHODS, "wrong input count");
        let mut names = [0; NAMES];
        let mut pos = 0;
        let iface = push_name(&mut names, &mut pos, name);
        let mut methods = [FlatMethod {
            name: iface,
            rqst: 0,
            resp: 0,
        }; METHODS];
        let mut i = 0;
        while i < METHODS {
            methods[i] = FlatMethod {
                name: push_name(&mut names, &mut pos, info.methods[i].name),
                rqst: inputs[2 * i],
                resp: inputs[2 * i + 1],
            };
            i += 1;
        }
        assert!(pos == NAMES, "wrong name byte count");
        Self {
            version: FLAT_VERSION,
            wire_version: WireVersion::CURRENT,
            name: iface,
            methods,
            names,
            table: *table,
        }
    }

    /// The text of `name`, or `None` if it's out of range or not UTF-8
    pub fn name_str(&self, name: NameRef) -> Option<&str> {
        name_str(&self.names, name)
    }

    /// The length of this interface's postcard encoding
    pub const fn encoded_len(&self) -> usize {
        let mut out = Out {
            buf: &mut [],
            pos: 0,
        };
        self.write_head(&mut out);
        out.pos + self.table.encoded_len()
    }

    /// This interface's postcard encoding, as an array
    ///
    /// This is the same as serializing the interface with postcard. Fails (at
    /// compile time, in const context) if `L` isn't
    /// [`FlatInterface::encoded_len()`]. Use [`flat_interface!`] rather than
    /// calling this directly.
    ///
    /// [`flat_interface!`]: crate::flat_interface
    pub const fn to_bytes<const L: usize>(&self) -> [u8; L] {
        let mut buf = [0; L];
        let mut out = Out {
            buf: &mut buf,
            pos: 0,
        };
        self.write_head(&mut out);
        let pos = out.pos;
        let (_, rest) = buf.split_at_mut(pos);
        match self.table.as_table_ref().encode_into(rest) {
            Some(n) if pos + n == L => buf,
            _ => panic!("wrong encoded length"),
        }
    }

    /// Writes everything but the table
    const fn write_head(&self, out: &mut Out<'_>) {
        out.varint(self.version as u64);
        out.byte(self.wire_version.to_u8());
        out.name(&self.names, self.name);
        out.varint(METHODS as u64);
        let mut i = 0;
        while i < METHODS {
            let m = &self.methods[i];
            out.name(&self.names, m.name);
            out.varint(m.rqst as u64);
            out.varint(m.resp as u64);
            i += 1;
        }
    }
}

fn name_str(names: &[u8], name: NameRef) -> Option<&str> {
    let end = (name.offset as usize).checked_add(name.len as usize)?;
    core::str::from_utf8(names.get(name.offset as usize..end)?).ok()
}

/// Writes bytes into `buf`, and keeps counting past its end
struct Out<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl Out<'_> {
    const fn byte(&mut self, b: u8) {
        if self.pos < self.buf.len() {
            self.buf[self.pos] = b;
        }
        self.pos += 1;
    }

    /// A `varint(u64)`, which is also how postcard writes `u32`s and lengths
    const fn varint(&mut self, n: u64) {
        let mut n = n;
        loop {
            let b = (n & 0x7F) as u8;
            n >>= 7;
            if n == 0 {
                self.byte(b);
                return;
            }
            self.byte(b | 0x80);
        }
    }

    /// A `str`: its length, then its bytes
    const fn name(&mut self, names: &[u8], name: NameRef) {
        let (_, rest) = names.split_at(name.offset as usize);
        let (bytes, _) = rest.split_at(name.len as usize);
        assert!(core::str::from_utf8(bytes).is_ok(), "name is not UTF-8");
        self.varint(bytes.len() as u64);
        let mut i = 0;
        while i < bytes.len() {
            self.byte(bytes[i]);
            i += 1;
        }
    }
}

impl<const METHODS: usize, const NAMES: usize, T: Serialize> Serialize
    for FlatInterface<METHODS, NAMES, T>
{
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error;
        let name = name_str(&self.names, self.name).ok_or_else(|| S::Error::custom("bad name"))?;
        let mut s = serializer.serialize_struct("FlatInterface", 5)?;
        s.serialize_field("version", &self.version)?;
        s.serialize_field("wire_version", &self.wire_version.to_u8())?;
        s.serialize_field("name", name)?;
        s.serialize_field(
            "methods",
            &Methods {
                names: &self.names,
                methods: &self.methods,
            },
        )?;
        s.serialize_field("table", &self.table)?;
        s.end()
    }
}

/// Serializes methods with their names in place
struct Methods<'a> {
    names: &'a [u8],
    methods: &'a [FlatMethod],
}

impl Serialize for Methods<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.methods.iter().map(|m| MethodSer {
            names: self.names,
            method: m,
        }))
    }
}

struct MethodSer<'a> {
    names: &'a [u8],
    method: &'a FlatMethod,
}

impl Serialize for MethodSer<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error;
        let name =
            name_str(self.names, self.method.name).ok_or_else(|| S::Error::custom("bad name"))?;
        let mut s = serializer.serialize_struct("FlatMethod", 3)?;
        s.serialize_field("name", name)?;
        s.serialize_field("rqst", &self.method.rqst)?;
        s.serialize_field("resp", &self.method.resp)?;
        s.end()
    }
}

#[cfg(feature = "std")]
mod decode {
    //! Decoding flat interfaces into owned schemas

    use postcard_schema::{
        Key, Schema,
        key::OwnedItem,
        schema::OwnedDataModelType,
        table::{OwnedSchemaTable, RawOwnedSchemaTable, TableError, TableLimits},
    };
    use serde::{Deserialize, Serialize};

    use super::*;
    use crate::wire::WireError;

    /// Errors when decoding a flat interface
    #[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
    #[non_exhaustive]
    pub enum DecodeError {
        /// The [`FLAT_VERSION`] is not supported
        #[error("unsupported flat interface version {0}")]
        UnsupportedVersion(u32),
        /// The wire version is not one we can compute keys for
        #[error("unsupported wire version {0}")]
        UnsupportedWireVersion(u8),
        /// A method's type index is past the end of the table's nodes
        #[error("node index {0} is out of range")]
        BadNode(u32),
        /// A method's type index is a node that isn't one of the table's roots
        #[error("node {0} is not a root")]
        NotARoot(u32),
        /// A name was out of range, or not UTF-8
        #[error("bad name {0:?}")]
        BadName(NameRef),
        /// The table is not valid, or exceeds the limits
        #[error("bad schema table: {0}")]
        Table(#[from] TableError),
    }

    /// An owned version of [`MethodInfo`](crate::interface::MethodInfo)
    #[derive(Debug, Clone, PartialEq)]
    pub struct OwnedMethodInfo {
        /// The method's name
        pub name: String,
        /// The method's key, recomputed from its name and schemas
        pub key: Key,
        /// The schema of the request body
        pub rqst_schema: OwnedDataModelType,
        /// The schema of the response body
        pub resp_schema: OwnedDataModelType,
    }

    /// An owned version of [`InterfaceInfo`], plus the interface name
    #[derive(Debug, Clone, PartialEq)]
    pub struct OwnedInterfaceInfo {
        /// The interface's name
        pub name: String,
        /// The [`WireVersion`] that the method keys are for
        pub wire_version: WireVersion,
        /// The largest request body, or `None` if one is unbounded
        pub max_request_size: Option<usize>,
        /// The largest response body or `None` if any are unbounded. It is at
        /// least the size of a [`WireError`].
        pub max_response_size: Option<usize>,
        /// The methods, in interface order
        pub methods: Vec<OwnedMethodInfo>,
    }

    /// A method of an [`OwnedFlatInterface`]
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Schema)]
    pub struct OwnedFlatMethod {
        /// The method's name
        pub name: String,
        /// Index of the request type in `table.nodes()`
        pub rqst: u32,
        /// Index of the response type in `table.nodes()`
        pub resp: u32,
    }

    /// An owned [`FlatInterface`], such as one received as flat bytes
    ///
    /// This has the same encoding as [`FlatInterface`], so flat bytes can be
    /// read with `postcard::from_bytes`. That validates the table but not the
    /// versions or the indices. [`OwnedFlatInterface::decode()`] checks those.
    ///
    /// ```rust
    /// use temperance::flat::OwnedFlatInterface;
    /// use temperance::{flat_interface, interface};
    ///
    /// interface! {
    ///     mod example {
    ///         fn echo(u32) -> u32;
    ///     }
    /// }
    ///
    /// flat_interface! {
    ///     static EXAMPLE_BYTES: [u8; _] = bytes(example);
    /// }
    ///
    /// // Flat bytes are usually read out of the debug info of an elf.
    /// let flat: OwnedFlatInterface = postcard::from_bytes(&EXAMPLE_BYTES).unwrap();
    /// let info = flat.decode().unwrap();
    /// assert_eq!(info.name, "example");
    /// assert_eq!(info.methods[0].name, "example/echo");
    /// ```
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Schema)]
    pub struct OwnedFlatInterface {
        /// Should be [`FLAT_VERSION`]
        pub version: u32,
        /// Should be a [`WIRE_VERSION`](crate::wire::WIRE_VERSION) we know how to compute keys for
        pub wire_version: u8,
        /// The interface's name
        pub name: String,
        /// The methods, in interface order
        pub methods: Vec<OwnedFlatMethod>,
        /// Every request and response type
        pub table: OwnedSchemaTable,
    }

    impl<
        const METHODS: usize,
        const NAMES: usize,
        const ROOTS: usize,
        const NODES: usize,
        const CHILDREN: usize,
        const VARIANTS: usize,
        const FIELDS: usize,
        const NAME_BYTES: usize,
    >
        TryFrom<
            &FlatInterface<
                METHODS,
                NAMES,
                SchemaTable<ROOTS, NODES, CHILDREN, VARIANTS, FIELDS, NAME_BYTES>,
            >,
        > for OwnedFlatInterface
    {
        type Error = DecodeError;

        fn try_from(
            f: &FlatInterface<
                METHODS,
                NAMES,
                SchemaTable<ROOTS, NODES, CHILDREN, VARIANTS, FIELDS, NAME_BYTES>,
            >,
        ) -> Result<Self, DecodeError> {
            let name = |n| {
                f.name_str(n)
                    .map(String::from)
                    .ok_or(DecodeError::BadName(n))
            };
            let methods = f
                .methods
                .iter()
                .map(|m| {
                    Ok(OwnedFlatMethod {
                        name: name(m.name)?,
                        rqst: m.rqst,
                        resp: m.resp,
                    })
                })
                .collect::<Result<_, DecodeError>>()?;
            Ok(Self {
                version: f.version,
                wire_version: f.wire_version.to_u8(),
                name: name(f.name)?,
                methods,
                table: RawOwnedSchemaTable::from(f.table.as_table_ref()).validate()?,
            })
        }
    }

    impl<
        const METHODS: usize,
        const NAMES: usize,
        const ROOTS: usize,
        const NODES: usize,
        const CHILDREN: usize,
        const VARIANTS: usize,
        const FIELDS: usize,
        const NAME_BYTES: usize,
    >
        FlatInterface<
            METHODS,
            NAMES,
            SchemaTable<ROOTS, NODES, CHILDREN, VARIANTS, FIELDS, NAME_BYTES>,
        >
    {
        /// Decodes this interface, with the default [`TableLimits`]
        ///
        /// Panics if the table is out of bounds, which can't happen for one
        /// built by this crate.
        pub fn decode(&self) -> Result<OwnedInterfaceInfo, DecodeError> {
            self.decode_with_limits(&TableLimits::default())
        }

        /// Decodes this interface, bounding the decoded schemas with `limits`
        pub fn decode_with_limits(
            &self,
            limits: &TableLimits,
        ) -> Result<OwnedInterfaceInfo, DecodeError> {
            OwnedFlatInterface::try_from(self)?.decode_with_limits(limits)
        }
    }

    impl OwnedFlatInterface {
        /// Checks and decodes this interface, with the default [`TableLimits`]
        pub fn decode(&self) -> Result<OwnedInterfaceInfo, DecodeError> {
            self.decode_with_limits(&TableLimits::default())
        }

        /// Checks and decodes this interface, bounding the decoded schemas with
        /// `limits`
        ///
        /// Every method's types must be roots of the table. Keys are recomputed
        /// from the names and schemas.
        pub fn decode_with_limits(
            &self,
            limits: &TableLimits,
        ) -> Result<OwnedInterfaceInfo, DecodeError> {
            if self.version != FLAT_VERSION {
                return Err(DecodeError::UnsupportedVersion(self.version));
            }
            let wire_version = WireVersion::from_u8(self.wire_version)
                .filter(|&v| v == WireVersion::CURRENT)
                .ok_or(DecodeError::UnsupportedWireVersion(self.wire_version))?;

            let types = self.table.decode_with_limits(limits)?;
            // Each root's position, by node index
            let mut by_node = vec![None; self.table.nodes().len()];
            for (pos, &node) in self.table.roots().iter().enumerate() {
                by_node[node as usize] = Some(pos);
            }
            let ty = |node: u32| -> Result<&OwnedDataModelType, DecodeError> {
                let slot = by_node
                    .get(node as usize)
                    .ok_or(DecodeError::BadNode(node))?;
                slot.map(|pos| &types[pos])
                    .ok_or(DecodeError::NotARoot(node))
            };

            let mut methods = Vec::with_capacity(self.methods.len());
            for m in &self.methods {
                let rqst = ty(m.rqst)?;
                let resp = ty(m.resp)?;
                let key = Key::new_owned(
                    &crate::interface::KEY_OPTIONS,
                    &[
                        OwnedItem::String(&m.name),
                        OwnedItem::Schema(rqst),
                        OwnedItem::Schema(resp),
                    ],
                );
                methods.push(OwnedMethodInfo {
                    name: m.name.clone(),
                    key,
                    rqst_schema: rqst.clone(),
                    resp_schema: resp.clone(),
                });
            }

            Ok(OwnedInterfaceInfo {
                name: self.name.clone(),
                wire_version,
                max_request_size: max_body(methods.iter().map(|m| &m.rqst_schema), 0),
                // A response may be a `WireError` instead.
                max_response_size: max_body(
                    methods.iter().map(|m| &m.resp_schema),
                    WireError::SCHEMA.max_size().unwrap_or(0),
                ),
                methods,
            })
        }
    }

    /// The largest body as calculated by `INTERFACE_INFO`: at least `at_least`
    /// and `None` if any type is unbounded
    fn max_body<'a>(
        tys: impl Iterator<Item = &'a OwnedDataModelType>,
        at_least: usize,
    ) -> Option<usize> {
        let mut max = at_least;
        for t in tys {
            max = max.max(t.max_size()?);
        }
        Some(max)
    }
}
