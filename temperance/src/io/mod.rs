//! Client and Server I/O items

pub mod client;
pub mod proxy;
pub mod server;

/// A view of a pair of buffers
///
/// This is a struct just to give names to the fields and prevent accidentally
/// swapping the two.
pub struct StorageView<'a> {
    /// Where a client writes requests and a server receives them
    pub rqst_buf: &'a mut [u8],
    /// Where a client receives responses and a server writes them
    pub resp_buf: &'a mut [u8],
}

/// Space for requests and responses
///
/// This trait is typically implemented using buffers that were calculated
/// using the [`autobuffer!`](crate::autobuffer) macro.
///
/// The same [`Storage`] trait is used for both [`client`s](crate::io::client)
/// and [`server`s](crate::io::server).
///
/// Every call to [`Storage::buffers`] must return the same buffers. With
/// [`VersionSelect::Auto`](crate::io::client::VersionSelect::Auto), a client
/// reads the first response back from the response buffer with another call.
///
/// `autobuffer!` can't size buffers for an interface with unbounded types.
/// Buffers can then be sized by hand:
///
/// ```rust
/// use temperance::io::{Storage, StorageView};
///
/// struct Bufs {
///     rqst: [u8; 256],
///     resp: [u8; 256],
/// }
///
/// impl Storage for Bufs {
///     fn buffers(&mut self) -> StorageView<'_> {
///         StorageView {
///             rqst_buf: &mut self.rqst,
///             resp_buf: &mut self.resp,
///         }
///     }
/// }
/// ```
pub trait Storage {
    /// Returns the request and response buffers
    fn buffers(&mut self) -> StorageView<'_>;
}

/// Lets a short-lived backend borrow buffers that are kept somewhere else, such
/// as in a `static`.
impl<S: Storage + ?Sized> Storage for &mut S {
    #[inline]
    fn buffers(&mut self) -> StorageView<'_> {
        S::buffers(self)
    }
}
