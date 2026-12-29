//! Items for clients: the client [`Io`] and [`Backend`] traits and errors

use core::{convert::Infallible, fmt::Debug};

use postcard_schema::{Schema, key::Key};

use crate::{
    Response, SerError,
    interface::{Method, MethodInfo},
    io::{Storage, StorageView},
    wire::{HEADER_LEN, Header, HeaderError, Operation, WireError, WireVersion},
};

/// Error with the client
///
/// Either an `Io` error from the underlying I/O while exchanging frames, or a
/// `Client` error if the frames contained invalid or unexpected data.
#[derive(Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ClientIoError<E> {
    /// The exchanged frames contained invalid or unexpected data
    #[error("the frames exchanged were invalid or unexpected")]
    Client(#[from] ClientError),
    /// The [`Io`] failed
    #[error("the `Io` failed while exchanging frames")]
    Io(#[source] E),
}

/// Client Errors
#[derive(Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ClientError {
    /// The request header didn't fit in the request buffer
    #[error("failed to serialize the header of the request")]
    RequestHeaderSerialize(#[source] HeaderError),
    /// The request body could not be serialized into the request buffer
    #[error("failed to serialize the request")]
    RequestSerialize(#[source] crate::SerError),
    /// Received a response, but unable to deserialize a header from the
    /// (alleged) response.
    ///
    /// This includes a first byte that is not a known [`WireVersion`], as
    /// [`HeaderError::UnsupportedVersion`]. Nothing is claimed about the
    /// sender's version: the frame may just be garbage.
    #[error("received a response, but failed to deserialize its header")]
    ResponseHeaderDeserialize(#[source] HeaderError),
    /// The response body could not be deserialized as the expected type
    #[error("deserialized the response header, but failed to deserialize the response body")]
    ResponseBodyDeserialize(#[source] crate::DeError),
    /// The response body was deserialized, but extra bytes followed it
    #[error("deserialized the response body, but the frame contained extra bytes after it")]
    ResponseBodyTrailingBytes,
    /// The response has a well-formed header of a known [`WireVersion`] other
    /// than the request's, but is not a version mismatch reply (see
    /// [`ClientError::ServerVersionMismatch`]).
    ///
    /// Without the `legacy-keys` feature a client only speaks
    /// [`WireVersion::CURRENT`], so any reply in another version is this error.
    #[error("the response used wire version {0:?}, but is not a version mismatch reply")]
    ResponseUnexpectedVersion(WireVersion),
    /// The frame received is neither a response nor an error response
    #[error("the response has an unexpected `Operation`")]
    ResponseBadOperation,
    /// The frame received has a different sequence number than the request,
    /// and the reply to the request was not received after it
    #[error("the response has an unexpected sequence number")]
    ResponseBadSeqno,
    /// The response's key is not the request's key or, for an error response,
    /// not the error key of its wire version
    #[error("the response has an unexpected `Key`")]
    ResponseKeyMismatch,
    /// The server replied with an error response
    #[error("the server could not serve the request, and replied with {0}")]
    Server(WireError),
    /// The server rejected the request's [`WireVersion`], and replied with the
    /// contained version.
    ///
    /// Only returned for a confirmed version mismatch reply: an error response
    /// with our sequence number (or `0`), the error key of that version, and
    /// exactly a [`WireError::SERVER_VERSION_MISMATCH`] body.
    ///
    /// Only returned with the `legacy-keys` feature, as only then can the
    /// client speak another version.
    #[error("the server does not speak the request's wire version, and replied with {0:?}")]
    ServerVersionMismatch(WireVersion),
    /// The client can't make a key for the selected [`WireVersion`], e.g.
    /// [`WireVersion::V1`] without the `legacy-keys` feature.
    #[error("the client has no key for wire version {0:?}")]
    NoKeyForVersion(WireVersion),
    /// The response could not be found in the [`Storage`]'s response
    /// buffer: the [`Io`] reported a frame longer than the buffer, or
    /// [`Storage::buffers`] returned a shorter buffer when the response was read
    /// back.
    #[error("the response was not in the storage's response buffer")]
    ResponseOutsideBuffer,
}

/// Which [`WireVersion`] a client sends requests with
///
/// See [`Backend::version_select`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum VersionSelect {
    /// Always use this version
    Fixed(WireVersion),
    /// The server's version isn't known yet. The next request is sent with
    /// [`WireVersion::CURRENT`]. If the server replies that it speaks a
    /// different version that the client has keys for, the request is sent
    /// again with that version. The client only has keys for
    /// [`WireVersion::V1`] with the `legacy-keys` feature. The `VersionSelect`
    /// is then replaced with [`VersionSelect::Fixed`] once a response shows
    /// which version the server speaks.
    ///
    /// Only a confirmed version mismatch reply triggers this.
    ///
    /// Without the `legacy-keys` feature the client has no other keys. `Auto`
    /// then sends all requests with [`WireVersion::CURRENT`] like
    /// `Fixed(WireVersion::CURRENT)` does.
    ///
    /// Sending the request again is safe, as servers reject a request with the
    /// wrong version before dispatching it.
    Auto,
}

/// The `Io` abstraction for a client
///
/// This interface is responsible for sending a request frame to the
/// destination, and receiving a response frame.
///
/// For example, an `Io` over a UDP socket that is connected to the server.
/// [`temperance-udp`](https://docs.rs/temperance-udp) provides this one
/// ready-made.
///
/// ```rust
/// use std::net::UdpSocket;
/// use temperance::io::client::Io;
///
/// struct Udp(UdpSocket);
///
/// impl Io for Udp {
///     type Error = std::io::Error;
///
///     fn send_then_receive_raw_frames(
///         &mut self,
///         outgoing: &[u8],
///         incoming: &mut [u8],
///         _max_resp_frame: Option<usize>,
///     ) -> Result<usize, Self::Error> {
///         self.0.send(outgoing)?;
///         self.0.recv(incoming)
///     }
///
///     // A late reply can still arrive on a UDP socket, so this receives the
///     // next frame instead of returning `Ok(None)`.
///     fn receive_raw_frame(
///         &mut self,
///         incoming: &mut [u8],
///         _max_resp_frame: Option<usize>,
///     ) -> Result<Option<usize>, Self::Error> {
///         self.0.recv(incoming).map(Some)
///     }
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a client transport",
    label = "this has to implement `temperance::io::client::Io`",
    note = "an `Io` sends and receives raw frames, for a client or a `ProxyLink` to use",
    note = "a client is not an `Io`, so give a `ProxyLink` the client's transport instead"
)]
pub trait Io {
    /// The I/O specific error type
    type Error: Debug;

    /// Sends a raw frame, then receives a raw frame
    ///
    /// This uses the provided buffers: `outgoing` to be sent to the
    /// destination, and `incoming` for the received frame.
    ///
    /// `outgoing` contains a fully serialized header and body of the request.
    ///
    /// The received frame (header and body) must be written to the start of
    /// `incoming`. Its length is returned on success.
    ///
    /// `max_resp_frame` is the largest response frame the request can get, or
    /// `None` if unbounded. This can be used to cap the buffer provided to
    /// receive a response.
    fn send_then_receive_raw_frames(
        &mut self,
        outgoing: &[u8],
        incoming: &mut [u8],
        max_resp_frame: Option<usize>,
    ) -> Result<usize, Self::Error>;

    /// Receives another frame, after the one received by
    /// [`send_then_receive_raw_frames`](Io::send_then_receive_raw_frames)
    /// turned out to be a reply to an earlier request
    ///
    /// Transports that can be left holding a late reply receive the next frame
    /// here so that the late reply is skipped. UDP after a timeout is one
    /// example. As for
    /// [`send_then_receive_raw_frames`](Io::send_then_receive_raw_frames), the
    /// frame is written to the start of `incoming` and its length returned.
    ///
    /// Transports where a reply can't arrive after its exchange gave up return
    /// `Ok(None)`. A blocking IPC call is one example. No other frame can be
    /// received, so the exchange fails with [`ClientError::ResponseBadSeqno`].
    /// Returning `Ok(None)` from a transport that can hold late replies leaves
    /// each later reply one request behind.
    fn receive_raw_frame(
        &mut self,
        incoming: &mut [u8],
        max_resp_frame: Option<usize>,
    ) -> Result<Option<usize>, Self::Error>;
}

/// How a client checks responses, and what its calls return for errors
///
/// Used as [`Backend::Policy`]. Most clients should use [`StandardPolicy`].
///
/// Sometimes, custom policies are useful for a client that would treat most
/// errors in the same way, such as one that panics if it and the server
/// disagree about the interface.
///
/// Errors are converted, so details that a policy ignores usually don't
/// cost any code size (assuming a sufficiently benevolent optimizer).
///
/// ```rust
/// use temperance::io::client::{ClientIoError, ClientPolicy};
///
/// /// Only gives back errors from the `Io`
/// struct IoErrors;
///
/// impl<E> ClientPolicy<E> for IoErrors {
///     type Error = E;
///
///     fn convert_error(err: ClientIoError<E>) -> E {
///         match err {
///             ClientIoError::Io(e) => e,
///             _ => panic!("invalid response"),
///         }
///     }
/// }
/// ```
pub trait ClientPolicy<E> {
    /// The error type of the client's calls
    type Error;

    /// Converts an error into the one that is returned
    ///
    /// `E` is the [`Io::Error`] of the client's [`Io`].
    fn convert_error(err: ClientIoError<E>) -> Self::Error;

    /// Checks that `frame` is a response to the request with the header `rqst`
    ///
    /// By default, this checks the whole header. A policy can check less if its
    /// [`Io`] can only receive the response to the request that it just sent.
    /// This must not accept an error response, as its body would be decoded as
    /// the method's response.
    ///
    /// An incorrect policy impl cannot lead to safety violations as
    /// deserialization is still checked by postcard, but could potentially
    /// lead to type confusion or unexpected errors.
    #[inline]
    fn check_response(rqst: &Header, frame: &[u8]) -> Result<(), ClientError> {
        let (hedr, body) = read_response_header(rqst, frame)?;
        if hedr.op == Operation::ErrorResponse {
            let err = take_body::<WireError, StandardPolicy, Infallible>(body);
            return Err(match err {
                Ok(err) => ClientError::Server(err),
                Err(ClientIoError::Client(e)) => e,
                Err(ClientIoError::Io(e)) => match e {},
            });
        }
        Ok(())
    }
}

/// The [`ClientPolicy`] that checks the whole header, and leaves
/// [`ClientIoError`] as-is
#[derive(Debug, Clone, Copy)]
pub struct StandardPolicy;

impl<E> ClientPolicy<E> for StandardPolicy {
    type Error = ClientIoError<E>;

    #[inline]
    fn convert_error(err: ClientIoError<E>) -> Self::Error {
        err
    }
}

/// The error type of a [`Backend`]'s calls
pub type BackendError<B> =
    <<B as Backend>::Policy as ClientPolicy<<<B as Backend>::Io as Io>::Error>>::Error;

/// Converts a [`ClientError`] with the given policy
#[inline]
fn convert<P: ClientPolicy<E>, E>(err: ClientError) -> P::Error {
    P::convert_error(ClientIoError::Client(err))
}

// TODO: "Backend" isn't a very meaningful name. Come up with a name that better
// gets across that this contains room for ser/de as well as the I/O portion of
// the work.
/// The [`Storage`], [`Io`] and sequence numbers a client needs to make requests
///
/// An [`interface!`](crate::interface!)'s `Client` trait is implemented for all
/// `Backend`s.
///
/// For example, a client with buffers from [`autobuffer!`](crate::autobuffer)
/// and the UDP [`Io`] shown there:
///
/// ```rust
/// use temperance::io::client::{Backend, StandardPolicy};
/// use temperance::{autobuffer, interface};
/// # use temperance::io::client::Io;
/// # struct Udp(std::net::UdpSocket);
/// # impl Io for Udp {
/// #     type Error = std::io::Error;
/// #     fn send_then_receive_raw_frames(&mut self, o: &[u8], i: &mut [u8], _: Option<usize>)
/// #         -> std::io::Result<usize> { self.0.send(o)?; self.0.recv(i) }
/// #     fn receive_raw_frame(&mut self, i: &mut [u8], _: Option<usize>)
/// #         -> std::io::Result<Option<usize>> { self.0.recv(i).map(Some) }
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
/// struct MyClient {
///     seqno: u16,
///     bufs: ExampleBufs,
///     io: Udp,
/// }
///
/// impl Backend for MyClient {
///     type Storage = ExampleBufs;
///     type Io = Udp;
///     type Policy = StandardPolicy;
///
///     fn next_sequence_number(&mut self) -> u16 {
///         self.seqno = self.seqno.wrapping_add(1);
///         self.seqno
///     }
///
///     fn parts(&mut self) -> (&mut ExampleBufs, &mut Udp) {
///         (&mut self.bufs, &mut self.io)
///     }
/// }
///
/// fn call(client: &mut MyClient) {
///     use example::Client as _;
///     let resp = client.echo(&42).unwrap();
///     assert_eq!(resp.body, 42);
/// }
/// # fn main() {}
/// ```
pub trait Backend {
    /// The [`Storage`] implementation used by this [`Backend`]
    type Storage: Storage;
    /// The [`Io`] implementation used by this [`Backend`]
    type Io: Io;
    /// How this client checks responses, and what its calls return as their
    /// error. Usually [`StandardPolicy`].
    type Policy: ClientPolicy<<Self::Io as Io>::Error>;

    /// Returns the next sequence number to be used for outgoing requests
    ///
    /// Typically a wrapping counter, though not required.
    fn next_sequence_number(&mut self) -> u16;

    /// Returns the [`Storage`] and [`Io`] components of this backend
    ///
    /// Provided as a single method to avoid borrowing issues of borrowing
    /// `self` twice.
    fn parts(&mut self) -> (&mut Self::Storage, &mut Self::Io);

    /// The [`VersionSelect`] used for typed requests, if the backend keeps one.
    /// `None` (the default) always uses [`WireVersion::CURRENT`].
    fn version_select(&mut self) -> Option<&mut VersionSelect> {
        None
    }

    /// Sends a request and then attempts to receive a response for the given
    /// [`Method`] type `M`, which bundles the request type as `M::Request`, the
    /// response type as `M::Response`, and the hash of the two schemas and path
    /// as the associated const `M::KEY`.
    ///
    /// This method prepares a header, then serializes an outgoing frame
    /// including the serialized header and body into the buffer provided by
    /// the [`Storage`] implementation.
    ///
    /// We then send that raw frame and attempt to receive a reply using the
    /// [`Io`] implementation.
    ///
    /// Finally, we attempt to deserialize that raw frame into a header and body
    /// and return the result to the caller.
    fn send_then_receive_typed_frames<'rqst, 'resp, M: Method>(
        &'resp mut self,
        rqst: &M::Request<'rqst>,
    ) -> Result<Response<M::Response<'resp>>, BackendError<Self>>
    where
        M::Request<'rqst>: serde::Serialize,
        M::Response<'resp>: serde::Deserialize<'resp>,
    {
        let max_resp_frame = const { method_max_resp_frame(&M::INFO) };
        let RawResponse { hedr, body } = exchange(self, method_key::<M>, max_resp_frame, |buf| {
            postcard::to_slice(rqst, buf).map(|used| used.len())
        })?;
        let body = take_body::<M::Response<'resp>, Self::Policy, _>(body)?;
        Ok(Response { hedr, body })
    }

    /// Like [`Backend::send_then_receive_typed_frames`], but takes an already
    /// serialized request body and returns the response body without
    /// deserializing it.
    ///
    /// This is useful for clients that don't know the types of the interface
    /// statically, e.g. ones that transcode requests and responses using the
    /// interface's schemas. The caller is responsible for using the right
    /// `key` for the request body.
    ///
    /// The response header is checked the same way as for typed frames.
    ///
    /// The request is always sent with [`WireVersion::CURRENT`], see
    /// [`Backend::send_then_receive_raw_versioned`] to use another version.
    fn send_then_receive_raw<'resp>(
        &'resp mut self,
        key: Key,
        rqst_body: &[u8],
    ) -> Result<RawResponse<'resp>, BackendError<Self>> {
        self.send_then_receive_raw_versioned(WireVersion::CURRENT, key, rqst_body)
    }

    /// Like [`Backend::send_then_receive_raw`], but sent with the given
    /// [`WireVersion`].
    ///
    /// The caller is responsible for `key` being the key for `version`, e.g.
    /// the keys of a [`FlatInterface`] are for its `wire_version`. The
    /// [`Backend::version_select`] is not used or updated.
    ///
    /// Without the `legacy-keys` feature only [`WireVersion::CURRENT`] is
    /// spoken. Other versions fail with [`ClientError::NoKeyForVersion`].
    ///
    /// [`FlatInterface`]: crate::flat::FlatInterface
    fn send_then_receive_raw_versioned<'resp>(
        &'resp mut self,
        version: WireVersion,
        key: Key,
        rqst_body: &[u8],
    ) -> Result<RawResponse<'resp>, BackendError<Self>> {
        if !cfg!(feature = "legacy-keys") && version != WireVersion::CURRENT {
            return Err(convert::<Self::Policy, _>(ClientError::NoKeyForVersion(
                version,
            )));
        }
        exchange_once::<_, Self::Policy, _>(self, version, key, None, &|buf: &mut [u8]| {
            buf.get_mut(..rqst_body.len())
                .ok_or(postcard::SerializerError::PushError(postcard::BufferFull))?
                .copy_from_slice(rqst_body);
            Ok(rqst_body.len())
        })
    }
}

/// The key for method `M` in each [`WireVersion`]
fn method_key<M: Method>(version: WireVersion) -> Option<Key> {
    match version {
        WireVersion::V2 => Some(M::KEY),
        #[cfg(feature = "legacy-keys")]
        WireVersion::V1 => Some(M::KEY_V1),
        #[cfg(not(feature = "legacy-keys"))]
        WireVersion::V1 => None,
    }
}

/// A response with a body that has not been deserialized
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RawResponse<'resp> {
    /// The response's header
    pub hedr: Header,
    /// The serialized response body
    pub body: &'resp [u8],
}

/// Sends a request using the backend's [`VersionSelect`], and receives and
/// checks the response header.
///
/// `key_for` gives the request's key for a version, or `None` if there is no
/// key for that version.
///
/// `write_body` writes the request body to the given buffer and returns the
/// number of bytes used. It may be called twice as described for
/// [`VersionSelect::Auto`].
fn exchange<'resp, B, K, F>(
    backend: &'resp mut B,
    key_for: K,
    max_resp_frame: Option<usize>,
    write_body: F,
) -> Result<RawResponse<'resp>, BackendError<B>>
where
    B: Backend + ?Sized,
    K: Fn(WireVersion) -> Option<Key>,
    F: Fn(&mut [u8]) -> Result<usize, SerError>,
{
    let version = match backend.version_select().copied() {
        None => WireVersion::CURRENT,
        Some(VersionSelect::Fixed(v)) => v,
        #[cfg(feature = "legacy-keys")]
        Some(VersionSelect::Auto) => {
            return exchange_auto(backend, key_for, max_resp_frame, &write_body)
                .map_err(B::Policy::convert_error);
        }
        // Without V1 keys, `Auto` can only send `CURRENT`.
        #[cfg(not(feature = "legacy-keys"))]
        Some(VersionSelect::Auto) => WireVersion::CURRENT,
    };
    let key = key_for(version)
        .ok_or_else(|| convert::<B::Policy, _>(ClientError::NoKeyForVersion(version)))?;
    exchange_once::<_, B::Policy, _>(backend, version, key, max_resp_frame, &write_body)
}

/// [`exchange`] for [`VersionSelect::Auto`]
#[cfg(feature = "legacy-keys")]
fn exchange_auto<'resp, B, K, F>(
    backend: &'resp mut B,
    key_for: K,
    max_resp_frame: Option<usize>,
    write_body: &F,
) -> Result<RawResponse<'resp>, ClientIoError<<B::Io as Io>::Error>>
where
    B: Backend + ?Sized,
    K: Fn(WireVersion) -> Option<Key>,
    F: Fn(&mut [u8]) -> Result<usize, SerError>,
{
    let first = WireVersion::CURRENT;
    let key = key_for(first).ok_or(ClientError::NoKeyForVersion(first))?;

    // The first response is found again after `set_version`, from its body's
    // length: frames are always at the start of the response buffer.
    let first_try = exchange_once::<_, StandardPolicy, _>(
        &mut *backend,
        first,
        key,
        max_resp_frame,
        write_body,
    )
    .map(|resp| (resp.hedr, resp.body.len()));
    match first_try {
        Ok((hedr, body_len)) => {
            set_version(backend, first);
            let (storage, _) = backend.parts();
            let resp_buf: &'resp [u8] = storage.buffers().resp_buf;
            let body = resp_buf
                .get(HEADER_LEN..HEADER_LEN + body_len)
                .ok_or(ClientError::ResponseOutsideBuffer)?;
            Ok(RawResponse { hedr, body })
        }
        Err(ClientIoError::Client(ClientError::ServerVersionMismatch(server))) => {
            let Some(key) = key_for(server) else {
                return Err(ClientError::ServerVersionMismatch(server).into());
            };
            set_version(backend, server);
            exchange_once::<_, StandardPolicy, _>(backend, server, key, max_resp_frame, write_body)
        }
        // The server replied in our version, so we know it speaks it.
        Err(ClientIoError::Client(e @ ClientError::Server(_))) => {
            set_version(backend, first);
            Err(e.into())
        }
        // Nothing was learned about the server, stay in `Auto`.
        Err(e) => Err(e),
    }
}

/// Resolves a [`VersionSelect::Auto`]
#[cfg(feature = "legacy-keys")]
fn set_version<B: Backend + ?Sized>(backend: &mut B, version: WireVersion) {
    if let Some(select) = backend.version_select() {
        *select = VersionSelect::Fixed(version);
    }
}

/// Sends a request, and receives and checks the response header
///
/// `write_body` writes the request body to the given buffer and returns the
/// number of bytes used.
///
/// Sent with `version` and `key`, ignoring the [`VersionSelect`].
fn exchange_once<'resp, B, P, F>(
    backend: &'resp mut B,
    version: WireVersion,
    key: Key,
    max_resp_frame: Option<usize>,
    write_body: &F,
) -> Result<RawResponse<'resp>, P::Error>
where
    B: Backend + ?Sized,
    P: ClientPolicy<<B::Io as Io>::Error>,
    F: Fn(&mut [u8]) -> Result<usize, SerError> + ?Sized,
{
    let seqno = backend.next_sequence_number();
    let (storage, io) = backend.parts();
    let StorageView { rqst_buf, resp_buf } = storage.buffers();

    // Only the body is written here, so that this is the only part that's
    // monomorphized for each method.
    let Some(body_buf) = rqst_buf.get_mut(HEADER_LEN..) else {
        return Err(convert::<P, _>(ClientError::RequestHeaderSerialize(
            HeaderError::BufferTooShort,
        )));
    };
    let body_len = match write_body(body_buf) {
        Ok(len) => len,
        Err(e) => return Err(convert::<P, _>(ClientError::RequestSerialize(e))),
    };
    let body = exchange_frame::<_, P>(
        io,
        version,
        seqno,
        key,
        rqst_buf,
        body_len,
        resp_buf,
        max_resp_frame,
    )?;

    // `read_response_header` only accepts a response if the rest of its
    // header is the same as the request's. Building it here means that callers
    // that don't use it don't pay for passing it back.
    let hedr = Header {
        op: Operation::Response,
        version,
        seqno,
        key,
    };
    Ok(RawResponse { hedr, body })
}

/// Writes the request header in front of a body of `body_len` bytes, sends the
/// frame, checks the response header, and gives back the response body.
///
/// The parts of the header are kept separate so that the compiler can remove
/// the ones that are always the same, such as the version.
///
/// This is generic only over the [`Io`] and not over the [`Backend`], method or
/// [`Storage`]. One copy is shared by all methods and interfaces of a client
/// using the same `Io` type.
#[allow(clippy::too_many_arguments)]
fn exchange_frame<'resp, I, P>(
    io: &mut I,
    version: WireVersion,
    seqno: u16,
    key: Key,
    rqst_buf: &mut [u8],
    body_len: usize,
    resp_buf: &'resp mut [u8],
    max_resp_frame: Option<usize>,
) -> Result<&'resp [u8], P::Error>
where
    I: Io + ?Sized,
    P: ClientPolicy<I::Error>,
{
    let hedr_rqst = Header {
        op: Operation::Request,
        version,
        seqno,
        key,
    };
    if let Err(e) = hedr_rqst.write_to(rqst_buf) {
        return Err(convert::<P, _>(ClientError::RequestHeaderSerialize(e)));
    }
    // `body_len` always fits. Without the check, every client also needs the
    // code to panic if it doesn't.
    let used = HEADER_LEN
        .checked_add(body_len)
        .and_then(|len| rqst_buf.get(..len))
        .ok_or_else(|| {
            convert::<P, _>(ClientError::RequestHeaderSerialize(
                HeaderError::BufferTooShort,
            ))
        })?;

    // Exchange...
    let ((), len) = send_then_receive_reply::<_, P, _>(
        io,
        |frame| P::check_response(&hedr_rqst, frame),
        used,
        &mut *resp_buf,
        max_resp_frame,
    )?;

    // DESERIALIZE INCOMING
    let resp_buf: &'resp [u8] = resp_buf;
    let body = resp_buf
        .get(HEADER_LEN..len)
        .ok_or_else(|| convert::<P, _>(ClientError::ResponseOutsideBuffer))?;
    Ok(body)
}

/// How many replies to earlier requests are skipped while waiting for the
/// reply to a request
// TODO: 8 is a guess
const MAX_STALE_REPLIES: usize = 8;

/// Sends `outgoing` then receives frames until `check` accepts one.
/// Gives back what `check` returned and the reply's length. The reply is at the start of
/// `incoming`.
///
/// If the `Io` can receive another frame, up to [`MAX_STALE_REPLIES`] replies
/// to earlier requests (with another sequence number) are skipped. Each frame
/// is checked with `check`.
pub(crate) fn send_then_receive_reply<I: Io + ?Sized, P: ClientPolicy<I::Error>, T>(
    io: &mut I,
    check: impl Fn(&[u8]) -> Result<T, ClientError>,
    outgoing: &[u8],
    incoming: &mut [u8],
    max_resp_frame: Option<usize>,
) -> Result<(T, usize), P::Error> {
    let mut len = io
        .send_then_receive_raw_frames(outgoing, incoming, max_resp_frame)
        .map_err(|e| P::convert_error(ClientIoError::Io(e)))?;
    let mut skipped = 0;
    loop {
        let frame = incoming
            .get(..len)
            .ok_or_else(|| convert::<P, _>(ClientError::ResponseOutsideBuffer))?;
        match check(frame) {
            Ok(reply) => return Ok((reply, len)),
            Err(ClientError::ResponseBadSeqno) if skipped < MAX_STALE_REPLIES => {}
            Err(e) => return Err(convert::<P, _>(e)),
        }
        len = io
            .receive_raw_frame(incoming, max_resp_frame)
            .map_err(|e| P::convert_error(ClientIoError::Io(e)))?
            .ok_or_else(|| convert::<P, _>(ClientError::ResponseBadSeqno))?;
        skipped += 1;
    }
}

/// Checks a response frame's header and version against the request's header
/// and gives back the header and body. An error response with the right key for
/// the request's version is returned as `Ok` for the caller to decode.
pub(crate) fn read_response_header<'a>(
    hedr_rqst: &Header,
    frame: &'a [u8],
) -> Result<(Header, &'a [u8]), ClientError> {
    let (hedr_resp, body) =
        Header::read_from_any(frame).map_err(ClientError::ResponseHeaderDeserialize)?;

    // Check that response header matches all the qualities that we
    // expect...

    // Without `legacy-keys` a client only speaks `WireVersion::CURRENT`, so a
    // reply in any other version is unexpected.
    #[cfg(not(feature = "legacy-keys"))]
    let version = WireVersion::CURRENT;
    #[cfg(not(feature = "legacy-keys"))]
    if hedr_resp.version != version {
        return Err(ClientError::ResponseUnexpectedVersion(hedr_resp.version));
    }

    // A server that doesn't speak our version replies with a
    // `SERVER_VERSION_MISMATCH` error in its own version. `read_from_any`
    // only returns known versions, and only a confirmed mismatch reply is
    // reported as such.
    #[cfg(feature = "legacy-keys")]
    let version = hedr_resp.version;
    #[cfg(feature = "legacy-keys")]
    if version != hedr_rqst.version {
        let is_mismatch = hedr_resp.op == Operation::ErrorResponse
            && (hedr_resp.seqno == hedr_rqst.seqno || hedr_resp.seqno == 0)
            && WireError::key_for(version) == hedr_resp.key
            && take_body::<WireError, StandardPolicy, ()>(body).ok()
                == Some(WireError::SERVER_VERSION_MISMATCH);
        return Err(if is_mismatch {
            ClientError::ServerVersionMismatch(version)
        } else {
            ClientError::ResponseUnexpectedVersion(version)
        });
    }

    // The server replies with an error if it couldn't serve our request. If it
    // couldn't decode our header at all, it doesn't know our sequence number
    // and uses `0` instead.
    if hedr_resp.op == Operation::ErrorResponse {
        if hedr_resp.seqno != hedr_rqst.seqno && hedr_resp.seqno != 0 {
            return Err(ClientError::ResponseBadSeqno);
        }
        if WireError::key_for(version) != hedr_resp.key {
            return Err(ClientError::ResponseKeyMismatch);
        }
        return Ok((hedr_resp, body));
    }
    if hedr_resp.op != Operation::Response {
        return Err(ClientError::ResponseBadOperation);
    }
    if hedr_resp.seqno != hedr_rqst.seqno {
        return Err(ClientError::ResponseBadSeqno);
    }
    if hedr_resp.key != hedr_rqst.key {
        return Err(ClientError::ResponseKeyMismatch);
    }

    Ok((hedr_resp, body))
}

/// The largest response frame of a method, header included
///
/// This also fits a [`WireError`], as the server may reply with one instead.
pub(crate) const fn method_max_resp_frame(info: &MethodInfo) -> Option<usize> {
    let err = match WireError::SCHEMA.max_size() {
        Some(n) => n,
        None => panic!("`WireError` must have a max size"),
    };
    match info.resp_schema.max_size() {
        Some(n) if n > err => Some(HEADER_LEN + n),
        Some(_) => Some(HEADER_LEN + err),
        None => None,
    }
}

/// Deserializes a response body, which must use all of `body`
fn take_body<'de, T: serde::Deserialize<'de>, P: ClientPolicy<E>, E>(
    body: &'de [u8],
) -> Result<T, P::Error> {
    let mut de = postcard::Deserializer::from_bytes(body);
    let body = match T::deserialize(&mut de) {
        Ok(body) => body,
        Err(e) => return Err(convert::<P, _>(ClientError::ResponseBodyDeserialize(e))),
    };
    match de.finalize() {
        Ok([]) => Ok(body),
        Ok(_) => Err(convert::<P, _>(ClientError::ResponseBodyTrailingBytes)),
        Err(e) => Err(convert::<P, _>(ClientError::ResponseBodyDeserialize(e))),
    }
}
