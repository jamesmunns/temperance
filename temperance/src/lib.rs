// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! # `temperance`
//!
//! > RPC, in moderation.
//!
//! * Strongly typed (and Rust focused)
//!     * Uses `postcard-schema` for deriving payload schemas.
//!     * Messages are tagged with an eight-byte hash of the method name,
//!       request schema, and response schema. Hash collisions are caught at
//!       compile time, and Cool Schemas Never Change.
//!     * Uses `serde` and `postcard` for serialization and
//!       deserialization.
//!     * `postcard-dyn` can be used for dynamic ser/de, and transcoding frames
//!       to/from JSON
//! * Strongly ordered
//!     * Client initiates request to Server, then Server replies to Client.
//!     * No concurrent in-flight requests.
//!     * No multi-part requests or responses.
//!     * Currently only blocking client/servers supported.
//!     * At least an async (Tokio) client Coming Soon™️.
//! * Flexible transport and storage
//!     * Can be used with or without a heap, both for frame buffering as well
//!       as request/response data payloads.
//!     * Can work over any transport, clients and servers both have `Io` traits
//!       for custom plumbing.
//!     * [`temperance-udp`](https://docs.rs/temperance-udp) provides blocking
//!       clients
//!       and servers over `std` UDP sockets.
//!     * For bounded types, maximum message sizes can be calculated, and
//!       necessary buffer sizes are generated as `const`s.
//! * Support for flexible data payloads:
//!     * Variable length messages supported.
//!     * `&[u8]` or `&str`s can be borrowed from the incoming frame (for
//!       requests), or borrowed from the server for the outgoing frame (for
//!       responses).
//!     * Support for "type punning" on either side of the connection, e.g. the
//!       server can send a `&str` and the client can receive an owned `String`.
//! * Doesn't concern itself with reliable delivery (and doesn't attempt to add
//!   reliability, That's On You).
//!
//! ## Lightning Tour
//!
//! We call "a set of remotely callable methods" an "interface". You define
//! an interface using the [`interface!`] macro. You usually do this in a shared
//! `example-api` crate.
//!
//! ```rust
//! use temperance::interface;
//!
//! interface! {
//!     /// This module named "example" contains everything you need for both
//!     /// the client and server.
//!     mod example {
//!         /// We support doc comments and `#[cfg]`s on methods. Methods are
//!         /// written using a mostly-rust-like syntax.
//!         fn echo(u32) -> u32;
//!     }
//! }
//! ```
//!
//! In order to implement the server for this interface, you need to implement
//! the `example::Server` trait's methods. You can use rust-analyzer's
//! "Implement missing methods" action to do this quickly.
//!
//! ```rust
//! # use temperance::interface;
//! #
//! # interface! {
//! #     /// This module named "example" contains everything you need for both
//! #     /// the client and server.
//! #     mod example {
//! #         /// We support doc comments and `#[cfg]`s on methods. Methods are
//! #         /// written using a mostly-rust-like syntax.
//! #         fn echo(u32) -> u32;
//! #     }
//! # }
//! use temperance::{Request, Served};
//! // From the `example-api` crate above
//! use example::Server;
//!
//! // Not shown: impl Backend for WireBackend { .. }
//! struct WireBackend {
//!     // ...
//! #   a: WireStorage,
//! #   b: WireIo,
//! }
//!
//! // Server-specific type that contains necessary trait
//! struct ServerImpl {
//!     // ...
//! }
//! # impl ServerImpl { pub fn new() -> Self { Self {} }}
//!
//! // Implementation of `example` defined by `interface!` above
//! impl example::Server for ServerImpl {
//!     fn echo(&mut self, req: Request<u32>) -> u32 {
//!         // `req` contains both the header of the request as well as the
//!         // body, what we defined in the interface! macro. We just copy the
//!         // data back out.
//!         *req.body
//!     }
//! }
//!
//! # struct WireIo;
//! # struct WireStorage;
//! # use temperance::io::server::{ServerIoError, ReceivedFrame};
//! # impl temperance::io::server::Io for WireIo {
//! #     type Error = ();
//! #     type Meta = ();
//! #     fn recv_one_frame_raw(&mut self, _: &mut [u8])
//! #         -> Result<Option<ReceivedFrame<()>>, ServerIoError<()>>
//! #     {
//! #         Err(temperance::io::server::ServerIoError::Io(()))
//! #     }
//! #     fn send_one_frame_raw(&mut self, _: (), _: &[u8])
//! #         -> Result<(), ServerIoError<()>> { todo!() }
//! # }
//! # impl temperance::io::Storage for WireStorage {
//! #     fn buffers(&mut self) -> temperance::io::StorageView<'_> {
//! #         temperance::io::StorageView { rqst_buf: &mut [], resp_buf: &mut [] }
//! #     }
//! # }
//! # impl temperance::io::server::Backend for WireBackend {
//! #     type Io = WireIo;
//! #     type Storage = WireStorage;
//! #     fn parts(&mut self) -> (&mut WireStorage, &mut WireIo) {
//! #         let Self { a, b } = self;
//! #         (a, b)
//! #     }
//! # }
//! #
//! # impl WireBackend {
//! #     fn new() -> Self { Self { a: WireStorage, b: WireIo }}
//! # }
//! #
//! fn main() {
//!     let mut wire = WireBackend::new();
//!     let mut server = ServerImpl::new();
//!
//!     // Serve one request, typically done in a loop
//!     match server.serve_one(&mut wire) {
//!         // Nothing was ready to be served
//!         Ok(Served::Idle) => {}
//!         // We got a request, and sent a response
//!         Ok(Served::Responded) => {}
//!         // We got a request we couldn't serve, and sent the client an
//!         // error instead. You may want to log this or drop the client.
//!         Ok(Served::Rejected(e)) => println!("Rejected: {e:?}"),
//!         // `Served` may gain more outcomes in the future
//!         Ok(_) => {}
//!         // We failed to receive a request or send a reply
//!         Err(e) => println!("Err: {e:?}"),
//!     }
//! }
//!
//! ```
//!
//! As a client, you'll get an extension trait called `Client` that lets you
//! call the methods you defined.
//!
//! ```rust,no_run
//! # use temperance::interface;
//! #
//! # interface! {
//! #     /// This module named "example" contains everything you need for both
//! #     /// the client and server.
//! #     mod example {
//! #         /// We support doc comments and `#[cfg]`s on methods. Methods are
//! #         /// written using a mostly-rust-like syntax.
//! #         fn echo(u32) -> u32;
//! #     }
//! # }
//! #
//! # struct WireIo;
//! # struct WireStorage;
//! # impl temperance::io::client::Io for WireIo {
//! #     type Error = ();
//! #     fn send_then_receive_raw_frames(&mut self, _: &[u8], _: &mut [u8], _: Option<usize>)
//! #         -> Result<usize, ()> { todo!() }
//! #     fn receive_raw_frame(&mut self, _: &mut [u8], _: Option<usize>)
//! #         -> Result<Option<usize>, ()> { todo!() }
//! # }
//! # impl temperance::io::Storage for WireStorage {
//! #     fn buffers(&mut self) -> temperance::io::StorageView<'_> { todo!() }
//! # }
//! # impl temperance::io::client::Backend for WireBackend {
//! #     type Io = WireIo;
//! #     type Policy = temperance::io::client::StandardPolicy;
//! #     type Storage = WireStorage;
//! #     fn next_sequence_number(&mut self) -> u16 { todo!() }
//! #     fn parts(&mut self) -> (&mut WireStorage, &mut WireIo) { todo!() }
//! # }
//! // Not shown: impl Backend for WireBackend { .. }
//! struct WireBackend;
//!
//! use temperance::io::client::ClientIoError;
//! use temperance::Response;
//!
//! // Pull in the extension trait to get access to the methods for any type
//! // that impls `Backend`
//! use example::Client;
//!
//! fn main() {
//!     let mut backend = WireBackend;
//!     let res: Result<Response<u32>, ClientIoError<_>> = backend.echo(&123);
//!     # drop(res);
//! }
//!
//! ```
//!
//! ## Naming Guide
//!
//! For the sake of consistency, we use the following naming scheme for types
//! and lifetimes. Prefer the 4-letter abbreviations to keep pieces aligned in
//! multi-line code.
//!
//! * "Request"
//!      * A message sent by a client, and received by a server
//!      * `request`, `rqst`, or `'rqst`
//! * "Response"
//!      * A message sent by a server, and received by a client
//!      * `response`, `resp`, or `'resp`
//! * "Header"
//!      * Included in every request and response, same type in all items
//!      * `header` or `hedr`
//! * "Body"
//!      * The type-specific payload. Used for both the serialized form as well
//!        as the rust-type form.
//!      * Always `body`. May have the lifetime `'rqst` or `'resp`.

#![cfg_attr(not(feature = "std"), no_std)]
#![warn(missing_docs)]

mod macro_support;
mod macros;

pub mod flat;
pub mod interface;
pub mod io;
pub mod wire;

/// Error from serializing a value into a fixed-size buffer
pub type SerError = postcard::SerializerError<postcard::BufferFull, core::convert::Infallible>;

/// Error from deserializing a value from a byte slice
pub type DeError = postcard::DeserializerError<postcard::UnexpectedEnd, core::convert::Infallible>;

pub use io::client::{ClientError, ClientIoError};
pub use io::proxy::{ProxyError, ProxyLink};
pub use io::server::{Served, ServerError, ServerIoError};

/// Not covered by semver, re-exported items for external macros
#[doc(hidden)]
pub mod __private {
    pub use postcard_schema::Schema;
    pub use postcard_schema::key::Key;
    pub use postcard_schema::schema::DataModelType;
    pub use serde::{Deserialize, Serialize};

    pub use crate::macro_support::*;
}

/// Borrowed view of a request
///
/// Contains a reference to a request header, body, and optionally metadata.
///
/// ## Metadata
///
/// `M` is what the server gets to know about where the request came from, such
/// as the client's address. It's `()` for servers that don't use this. See
/// [`FromMeta`](io::server::FromMeta) for more details and implementation.
///
/// In most cases, you don't actually WANT to expose metadata to server impls,
/// as this ends up coupling the server impl to a single transport. In some
/// cases, this is desirable, for example if you want to filter certain methods
/// to certain callers.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Request<'rqst, T, M = ()> {
    /// The request's header
    pub hedr: &'rqst wire::Header,
    /// The deserialized request body
    pub body: &'rqst T,
    /// The request's metadata
    pub meta: &'rqst M,
}

/// Borrowed view of a request
///
/// Like `Request`, but the body has not been deserialized.
///
/// It is always made from a whole frame, so its header is the one at the start
/// of the frame's bytes. The frame is borrowed mutably so that a server can
/// rewrite it in place, such as when forwarding it to another server.
#[derive(Debug)]
pub struct RequestRaw<'rqst, M = ()> {
    hedr: wire::Header,
    frame: &'rqst mut [u8],
    meta: M,
}

impl<'rqst> RequestRaw<'rqst> {
    /// Reads the header at the start of `frame`, as
    /// [`Header::read_from`](wire::Header::read_from) does
    pub fn from_frame(frame: &'rqst mut [u8]) -> Result<Self, wire::HeaderError> {
        Self::with_meta(frame, ())
    }
}

impl<'rqst, M> RequestRaw<'rqst, M> {
    /// Like [`from_frame`](RequestRaw::from_frame), for a server that uses the
    /// metadata `meta`
    pub fn with_meta(frame: &'rqst mut [u8], meta: M) -> Result<Self, wire::HeaderError> {
        let (hedr, _body) = wire::Header::read_from(frame)?;
        Ok(Self { hedr, frame, meta })
    }

    /// The request's metadata
    pub fn meta(&self) -> &M {
        &self.meta
    }

    /// The request's header
    pub fn hedr(&self) -> &wire::Header {
        &self.hedr
    }

    /// The request's body, after the header
    pub fn body(&self) -> &[u8] {
        // `from_frame` checked the length but the optimizer can't see that.
        // This avoids a panic path where it's inlined.
        self.frame.get(wire::HEADER_LEN..).unwrap_or_default()
    }

    /// The entire request frame, including the header and body
    pub(crate) fn frame(&self) -> &[u8] {
        self.frame
    }

    /// Writes `seqno` into the frame's header, leaving [`hedr`](Self::hedr)
    /// as-is.
    pub(crate) fn write_frame_seqno(&mut self, seqno: u16) {
        wire::Header::write_seqno(self.frame, seqno);
    }
}

/// Owned view of a response
#[derive(Debug)]
pub struct Response<U> {
    /// The response's header
    pub hedr: wire::Header,
    /// The deserialized response body
    pub body: U,
}
