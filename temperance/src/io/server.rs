//! Items relevant for server and server operations

use core::{fmt::Debug, net::SocketAddr, ops::ControlFlow};

use crate::{
    RequestRaw,
    io::{Storage, StorageView, proxy::ProxyError},
    wire::{HEADER_LEN, Header, HeaderError, Operation, WireError, WireVersion},
};

/// A frame received by the [`Io`] implementation, at the start of the buffer
/// given to [`Io::recv_one_frame_raw`]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReceivedFrame<T> {
    /// [`Io`] instance specific metadata, if any.
    pub meta: T,
    /// The length of the frame (header and body)
    pub len: usize,
}

/// Server Errors
#[derive(Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ServerError {
    /// The request header could not be read for a reason other than its version
    #[error("received a frame, but failed to deserialize a header from the frame")]
    RequestHeaderDeserialize(#[source] HeaderError),
    /// The frame received is not a request
    #[error("received a request with an unexpected operation field")]
    RequestWrongOperation,
    /// The request's wire version is not [`WireVersion::CURRENT`]
    #[error("received a request with an unexpected version field")]
    RequestVersionMismatch,
    /// No method of the server has the request's key
    #[error(
        "received a request for a `Method`'s `Key` that this server is not capable of handling"
    )]
    UnknownMethod,
    /// The request body could not be deserialized as the method's request type
    #[error(
        "received a frame and deserialized the header, but failed to deserialize the request body"
    )]
    RequestBodyDeserialize(#[source] crate::DeError),
    /// Extra bytes followed the deserialized request body
    #[error("deserialized the request body, but the frame contained extra bytes after it")]
    RequestBodyTrailingBytes,
    /// The response header didn't fit in the response buffer
    #[error("failed to serialize the header of a response")]
    ResponseHeaderSerialize(#[source] HeaderError),
    /// The response body could not be serialized into the response buffer
    #[error("failed to serialize a response after processing a request")]
    ResponseSerialize(#[source] crate::SerError),
    /// The [`Io`] reported a request frame longer than the request buffer
    #[error("the `Io` reported a request frame longer than the request buffer")]
    RequestOutsideBuffer,
    /// A `proxy` route of [`route_interfaces!`](crate::route_interfaces) failed
    /// to forward the request
    #[error("failed to forward a request to another server")]
    Proxy(#[source] ProxyError),
}

/// Error with the server
#[derive(Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ServerIoError<E> {
    /// The server could not produce a response or even an error response to
    /// send
    #[error("the server failed to produce a frame to send")]
    Server(#[from] ServerError),
    /// The [`Io`] failed
    #[error("an error with the underlying `Io` implementation")]
    Io(#[source] E),
}

/// The `Io` abstraction for a server
///
/// This interface is responsible for receiving a request frame from the
/// client, and sending a response frame.
///
/// For example, an `Io` over a bound UDP socket. The [`Io::Meta`] is the
/// client's address, so the response goes back to the client that sent the
/// request. [`temperance-udp`](https://docs.rs/temperance-udp) provides this one
/// ready-made.
///
/// ```rust
/// use std::net::{SocketAddr, UdpSocket};
/// use temperance::ServerIoError;
/// use temperance::io::server::{Io, ReceivedFrame};
///
/// struct Udp(UdpSocket);
///
/// impl Io for Udp {
///     type Meta = SocketAddr;
///     type Error = std::io::Error;
///
///     fn recv_one_frame_raw(
///         &mut self,
///         incoming: &mut [u8],
///     ) -> Result<Option<ReceivedFrame<SocketAddr>>, ServerIoError<Self::Error>> {
///         let (len, peer) = self.0.recv_from(incoming).map_err(ServerIoError::Io)?;
///         Ok(Some(ReceivedFrame { meta: peer, len }))
///     }
///
///     fn send_one_frame_raw(
///         &mut self,
///         meta: SocketAddr,
///         frame: &[u8],
///     ) -> Result<(), ServerIoError<Self::Error>> {
///         self.0.send_to(frame, meta).map_err(ServerIoError::Io)?;
///         Ok(())
///     }
/// }
/// ```
pub trait Io {
    /// Metadata, like the peer address for UDP
    type Meta;

    /// The I/O specific error type
    type Error: Debug;

    /// Receives a single raw frame, containing a serialized header and body
    ///
    /// The frame must be written to the start of `incoming`, and its length
    /// returned.
    fn recv_one_frame_raw(
        &mut self,
        incoming: &mut [u8],
    ) -> Result<Option<ReceivedFrame<Self::Meta>>, ServerIoError<Self::Error>>;

    /// Transmits a single raw frame, containing a serialized header and body
    ///
    /// The frame is transmitted with a copy of the [`Io::Meta`] that was
    /// obtained from the previous call to [`Io::recv_one_frame_raw`],
    /// unmodified.
    fn send_one_frame_raw(
        &mut self,
        meta: Self::Meta,
        frame: &[u8],
    ) -> Result<(), ServerIoError<Self::Error>>;
}

// TODO: "Backend" isn't a very meaningful name. Come up with a name that better
// gets across that this contains room for ser/de as well as the I/O portion of
// the work.
/// The [`Storage`] and [`Io`] a server needs to serve requests
///
/// For example, a server with buffers from [`autobuffer!`](crate::autobuffer)
/// and the UDP [`Io`] shown there, serving requests in a loop:
///
/// ```rust,no_run
/// use temperance::io::server::Backend;
/// use temperance::{Request, Served, autobuffer, interface};
/// # use std::net::SocketAddr;
/// # use temperance::ServerIoError;
/// # use temperance::io::server::{Io, ReceivedFrame};
/// # struct Udp(std::net::UdpSocket);
/// # impl Io for Udp {
/// #     type Meta = SocketAddr;
/// #     type Error = std::io::Error;
/// #     fn recv_one_frame_raw(&mut self, i: &mut [u8])
/// #         -> Result<Option<ReceivedFrame<SocketAddr>>, ServerIoError<std::io::Error>> {
/// #         let (len, meta) = self.0.recv_from(i).map_err(ServerIoError::Io)?;
/// #         Ok(Some(ReceivedFrame { meta, len }))
/// #     }
/// #     fn send_one_frame_raw(&mut self, meta: SocketAddr, f: &[u8])
/// #         -> Result<(), ServerIoError<std::io::Error>> {
/// #         self.0.send_to(f, meta).map(drop).map_err(ServerIoError::Io)
/// #     }
/// # }
///
/// interface! {
///     mod example {
///         fn echo(u32) -> u32;
///     }
/// }
///
/// autobuffer!(ExampleBufs, example);
///
/// struct MyBackend {
///     bufs: ExampleBufs,
///     io: Udp,
/// }
///
/// impl Backend for MyBackend {
///     type Storage = ExampleBufs;
///     type Io = Udp;
///
///     fn parts(&mut self) -> (&mut ExampleBufs, &mut Udp) {
///         (&mut self.bufs, &mut self.io)
///     }
/// }
///
/// struct EchoServer;
///
/// impl example::Server for EchoServer {
///     fn echo(&mut self, rqst: Request<u32>) -> u32 {
///         *rqst.body
///     }
/// }
///
/// fn main() -> std::io::Result<()> {
///     use example::Server as _;
///     let mut backend = MyBackend {
///         bufs: ExampleBufs::new(),
///         io: Udp(std::net::UdpSocket::bind("127.0.0.1:5500")?),
///     };
///     loop {
///         match EchoServer.serve_one(&mut backend) {
///             Ok(Served::Rejected(e)) => println!("rejected: {e}"),
///             Ok(_) => {}
///             Err(e) => println!("error: {e:?}"),
///         }
///     }
/// }
/// ```
pub trait Backend {
    /// The [`Storage`] implementation used by this [`Backend`]
    type Storage: Storage;
    /// The [`Io`] implementation used by this [`Backend`]
    type Io: Io;
    /// Returns the [`Storage`] and [`Io`] components of this backend
    fn parts(&mut self) -> (&mut Self::Storage, &mut Self::Io);
}

/// The outcome of a `Server::try_dispatch_one` call
///
/// You don't usually need to touch this. Prefer `dispatch_one`, which returns a
/// `Result`.
///
/// * `Break`: the request was for one of the server's methods. Contains the
///   serialized response frame, or the error that occurred while handling it.
/// * `Continue`: the request was not for any of the server's methods. Contains
///   the untouched output buffer, so the request can be offered elsewhere.
pub type Dispatched<'out> = ControlFlow<Result<&'out [u8], ServerError>, &'out mut [u8]>;

/// What a call to `serve_one` did
///
/// Returned by [`serve_one_with_dispatcher`], and by the `Server::serve_one`
/// methods generated by [`interface!`](crate::interface!) and
/// [`compose_interfaces!`](crate::compose_interfaces).
#[derive(Debug, PartialEq)]
#[must_use = "a `Rejected` request may indicate a misbehaving client"]
#[non_exhaustive]
pub enum Served {
    /// The [`Io`] had no request ready, nothing was sent.
    Idle,
    /// A request was dispatched and its response was sent. This is the typical
    /// expected outcome.
    Responded,
    /// A frame was received, but it could not be served. The client was sent
    /// a [`WireError`] corresponding to the contained [`ServerError`].
    Rejected(ServerError),
}

/// Transmits an error response to the client the request came from
///
/// Whether we have a sequence number depends on whether the incoming header
/// could be decoded and at what stage the error occurred.
///
/// The error response will have the `ErrorResponse` method type and the
/// `WireError::KEY`. The sequence number is `seqno`, or `0` if it isn't
/// known.
///
/// The body of the response will be of type `WireError`, and serialized
/// into the `resp_buf`.
fn send_error<I: Io + ?Sized>(
    io: &mut I,
    meta: I::Meta,
    seqno: Option<u16>,
    err: WireError,
    resp_buf: &mut [u8],
) -> Result<(), ServerIoError<I::Error>> {
    let hedr = Header {
        version: WireVersion::CURRENT,
        op: Operation::ErrorResponse,
        seqno: seqno.unwrap_or(0),
        key: WireError::KEY,
    };

    let remain = hedr
        .write_to(resp_buf)
        .map_err(ServerError::ResponseHeaderSerialize)?;
    let body_len = postcard::to_slice(&err, remain)
        .map_err(ServerError::ResponseSerialize)?
        .len();
    io.send_one_frame_raw(meta, &resp_buf[..HEADER_LEN + body_len])
}

/// Metadata that a server can get from the [`Io::Meta`] `T`
///
/// A server that implements `Server<M>` can be used with any [`Io`] where `M`
/// implements `FromMeta<Io::Meta>`. Every `Io` can be used with `()`, which is
/// the default for servers that don't need to know where a request came from.
#[diagnostic::on_unimplemented(
    message = "a server can't get `{Self}` as request metadata from this transport",
    label = "this transport's metadata is `{T}`",
    note = "servers that implement `Server` instead of `Server<{Self}>` work with any transport"
)]
pub trait FromMeta<T> {
    /// Makes this from the `Io`'s metadata
    fn from_meta(meta: &T) -> Self;
}

impl<T> FromMeta<T> for () {
    #[inline]
    fn from_meta(_: &T) -> Self {}
}

impl FromMeta<SocketAddr> for SocketAddr {
    #[inline]
    fn from_meta(meta: &SocketAddr) -> Self {
        *meta
    }
}

/// Receives and serves (at most) one request with the given dispatcher function
///
/// On success, the returned [`Served`] reports whether nothing, an error or a
/// normal response was sent.
///
/// Returns `Err` when the `Io` fails or no response could be produced at all.
pub fn serve_one_with_dispatcher<B: Backend, M: FromMeta<<B::Io as Io>::Meta>>(
    backend: &mut B,
    dispatcher: impl for<'a> FnOnce(
        &mut RequestRaw<'_, M>,
        &'a mut [u8],
    ) -> Result<&'a [u8], ServerError>,
) -> Result<Served, ServerIoError<<B::Io as Io>::Error>> {
    let (storage, io) = backend.parts();
    let StorageView { rqst_buf, resp_buf } = storage.buffers();

    // If we got a fatal wire error, return it with ?
    // If we got no error but no packet, nothing to do
    let Some(ReceivedFrame { meta, len }) = io.recv_one_frame_raw(rqst_buf)? else {
        return Ok(Served::Idle);
    };

    let Some(raw) = rqst_buf.get_mut(..len) else {
        let err = ServerError::RequestOutsideBuffer;
        send_error(io, meta, None, (&err).into(), resp_buf)?;
        return Ok(Served::Rejected(err));
    };

    let mut rqst_raw = match RequestRaw::with_meta(raw, M::from_meta(&meta)) {
        Ok(r) => r,
        Err(e) => {
            let err = match e {
                HeaderError::UnsupportedVersion(_) => ServerError::RequestVersionMismatch,
                e => ServerError::RequestHeaderDeserialize(e),
            };
            send_error(io, meta, None, (&err).into(), resp_buf)?;
            return Ok(Served::Rejected(err));
        }
    };

    let hedr = *rqst_raw.hedr();
    let res = if hedr.op != Operation::Request {
        Err(ServerError::RequestWrongOperation)
    } else {
        dispatcher(&mut rqst_raw, resp_buf)
    };

    match res {
        Ok(outgoing) => {
            io.send_one_frame_raw(meta, outgoing)?;
            Ok(Served::Responded)
        }
        Err(err) => {
            send_error(io, meta, Some(hedr.seqno), (&err).into(), resp_buf)?;
            Ok(Served::Rejected(err))
        }
    }
}
