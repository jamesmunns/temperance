use core::fmt::Debug;

use postcard_schema::{Schema, key::Key};

use crate::{
    Response,
    interface::Method,
    io::{Storage, StorageView},
    wire::{HEADER_LEN, Header, HeaderError, Operation, WireError, WireVersion},
};

/// Error with the client
///
/// Can either be an `Io` error with the underlying I/O (while exchanging
/// frames), or a `Client` error, if the frame contained invalid or
/// unexpected data.
#[derive(Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ClientIoError<E> {
    #[error("Experienced an error while performing protocol operations.")]
    Client(#[from] ClientError),
    #[error("Experienced an error with the underlying I/O layer while exchanging frames.")]
    Io(#[source] E),
}

/// Client Errors
#[derive(Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ClientError {
    #[error("failed to serialize the header of the request")]
    RequestHeaderSerialize(#[source] HeaderError),
    #[error("failed to serialize the request")]
    RequestSerialize(#[source] crate::SerError),
    /// Received a response, but unable to deserialize a header from the
    /// (alleged) response.
    ///
    /// This includes a first byte that is not a known [`WireVersion`], as
    /// [`HeaderError::UnsupportedVersion`]. Nothing is claimed about the
    /// sender's version: the frame may just be garbage.
    #[error("Received a response, but unable to deserialize a header from the (alleged) response")]
    ResponseHeaderDeserialize(#[source] HeaderError),
    #[error("Received a reasonable `Header`, but unable to deserialize the body of the request")]
    ResponseBodyDeserialize(#[source] crate::DeError),
    #[error("Deserialized the response body, but the frame contained extra bytes after it")]
    ResponseBodyTrailingBytes,
    /// The response has a well-formed header of a known [`WireVersion`] other
    /// than the request's, but is not a version mismatch reply (see
    /// [`ClientError::ServerVersionMismatch`]).
    #[error("The response used wire version {0:?}, but is not a version mismatch reply")]
    ResponseUnexpectedVersion(WireVersion),
    #[error("The response contained an unexpected Operation field")]
    ResponseBadOperation,
    #[error("The response contained an unexpected sequence number")]
    ResponseBadSeqno,
    #[error("The response contained an unexpected type tag `Key`")]
    ResponseKeyMismatch,
    #[error("The server was unable to serve the request, and replied with an error instead.")]
    Server(WireError),
    /// The server rejected the request's [`WireVersion`], and replied with the
    /// contained version.
    ///
    /// Only returned for a confirmed version mismatch reply: an error response
    /// with our sequence number (or `0`), the error key of that version, and
    /// exactly a [`WireError::SERVER_VERSION_MISMATCH`] body.
    #[error("The server does not speak the request's wire version, and replied with {0:?}")]
    ServerVersionMismatch(WireVersion),
    /// The client can't make a key for the selected [`WireVersion`], e.g.
    /// [`WireVersion::V1`] without the `legacy-keys` feature.
    #[error("The client has no key for wire version {0:?}")]
    NoKeyForVersion(WireVersion),
    /// With [`VersionSelect::Auto`], the response body could not be found again
    /// in the [`Storage`]'s response buffer. See [`Backend::version_select`].
    #[error("The response body was not in the storage's response buffer")]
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
    /// different version that the client has keys for (with the
    /// `legacy-keys` feature, [`WireVersion::V1`]), the request is sent again
    /// with that version. The `VersionSelect` is then replaced with
    /// [`VersionSelect::Fixed`] once a response shows which version the
    /// server speaks.
    ///
    /// Only a confirmed version mismatch reply triggers this. Without a key for
    /// the server's version (`V1` without `legacy-keys`), the request can't be
    /// sent again and [`ClientError::ServerVersionMismatch`] is returned,
    /// leaving the `VersionSelect` as `Auto`.
    ///
    /// Sending the request again is safe, as servers reject a request with the
    /// wrong version before dispatching it.
    Auto,
}

/// The `Io` abstraction for a client
///
/// This interface is responsible for sending a request frame to the
/// destination, and receiving a response frame.
pub trait Io {
    type Error: Debug;

    /// Send a raw frame, then receive a raw frame.
    ///
    /// This uses the provided buffers: `outgoing` to be sent to the
    /// destination, and `incoming` for the received frame.
    ///
    /// `outgoing` contains a fully serialized header and body of the request.
    ///
    /// On success, the portion of `incoming` containing a valid frame is
    /// returned. This should contain both the header and body of the reply.
    fn send_then_receive_raw_frames<'a>(
        &mut self,
        outgoing: &[u8],
        incoming: &'a mut [u8],
    ) -> Result<&'a [u8], Self::Error>;

    /// Same as `send_then_receive_raw_frames()`, but also provides an optional
    /// max response frame size hint.
    ///
    /// This can be used to cap the buffer provided to receive a response.
    fn send_then_receive_raw_frames_hinted<'a>(
        &mut self,
        outgoing: &[u8],
        incoming: &'a mut [u8],
        max_resp_frame: Option<usize>,
    ) -> Result<&'a [u8], Self::Error> {
        let _ = max_resp_frame;
        self.send_then_receive_raw_frames(outgoing, incoming)
    }
}

// TODO: "Backend" isn't a very meaningful name. Come up with a name that better
// gets across that this contains room for ser/de as well as the I/O portion of
// the work.
pub trait Backend {
    /// The [`Storage`] implementation used by this [`Backend`].
    type Storage: Storage;
    /// The [`Io`] implementation used by this [`Backend`].
    type Io: Io;

    /// Obtain the next sequence number to be used for outgoing requests.
    ///
    /// Typically a wrapping counter, though not required.
    fn next_sequence_number(&mut self) -> u16;

    /// Obtain the [`Storage`] and [`Io`] components of this backend.
    ///
    /// Provided as a single method to avoid borrowing issues of borrowing
    /// `self` twice.
    fn parts(&mut self) -> (&mut Self::Storage, &mut Self::Io);

    /// The [`VersionSelect`] used for typed requests, if the backend keeps one.
    /// `None` (the default) always uses [`WireVersion::CURRENT`].
    ///
    /// With [`VersionSelect::Auto`], the backend's [`Storage`] must return the
    /// same buffers from every call to [`Storage::buffers`], as the response to
    /// the first request is found again after the `VersionSelect` has been
    /// updated.
    fn version_select(&mut self) -> Option<&mut VersionSelect> {
        None
    }

    /// Send a request and then attempt to receive a response for the given
    /// [`Method`] type `M`, which bundles the request type as `M::Request`,
    /// the response type as `M::Response`, and the hash of the two schemas
    /// and path as the associated const `M::KEY`.
    ///
    /// This method prepares a header, then serializes an outgoing frame
    /// including the serialized header and body into the buffer provided by
    /// the [`Storage`] implementation.
    ///
    /// We then send that raw frame and attempt to receive a reply using the
    /// [`Io`] implementation.
    ///
    /// Finally, we attempt to deserialize that raw frame into a header and
    /// body, and return the result to the caller.
    fn send_then_receive_typed_frames<'rqst, 'resp, M: Method>(
        &'resp mut self,
        rqst: &M::Request<'rqst>,
    ) -> Result<Response<M::Response<'resp>>, ClientIoError<<Self::Io as Io>::Error>> {
        let max_resp_frame = const { max_resp_frame::<M>() };
        let RawResponse { hedr, body } = exchange(self, method_key::<M>, max_resp_frame, |buf| {
            postcard::to_slice(rqst, buf)
                .map(|used| used.len())
                .map_err(ClientError::RequestSerialize)
        })?;
        let body = take_body::<M::Response<'resp>>(body)?;
        Ok(Response { hedr, body })
    }

    /// Like [`Backend::send_then_receive_typed_frames`], but with an already
    /// serialized request body, and returning the response body without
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
    ) -> Result<RawResponse<'resp>, ClientIoError<<Self::Io as Io>::Error>> {
        self.send_then_receive_raw_versioned(WireVersion::CURRENT, key, rqst_body)
    }

    /// Like [`Backend::send_then_receive_raw`], but sent with the given
    /// [`WireVersion`].
    ///
    /// The caller is responsible for `key` being the key for `version`, e.g.
    /// the keys of a [`FlatInterface`] are for its `wire_version`. The
    /// [`Backend::version_select`] is not used or updated.
    ///
    /// [`FlatInterface`]: crate::flat::FlatInterface
    fn send_then_receive_raw_versioned<'resp>(
        &'resp mut self,
        version: WireVersion,
        key: Key,
        rqst_body: &[u8],
    ) -> Result<RawResponse<'resp>, ClientIoError<<Self::Io as Io>::Error>> {
        exchange_once(self, version, key, None, &|buf: &mut [u8]| {
            buf.get_mut(..rqst_body.len())
                .ok_or(ClientError::RequestSerialize(
                    postcard::SerializerError::PushError(postcard::BufferFull),
                ))?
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
    pub hedr: Header,
    pub body: &'resp [u8],
}

/// Sends a request using the backend's [`VersionSelect`], and receives and
/// checks the response header.
///
/// `key_for` gives the request's key for a version, or `None` if there is no
/// key for that version.
///
/// `write_body` writes the request body to the given buffer, returning the
/// number of bytes used. It may be called twice, see [`VersionSelect::Auto`].
fn exchange<'resp, B, K, F>(
    backend: &'resp mut B,
    key_for: K,
    max_resp_frame: Option<usize>,
    write_body: F,
) -> Result<RawResponse<'resp>, ClientIoError<<B::Io as Io>::Error>>
where
    B: Backend + ?Sized,
    K: Fn(WireVersion) -> Option<Key>,
    F: Fn(&mut [u8]) -> Result<usize, ClientError>,
{
    let version = match backend.version_select().map(|s| *s) {
        None => WireVersion::CURRENT,
        Some(VersionSelect::Fixed(v)) => v,
        Some(VersionSelect::Auto) => {
            return exchange_auto(backend, key_for, max_resp_frame, write_body);
        }
    };
    let key = key_for(version).ok_or(ClientError::NoKeyForVersion(version))?;
    exchange_once(backend, version, key, max_resp_frame, &write_body)
}

/// [`exchange`] for [`VersionSelect::Auto`]
///
/// If the first attempt succeeds, its response can't be returned directly: the
/// borrow of `backend` would then have to last for `'resp` on every path,
/// including the one that sends the request again (a known limitation of the
/// borrow checker). Instead, the response body's position in the response
/// buffer is recorded, and found again with a new borrow.
fn exchange_auto<'resp, B, K, F>(
    backend: &'resp mut B,
    key_for: K,
    max_resp_frame: Option<usize>,
    write_body: F,
) -> Result<RawResponse<'resp>, ClientIoError<<B::Io as Io>::Error>>
where
    B: Backend + ?Sized,
    K: Fn(WireVersion) -> Option<Key>,
    F: Fn(&mut [u8]) -> Result<usize, ClientError>,
{
    let first = WireVersion::CURRENT;
    let key = key_for(first).ok_or(ClientError::NoKeyForVersion(first))?;
    let resp_buf = {
        let (storage, _) = backend.parts();
        let buf = storage.buffers().resp_buf;
        (buf.as_ptr() as usize, buf.len())
    };

    let first_try = match exchange_once(&mut *backend, first, key, max_resp_frame, &write_body) {
        Ok(RawResponse { hedr, body }) => FirstTry::Found(hedr, subslice_range(resp_buf, body)),
        Err(ClientIoError::Client(ClientError::ServerVersionMismatch(v))) => FirstTry::Retry(v),
        // The server replied in our version, so we know it speaks it.
        Err(ClientIoError::Client(e @ ClientError::Server(_))) => {
            set_version(backend, first);
            return Err(e.into());
        }
        // Nothing was learned about the server, stay in `Auto`.
        Err(e) => return Err(e),
    };

    match first_try {
        FirstTry::Found(hedr, range) => {
            set_version(backend, first);
            let range = range.ok_or(ClientError::ResponseOutsideBuffer)?;
            let (storage, _) = backend.parts();
            let resp_buf: &'resp [u8] = storage.buffers().resp_buf;
            let body = resp_buf
                .get(range)
                .ok_or(ClientError::ResponseOutsideBuffer)?;
            Ok(RawResponse { hedr, body })
        }
        FirstTry::Retry(server) => {
            let Some(key) = key_for(server) else {
                return Err(ClientError::ServerVersionMismatch(server).into());
            };
            set_version(backend, server);
            exchange_once(backend, server, key, max_resp_frame, &write_body)
        }
    }
}

/// The outcome of [`exchange_auto`]'s first attempt
enum FirstTry {
    /// A response, and the range of the response buffer holding its body
    Found(Header, Option<core::ops::Range<usize>>),
    /// The server speaks this version instead
    Retry(WireVersion),
}

/// Resolves a [`VersionSelect::Auto`]
fn set_version<B: Backend + ?Sized>(backend: &mut B, version: WireVersion) {
    if let Some(select) = backend.version_select() {
        *select = VersionSelect::Fixed(version);
    }
}

/// The range of `outer` (as its address and length) that `inner` occupies, or
/// `None` if `inner` is not within `outer`.
fn subslice_range(outer: (usize, usize), inner: &[u8]) -> Option<core::ops::Range<usize>> {
    let (outer_addr, outer_len) = outer;
    let start = (inner.as_ptr() as usize).checked_sub(outer_addr)?;
    let end = start.checked_add(inner.len())?;
    (end <= outer_len).then_some(start..end)
}

/// Sends a request, and receives and checks the response header.
///
/// `write_body` writes the request body to the given buffer, returning the
/// number of bytes used.
///
/// Sent with `version` and `key`, ignoring the [`VersionSelect`].
fn exchange_once<'resp, B, F>(
    backend: &'resp mut B,
    version: WireVersion,
    key: Key,
    max_resp_frame: Option<usize>,
    write_body: &F,
) -> Result<RawResponse<'resp>, ClientIoError<<B::Io as Io>::Error>>
where
    B: Backend + ?Sized,
    F: Fn(&mut [u8]) -> Result<usize, ClientError> + ?Sized,
{
    let seqno = backend.next_sequence_number();
    let (storage, io) = backend.parts();
    let StorageView { rqst_buf, resp_buf } = storage.buffers();

    // Only the body is written here, so that this is the only part that's
    // monomorphized for each method.
    let Some(body_buf) = rqst_buf.get_mut(HEADER_LEN..) else {
        return Err(ClientError::RequestHeaderSerialize(HeaderError::BufferTooShort).into());
    };
    let body_len = write_body(body_buf)?;
    let hedr_rqst = Header {
        op: Operation::Request,
        version: version.to_u8(),
        seqno,
        key,
    };
    exchange_frame(
        io,
        version,
        &hedr_rqst,
        rqst_buf,
        body_len,
        resp_buf,
        max_resp_frame,
    )
}

/// Writes the request header in front of a body of `body_len` bytes, sends the
/// frame, and checks the response header.
///
/// This is generic only over the [`Io`], not the [`Backend`], method, or
/// [`Storage`], so one copy is shared by every method (and interface) of a
/// client using the same `Io` type.
fn exchange_frame<'resp, I>(
    io: &mut I,
    version: WireVersion,
    hedr_rqst: &Header,
    rqst_buf: &mut [u8],
    body_len: usize,
    resp_buf: &'resp mut [u8],
    max_resp_frame: Option<usize>,
) -> Result<RawResponse<'resp>, ClientIoError<I::Error>>
where
    I: Io + ?Sized,
{
    hedr_rqst
        .write_to(rqst_buf)
        .map_err(ClientError::RequestHeaderSerialize)?;
    let used = &rqst_buf[..HEADER_LEN + body_len];

    // Exchange...
    let recvd = io
        .send_then_receive_raw_frames_hinted(used, resp_buf, max_resp_frame)
        .map_err(ClientIoError::Io)?;

    // DESERIALIZE INCOMING
    let (hedr_resp, body) =
        Header::read_from_any(recvd).map_err(ClientError::ResponseHeaderDeserialize)?;

    // Check that response header matches all the qualities that we
    // expect...

    // A server that doesn't speak our version replies with a
    // `SERVER_VERSION_MISMATCH` error in its own version. `read_from_any`
    // only returns known versions, and only a confirmed mismatch reply is
    // reported as such.
    if hedr_resp.version != hedr_rqst.version {
        let server = WireVersion::from_u8(hedr_resp.version).ok_or(
            ClientError::ResponseHeaderDeserialize(HeaderError::UnsupportedVersion(
                hedr_resp.version,
            )),
        )?;
        let is_mismatch = hedr_resp.op == Operation::ErrorResponse
            && (hedr_resp.seqno == hedr_rqst.seqno || hedr_resp.seqno == 0)
            && WireError::key_for(server) == hedr_resp.key
            && take_body::<WireError>(body).ok() == Some(WireError::SERVER_VERSION_MISMATCH);
        return Err(if is_mismatch {
            ClientError::ServerVersionMismatch(server)
        } else {
            ClientError::ResponseUnexpectedVersion(server)
        }
        .into());
    }

    // The server replies with an error if it couldn't serve our request.
    // If it couldn't decode our header at all, it doesn't know our
    // sequence number, and uses `0` instead.
    if hedr_resp.op == Operation::ErrorResponse {
        if hedr_resp.seqno != hedr_rqst.seqno && hedr_resp.seqno != 0 {
            return Err(ClientError::ResponseBadSeqno.into());
        }
        if WireError::key_for(version) != hedr_resp.key {
            return Err(ClientError::ResponseKeyMismatch.into());
        }
        let err = take_body::<WireError>(body)?;
        return Err(ClientError::Server(err).into());
    }
    if hedr_resp.op != Operation::Response {
        return Err(ClientError::ResponseBadOperation.into());
    }
    if hedr_resp.seqno != hedr_rqst.seqno {
        return Err(ClientError::ResponseBadSeqno.into());
    }
    if hedr_resp.key != hedr_rqst.key {
        return Err(ClientError::ResponseKeyMismatch.into());
    }

    Ok(RawResponse {
        hedr: hedr_resp,
        body,
    })
}

/// Calculates the largest possible response buffer size
const fn max_resp_frame<M: Method>() -> Option<usize> {
    let err = match WireError::SCHEMA.max_size() {
        Some(n) => n,
        None => panic!("`WireError` must have a max size"),
    };
    match M::INFO.resp_schema.max_size() {
        Some(n) if n > err => Some(HEADER_LEN + n),
        Some(_) => Some(HEADER_LEN + err),
        None => None,
    }
}

/// Deserializes a response body, which must use all of `body`
fn take_body<'de, T: serde::Deserialize<'de>>(body: &'de [u8]) -> Result<T, ClientError> {
    let (body, rest) =
        postcard::take_from_bytes::<T>(body).map_err(ClientError::ResponseBodyDeserialize)?;
    if !rest.is_empty() {
        return Err(ClientError::ResponseBodyTrailingBytes);
    }
    Ok(body)
}
