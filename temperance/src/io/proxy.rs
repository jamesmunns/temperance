//! Forwarding requests to other servers, for the `proxy` routes of
//! [`route_interfaces!`](crate::route_interfaces)

use crate::{
    ClientError, ClientIoError, RequestRaw,
    interface::MethodInfo,
    io::{
        client::{self, StandardPolicy, method_max_resp_frame, send_then_receive_reply},
        server::ServerError,
    },
    wire::{HEADER_LEN, Header},
};

/// Error forwarding a request to another server
#[derive(Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ProxyError {
    /// The request frame is larger than [`ForwardLimits::max_rqst_frame`] for
    /// its method
    #[error("the request is larger than the routed method allows")]
    RequestTooLarge,
    /// The link's [`Io`](client::Io) failed while exchanging frames
    #[error("the link to the other server failed")]
    LinkIo,
    /// The contained [`ClientError`] says the other server's reply doesn't
    /// match the forwarded request
    #[error("the other server's response doesn't match the forwarded request")]
    BadResponse(#[source] ClientError),
}

/// A link to another server, for a `proxy` route of
/// [`route_interfaces!`](crate::route_interfaces)
///
/// Requests are forwarded with the link's own sequence numbers. That way a late
/// reply to an earlier request is never taken as the reply to a later one, even
/// when the two came from different clients with the same sequence
/// number. The reply is sent back with the client's sequence number.
#[derive(Debug)]
pub struct ProxyLink<I: ?Sized> {
    seqno: u16,
    io: I,
}

impl<I> ProxyLink<I> {
    /// Wraps the client [`Io`](client::Io) of a link to another server
    pub const fn new(io: I) -> Self {
        Self { seqno: 0, io }
    }

    /// Extracts the link's inner `Io`
    pub fn into_inner(self) -> I {
        self.io
    }
}

impl<I: ?Sized> ProxyLink<I> {
    /// The link's `Io`
    pub fn io(&self) -> &I {
        &self.io
    }

    /// The link's `Io`, mutably
    pub fn io_mut(&mut self) -> &mut I {
        &mut self.io
    }

    /// The next sequence number of the link, skipping `0`: servers reply with
    /// `0` to a request whose header they couldn't read
    fn next_seqno(&mut self) -> u16 {
        self.seqno = match self.seqno.wrapping_add(1) {
            0 => 1,
            n => n,
        };
        self.seqno
    }
}

/// Frame size limits for forwarding requests to one method
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ForwardLimits {
    /// The largest request frame to forward including its header, or `None` if
    /// unbounded
    pub max_rqst_frame: Option<usize>,
    /// The largest response frame including its header, or `None` if unbounded.
    /// This value is given to the link as a hint.
    pub max_resp_frame: Option<usize>,
}

impl ForwardLimits {
    /// The limits of the given method, from its request and response schemas
    ///
    /// The response limit also fits a [`WireError`](crate::wire::WireError), as
    /// the other server may reply with one instead.
    pub const fn for_method(info: &MethodInfo) -> Self {
        Self {
            max_rqst_frame: match info.rqst_schema.max_size() {
                Some(n) => Some(HEADER_LEN + n),
                None => None,
            },
            max_resp_frame: method_max_resp_frame(info),
        }
    }
}

/// Forwards a request frame over `link`, giving back the response frame
/// received into `out`
///
/// The request is sent with the link's next sequence number. That number is
/// written into the request frame in place and restored afterwards. Replies
/// to earlier requests are skipped as described for [`ProxyLink`]. The reply is
/// checked against the request's header and given back with the client's
/// sequence number. This also passes on error responses from the other server.
pub fn forward_one<'out, I: client::Io + ?Sized, M>(
    link: &mut ProxyLink<I>,
    limits: ForwardLimits,
    rqst: &mut RequestRaw<'_, M>,
    out: &'out mut [u8],
) -> Result<&'out [u8], ServerError> {
    // WE (the gateway) may have had enough space to store this request even
    // though it exceeds the max size of its method. We check this proactively
    // to avoid forwarding an invalid request.
    if limits
        .max_rqst_frame
        .is_some_and(|max| rqst.frame().len() > max)
    {
        return Err(ServerError::Proxy(ProxyError::RequestTooLarge));
    }

    // Handle seqno rewrites
    let client_seqno = rqst.hedr().seqno;
    let link_hedr = Header {
        seqno: link.next_seqno(),
        ..*rqst.hedr()
    };
    rqst.write_frame_seqno(link_hedr.seqno);
    let res = send_then_receive_reply::<_, StandardPolicy, _>(
        &mut link.io,
        |frame| client::read_response_header(&link_hedr, frame).map(|(hedr, _body)| hedr),
        rqst.frame(),
        out,
        limits.max_resp_frame,
    );
    rqst.write_frame_seqno(client_seqno);

    // The body is relayed as-is and decoded by the client. Checking the header
    // first makes sure the reply is for this request and in this wire version.
    let (hedr_resp, len) = res.map_err(|e| {
        ServerError::Proxy(match e {
            ClientIoError::Io(_) => ProxyError::LinkIo,
            ClientIoError::Client(e) => ProxyError::BadResponse(e),
        })
    })?;

    // An error reply with sequence number `0` is for a request whose header the
    // other server couldn't read, and is passed on as-is.
    let reply = out
        .get_mut(..len)
        .ok_or(ServerError::Proxy(ProxyError::BadResponse(
            ClientError::ResponseOutsideBuffer,
        )))?;
    if hedr_resp.seqno != 0 {
        Header::write_seqno(reply, client_seqno);
    }
    Ok(reply)
}
