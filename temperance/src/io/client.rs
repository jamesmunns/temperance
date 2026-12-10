use core::fmt::Debug;

use postcard_schema::{Schema, key::Key};

use crate::{
    Response,
    interface::{Method, MethodInfo},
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
    #[error("the frames exchanged were invalid or unexpected")]
    Client(#[from] ClientError),
    #[error("the `Io` failed while exchanging frames")]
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
    #[error("received a response, but failed to deserialize its header")]
    ResponseHeaderDeserialize(#[source] HeaderError),
    #[error("deserialized the response header, but failed to deserialize the response body")]
    ResponseBodyDeserialize(#[source] crate::DeError),
    #[error("deserialized the response body, but the frame contained extra bytes after it")]
    ResponseBodyTrailingBytes,
    /// The response has a well-formed header of a known [`WireVersion`] other
    /// than the request's, but is not a version mismatch reply (see
    /// [`ClientError::ServerVersionMismatch`]).
    ///
    /// Without the `legacy-keys` feature, a client only speaks
    /// [`WireVersion::CURRENT`], and any reply in another version is this.
    #[error("the response used wire version {0:?}, but is not a version mismatch reply")]
    ResponseUnexpectedVersion(WireVersion),
    #[error("the response has an unexpected `Operation`")]
    ResponseBadOperation,
    #[error("the response has an unexpected sequence number")]
    ResponseBadSeqno,
    #[error("the response has an unexpected `Key`")]
    ResponseKeyMismatch,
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
    /// different version that the client has keys for (with the
    /// `legacy-keys` feature, [`WireVersion::V1`]), the request is sent again
    /// with that version. The `VersionSelect` is then replaced with
    /// [`VersionSelect::Fixed`] once a response shows which version the
    /// server speaks.
    ///
    /// Only a confirmed version mismatch reply triggers this.
    ///
    /// Without the `legacy-keys` feature the client has no other keys, so
    /// `Auto` sends every request with [`WireVersion::CURRENT`], like
    /// `Fixed(WireVersion::CURRENT)`.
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
    /// The received frame, header and body, must be written to the start of
    /// `incoming`. On success, its length is returned.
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

    /// Receive another frame, after the one received by
    /// [`send_then_receive_raw_frames`](Io::send_then_receive_raw_frames)
    /// turned out to be a reply to an earlier request.
    ///
    /// Transports that can be left holding a late reply, like UDP after a
    /// timeout, receive the next frame here, so that the late reply is skipped.
    /// As for [`send_then_receive_raw_frames`](Io::send_then_receive_raw_frames),
    /// the frame is written to the start of `incoming`, and its length returned.
    ///
    /// Transports where a reply can't arrive after its exchange gave up,
    /// like a blocking IPC call, return `Ok(None)`: no other frame can be
    /// received, and the exchange fails with [`ClientError::ResponseBadSeqno`].
    /// Returning `Ok(None)` from a transport that can hold late replies leaves
    /// each later reply one request behind.
    fn receive_raw_frame(
        &mut self,
        incoming: &mut [u8],
        max_resp_frame: Option<usize>,
    ) -> Result<Option<usize>, Self::Error>;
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
    ) -> Result<Response<M::Response<'resp>>, ClientIoError<<Self::Io as Io>::Error>>
    where
        M::Request<'rqst>: serde::Serialize,
        M::Response<'resp>: serde::Deserialize<'resp>,
    {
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
    /// Without the `legacy-keys` feature, only [`WireVersion::CURRENT`] is
    /// spoken, and other versions fail with [`ClientError::NoKeyForVersion`].
    ///
    /// [`FlatInterface`]: crate::flat::FlatInterface
    fn send_then_receive_raw_versioned<'resp>(
        &'resp mut self,
        version: WireVersion,
        key: Key,
        rqst_body: &[u8],
    ) -> Result<RawResponse<'resp>, ClientIoError<<Self::Io as Io>::Error>> {
        if !cfg!(feature = "legacy-keys") && version != WireVersion::CURRENT {
            return Err(ClientError::NoKeyForVersion(version).into());
        }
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
        #[cfg(feature = "legacy-keys")]
        Some(VersionSelect::Auto) => {
            return exchange_auto(backend, key_for, max_resp_frame, &write_body);
        }
        // Without V1 keys, `Auto` can only send `CURRENT`.
        #[cfg(not(feature = "legacy-keys"))]
        Some(VersionSelect::Auto) => WireVersion::CURRENT,
    };
    let key = key_for(version).ok_or(ClientError::NoKeyForVersion(version))?;
    exchange_once(backend, version, key, max_resp_frame, &write_body)
}

/// A response header, and the range of the response buffer holding the body
#[cfg(feature = "legacy-keys")]
type Found = (Header, core::ops::Range<usize>);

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
    F: Fn(&mut [u8]) -> Result<usize, ClientError>,
{
    let first = WireVersion::CURRENT;
    let key = key_for(first).ok_or(ClientError::NoKeyForVersion(first))?;

    // The first response is found again after `set_version`, from its body's
    // length: frames are always at the start of the response buffer.
    let first_try = exchange_once(&mut *backend, first, key, max_resp_frame, write_body)
        .map(|resp| -> Found { (resp.hedr, HEADER_LEN..HEADER_LEN + resp.body.len()) });
    match first_try {
        Ok(found) => {
            set_version(backend, first);
            response_in(backend, found)
        }
        Err(ClientIoError::Client(ClientError::ServerVersionMismatch(server))) => {
            let Some(key) = key_for(server) else {
                return Err(ClientError::ServerVersionMismatch(server).into());
            };
            set_version(backend, server);
            exchange_once(backend, server, key, max_resp_frame, write_body)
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

/// The response with header `hedr`, and its body at `body` in the response
/// buffer
#[cfg(feature = "legacy-keys")]
fn response_in<'resp, B: Backend + ?Sized>(
    backend: &'resp mut B,
    (hedr, body): Found,
) -> Result<RawResponse<'resp>, ClientIoError<<B::Io as Io>::Error>> {
    let (storage, _) = backend.parts();
    let resp_buf: &'resp [u8] = storage.buffers().resp_buf;
    let body = resp_buf
        .get(body)
        .ok_or(ClientError::ResponseOutsideBuffer)?;
    Ok(RawResponse { hedr, body })
}

/// Resolves a [`VersionSelect::Auto`]
#[cfg(feature = "legacy-keys")]
fn set_version<B: Backend + ?Sized>(backend: &mut B, version: WireVersion) {
    if let Some(select) = backend.version_select() {
        *select = VersionSelect::Fixed(version);
    }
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
        version,
        seqno,
        key,
    };
    exchange_frame(io, &hedr_rqst, rqst_buf, body_len, resp_buf, max_resp_frame)
}

/// Writes the request header in front of a body of `body_len` bytes, sends the
/// frame, and checks the response header.
///
/// This is generic only over the [`Io`], not the [`Backend`], method, or
/// [`Storage`], so one copy is shared by every method (and interface) of a
/// client using the same `Io` type.
fn exchange_frame<'resp, I>(
    io: &mut I,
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
    let (hedr_resp, len) =
        send_then_receive_reply(io, hedr_rqst, used, &mut *resp_buf, max_resp_frame)?;

    // DESERIALIZE INCOMING
    let resp_buf: &'resp [u8] = resp_buf;
    let body = resp_buf
        .get(HEADER_LEN..len)
        .ok_or(ClientError::ResponseOutsideBuffer)?;
    if hedr_resp.op == Operation::ErrorResponse {
        let err = take_body::<WireError>(body)?;
        return Err(ClientError::Server(err).into());
    }

    Ok(RawResponse {
        hedr: hedr_resp,
        body,
    })
}

/// How many replies to earlier requests are skipped while waiting for the
/// reply to a request
// TODO: 8 is a guess
const MAX_STALE_REPLIES: usize = 8;

/// Sends `outgoing`, then receives frames until one is the reply to
/// `hedr_rqst`, giving back its header and length. The reply is at the start
/// of `incoming`.
///
/// Replies to earlier requests (with another sequence number) are
/// skipped, up to [`MAX_STALE_REPLIES`] of them, if the `Io` can receive
/// another frame. Each frame is checked with [`read_response_header`].
pub(crate) fn send_then_receive_reply<I: Io + ?Sized>(
    io: &mut I,
    hedr_rqst: &Header,
    outgoing: &[u8],
    incoming: &mut [u8],
    max_resp_frame: Option<usize>,
) -> Result<(Header, usize), ClientIoError<I::Error>> {
    let mut len = io
        .send_then_receive_raw_frames(outgoing, incoming, max_resp_frame)
        .map_err(ClientIoError::Io)?;
    let mut skipped = 0;
    loop {
        let frame = incoming
            .get(..len)
            .ok_or(ClientError::ResponseOutsideBuffer)?;
        match read_response_header(hedr_rqst, frame) {
            Ok((hedr, _body)) => return Ok((hedr, len)),
            Err(ClientError::ResponseBadSeqno) if skipped < MAX_STALE_REPLIES => {}
            Err(e) => return Err(e.into()),
        }
        len = io
            .receive_raw_frame(incoming, max_resp_frame)
            .map_err(ClientIoError::Io)?
            .ok_or(ClientError::ResponseBadSeqno)?;
        skipped += 1;
    }
}

/// Checks a response frame's header against the request's header, including its
/// version, giving back the header and body. An error response with the right
/// key for the request's version is returned as `Ok`, for the caller to decode.
pub(crate) fn read_response_header<'a>(
    hedr_rqst: &Header,
    frame: &'a [u8],
) -> Result<(Header, &'a [u8]), ClientError> {
    let (hedr_resp, body) =
        Header::read_from_any(frame).map_err(ClientError::ResponseHeaderDeserialize)?;

    // Check that response header matches all the qualities that we
    // expect...

    // Without `legacy-keys`, a client only speaks `WireVersion::CURRENT`,
    // so a reply in any other version is unexpected.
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
            && take_body::<WireError>(body).ok() == Some(WireError::SERVER_VERSION_MISMATCH);
        return Err(if is_mismatch {
            ClientError::ServerVersionMismatch(version)
        } else {
            ClientError::ResponseUnexpectedVersion(version)
        });
    }

    // The server replies with an error if it couldn't serve our request.
    // If it couldn't decode our header at all, it doesn't know our
    // sequence number, and uses `0` instead.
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

/// Calculates the largest possible response buffer size
const fn max_resp_frame<M: Method>() -> Option<usize> {
    method_max_resp_frame(&M::INFO)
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
fn take_body<'de, T: serde::Deserialize<'de>>(body: &'de [u8]) -> Result<T, ClientError> {
    let (body, rest) =
        postcard::take_from_bytes::<T>(body).map_err(ClientError::ResponseBodyDeserialize)?;
    if !rest.is_empty() {
        return Err(ClientError::ResponseBodyTrailingBytes);
    }
    Ok(body)
}
