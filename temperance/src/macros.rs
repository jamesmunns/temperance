//! Declarative macros

/// # Interface Definition macro
///
/// This macro is used for defining an **interface**, a set of methods with
/// associated request and response types.
///
/// ## Lifetimes
///
/// We support two specific lifetimes when defining an interface:
///
/// * `'rqst`:
///     * For servers: this information is borrowed from the raw incoming
///       request message when deserializing.
///     * For clients: this information is borrowed from the user-passed request.
///     * This is the only lifetime that can be used for requests.
/// * `'resp`:
///     * For servers: this information is borrowed from the server itself.
///     * For clients: this information is borrowed from the raw incoming
///       response message when deserializing.
///     * This is the only lifetime that can be used for responses.
///
/// ## Example
///
/// ```rust
/// # #![allow(clippy::unexpected_cfgs)]
/// use temperance::interface;
///
/// // This defines an interface. This interface is called "example".
/// // We use the `mod` keyword because we generate a Rust `mod` with
/// // the given name, containing various `trait`s and `const` metadata.
/// interface! {
///     /// Module level comments are supported, and will be placed on the
///     /// generated module.
///     mod example {
///         /// Doc comments are also supported on the interface methods
///         ///
///         /// All interfaces take a single request type and return a single
///         /// response type. You can use `()` if you don't need one or either.
///         fn is_even(u32) -> bool;
///
///         /// `cfg` features are also supported. In this example, the
///         /// `mult_three` method is only present if the `"odd"` feature is
///         /// activated.
///         #[cfg(feature = "odd")]
///         fn mult_three(u32) -> u32;
///
///         /// We can also use `cfg` features to abstract over systems that do
///         /// or don't have a heap. We support "type punning": any
///         /// string-shaped type has the same schema and is therefore
///         /// compatible, even if the systems hold them differently.
///         ///
///         /// On our no-std system we use a borrowed string with a max
///         /// len of 3, which is enough to hold a `u8` as text. We can use the
///         /// `'resp` lifetime for borrowed responses.
///         #[cfg(not(feature = "std"))]
///         fn to_string(u8) -> postcard_schema::max_len::MaxLenStr<'resp, 3>;
///
///         /// On a hosted machine we might not want to borrow our data
///         /// and heap-allocate the response instead. Notice that we don't
///         /// include the lifetime here because the response is owned rather
///         /// than borrowed.
///         ///
///         /// You can also use owned collections like `heapless::Vec<u32, N>`
///         /// on no-std and `std::vec::Vec<u32>` on the hosted machine.
///         #[cfg(feature = "std")]
///         fn to_string(u8) -> postcard_schema::max_len::MaxLenString<3>;
///
///         /// We can also borrow from the incoming message to get a borrowed
///         /// str out of the request, using the `'rqst` lifetime.
///         fn to_byte(postcard_schema::max_len::MaxLenStr<'rqst, 3>) -> u8;
///     }
/// }
/// ```
///
/// ## Serving
///
/// The generated `Server` trait has one required method per interface method.
/// It also provides a `serve_one` method that receives and serves at most one
/// request from a [`Backend`]:
///
/// ```rust,ignore
/// fn serve_one<B: Backend>(&mut self, backend: &mut B)
///     -> Result<Served, ServerIoError<<B::Io as Io>::Error>>;
/// ```
///
/// ## Responses that only serialize
///
/// A server's requests must deserialize and its responses must serialize. This
/// is checked where the interface is defined. A response type may only
/// serialize, like a borrow of the server's own data. A client then receives it
/// with a twin interface (with the same module name and schemas) whose response
/// type is owned.
///
/// This is useful when the server wants to respond with a borrowed value like
/// `&[T]` and the client can receive into a type like `Vec<T>`.
///
/// Calling the generated `Client` method of the serialize-only interface
/// fails to build:
///
/// ```rust,compile_fail,E0277
/// use postcard_schema::Schema;
/// use serde::Serialize;
/// use temperance::io::client::Backend;
///
/// #[derive(Serialize, Schema)]
/// pub struct Readings<'a> {
///     pub items: &'a [u32; 4],
/// }
///
/// temperance::interface! {
///     mod sensors {
///         fn readings(u8) -> Readings<'resp>;
///     }
/// }
///
/// fn call<B: Backend>(client: &mut B) {
///     use sensors::Client as _;
///     let _ = client.readings(&1);
/// }
/// # fn main() {}
/// ```
///
/// If you need the opposite: a client that has requests that can only be
/// serialized (e.g. a `&[T]` request), please open an issue. This was skipped
/// as servers are usually embedded systems (without alloc), and clients are
/// usually full-`std` systems. This might be possible to make symmetrical, but
/// I bailed because it required complicated changes I didn't need.
///
/// [`Backend`]: crate::io::server::Backend
#[macro_export]
macro_rules! interface {
    (
        $(#[doc = $mod_doc:literal])*
        mod $mod_name:ident {
            $(
                $(#[doc = $mthd_doc:literal])*
                $(#[cfg($mthd_cfg:meta)])*
                fn $mthd:ident($rqst_ty:ty) -> $resp_ty:ty;
            )*
        }
 ) => {
        #[doc = concat!("`", stringify!($mod_name), "` interface definition")]
        ///
        /// Generated interface definition. See the [`Server`] and [`Client`]
        /// traits for more information.
        ///
        #[doc = concat!("[`Server`]: ", stringify!($mod_name), "::Server")]
        #[doc = concat!("[`Client`]: ", stringify!($mod_name), "::Client")]
        pub mod $mod_name {
            #[allow(unused_imports)]
            use super::*;
            use $crate::{io::client::Backend, RequestRaw};

            /// The `methods` module contains metadata about each of the methods
            /// of an interface, and implementations of the `Method` trait.
            ///
            /// You don't usually need to use these items directly.
            pub mod methods {
                #[allow(unused_imports)]
                use super::*;

                $(
                    $(#[doc = $mthd_doc])*
                    $(#[cfg($mthd_cfg)])?
                    #[allow(non_camel_case_types)]
                    pub struct $mthd;

                    $(#[cfg($mthd_cfg)])?
                    impl $crate::interface::Method for $mthd {
                        type Request<'rqst> = $rqst_ty;
                        type Response<'resp> = $resp_ty;
                        const NAME: &'static str = concat!(stringify!($mod_name), "/", stringify!($mthd));
                    }
                )*
            }

            /// Calculated keys for all methods in this interface
            pub mod keys {
                #[allow(unused_imports)]
                use super::*;
                use $crate::__private::Key;

                /// All calculated [`Key`]s used for methods in this interface
                pub const ALL_KEYS: &[Key] = &[
                    $(
                        $(#[cfg($mthd_cfg)])?
                        <methods::$mthd as $crate::interface::Method>::KEY,
                    )*
                ];

                $crate::__assert_unique_v1!(
                    $mod_name,
                    [
                        $(
                            $(#[cfg($mthd_cfg)])?
                            <methods::$mthd as $crate::interface::Method>::KEY_V1,
                        )*
                    ]
                );
            }

            /// The `info` module contains metadata about the interface itself
            ///
            /// You don't usually need to use these items directly.
            pub mod info {
                #[allow(unused_imports)]
                use super::*;
                use $crate::interface::{MethodInfo, InterfaceInfo, Method};

                /// The name of this interface
                pub const NAME: &str = stringify!($mod_name);

                /// A list of [`MethodInfo`] for all methods of this interface
                const ALL_METHOD_INFOS: &[MethodInfo] = &[
                    $(
                        $(#[cfg($mthd_cfg)])?
                        <super::methods::$mthd as Method>::INFO,
                    )*
                ];

                /// Information about the interface, including the list of all methods
                /// and the max request/response body size (NOT including any headers!).
                pub const INTERFACE_INFO: InterfaceInfo = InterfaceInfo {
                    max_request_size: $crate::__private::rqst_body_max_buf_required(ALL_METHOD_INFOS),
                    max_response_size: $crate::__private::resp_body_max_buf_required(ALL_METHOD_INFOS),
                    methods: ALL_METHOD_INFOS,
                };
            }

            #[doc = concat!("The `", stringify!($mod_name), "` interface server trait")]
            pub trait Server<__Meta = ()> {
                // Generate all of the user-filled method declarations
                $(
                    $(#[doc = $mthd_doc])*
                    $(#[cfg($mthd_cfg)])?
                    fn $mthd<'rqst, 'resp>(&'resp mut self, rqst: $crate::Request<$rqst_ty, __Meta>) -> $resp_ty;
                )*

                /// This method is the prime dispatcher. It takes a processed header and raw body,
                /// and dispatches it to a method if there is a matching one.
                ///
                /// * `Break`: the key matched one of our methods. Contains the serialized
                ///   response, or the error that occurred while handling the request.
                /// * `Continue`: the key didn't match any of our methods. The untouched
                ///   `output` buffer is handed back, so the caller can offer the request to
                ///   another interface. This is used by [`compose_interfaces!`].
                ///
                /// [`compose_interfaces!`]: crate::compose_interfaces
                fn try_dispatch_one<'out>(
                    &mut self,
                    rqst_raw: &mut RequestRaw<'_, __Meta>,
                    output: &'out mut [u8],
                ) -> $crate::io::server::Dispatched<'out> {
                    // This block ensures that there are no key collisions in all methods
                    const _: () = assert!(
                        $crate::__private::all_unique(keys::ALL_KEYS),
                        concat!("key collision in interface `", stringify!($mod_name), "`"),
                    );
                    // no method may alias with the error key.
                    const _: () = assert!(
                        !$crate::__private::contains_key(keys::ALL_KEYS, $crate::wire::WireError::KEY),
                        concat!("a method of interface `", stringify!($mod_name), "` has the error key"),
                    );

                    // Dispatch based on the received key. We trampoline through a monomorphized
                    // version of the `process_method_request` function, which handles the
                    // common deserialize, process, serialize portion of the code. This is
                    // stamped out on a per-method basis.
                    //
                    // Keys are compared as `u64`s: matching on `Key` (a `[u8; 8]`)
                    // patterns can compile to a byte-wise decision tree, which is
                    // less performant at the time of writing. Using `match` instead
                    // of a list of `ifs` seems to make no code size difference.
                    // The header and body are found once, rather than in each arm.
                    let hedr = rqst_raw.hedr();
                    let body = rqst_raw.body();
                    let key = u64::from_le_bytes(hedr.key.to_bytes());
                    $(
                        $(#[cfg($mthd_cfg)])?
                        {
                            const KEY: u64 = u64::from_le_bytes(
                                <methods::$mthd as $crate::interface::Method>::KEY.to_bytes()
                            );
                            if key == KEY {
                                return ::core::ops::ControlFlow::Break(
                                    $crate::__private::process_method_request::<methods::$mthd, _, _>(
                                        hedr,
                                        body,
                                        rqst_raw.meta(),
                                        output,
                                        |rqst| <Self as Server<__Meta>>::$mthd(self, rqst)
                                    )
                                );
                            }
                        }
                    )*

                    // None of the keys matched, give the output buffer back.
                    ::core::ops::ControlFlow::Continue(output)
                }

                /// Like [`Server::try_dispatch_one`], but returns `Err(UnknownMethod)` if
                /// the key didn't match.
                fn dispatch_one<'out>(
                    &mut self,
                    rqst_raw: &mut RequestRaw<'_, __Meta>,
                    output: &'out mut [u8],
                ) -> Result<&'out [u8], $crate::ServerError> {
                    match self.try_dispatch_one(rqst_raw, output) {
                        ::core::ops::ControlFlow::Break(res) => res,
                        ::core::ops::ControlFlow::Continue(_) => Err($crate::ServerError::UnknownMethod),
                    }
                }

                /// Receives and serves (at most) one request from the backend
                ///
                /// The returned [`Served`] reports what was done with the request:
                ///
                /// * [`Served::Idle`]: no request was ready, nothing was sent.
                /// * [`Served::Responded`]: a request was dispatched, and its response sent.
                /// * [`Served::Rejected`]: a frame was received but could not be served; the
                ///   reason is returned as a [`ServerError`], and the client is sent a
                ///   [`WireError`].
                ///
                /// `Err` is only returned when the I/O exchange itself fails.
                ///
                /// [`Served`]: crate::io::server::Served
                /// [`Served::Idle`]: crate::io::server::Served::Idle
                /// [`Served::Responded`]: crate::io::server::Served::Responded
                /// [`Served::Rejected`]: crate::io::server::Served::Rejected
                /// [`ServerError`]: crate::io::server::ServerError
                /// [`WireError`]: crate::wire::WireError
                fn serve_one<B: $crate::io::server::Backend>(
                    &mut self,
                    backend: &mut B,
                ) -> Result<$crate::io::server::Served, $crate::io::server::ServerIoError<<B::Io as $crate::io::server::Io>::Error>>
                where
                    __Meta: $crate::io::server::FromMeta<<B::Io as $crate::io::server::Io>::Meta>,
                {
                    $crate::io::server::serve_one_with_dispatcher::<B, __Meta>(
                        backend,
                        |rqst_raw, resp_buf| self.dispatch_one(rqst_raw, resp_buf)
                    )
                }
            }

            #[doc = concat!("The `", stringify!($mod_name), "` client trait")]
            ///
            /// The `Client` trait is an extension trait that is implemented for
            /// all [`Backend`] implementations.
            pub trait Client: Backend {
                $(
                    $(#[doc = $mthd_doc])*
                    $(#[cfg($mthd_cfg)])?
                    #[allow(clippy::ptr_arg)]
                    fn $mthd<'rqst, 'resp>(&'resp mut self, rqst: &'rqst $rqst_ty)
                        -> Result<
                            $crate::Response<$resp_ty>,
                            $crate::io::client::BackendError<Self>
                        >
                    where
                        <methods::$mthd as $crate::interface::Method>::Request<'rqst>: $crate::__private::Serialize,
                        <methods::$mthd as $crate::interface::Method>::Response<'resp>: $crate::__private::Deserialize<'resp>,
                    {
                            self.send_then_receive_typed_frames::<methods::$mthd>(
                                rqst,
                            )
                        }
                )*
            }

            impl<T: Backend> Client for T {}
        }
    };
}

/// Macro to combine multiple interfaces into a single composite interface
///
/// Produces the same module structure as the [`interface!`] macro. This does
/// NOT include the `Client` trait, it is still necessary to pull individual
/// Client traits.
///
/// ## Example
///
/// ```rust
/// use temperance::{Request, Served, compose_interfaces, interface};
/// use temperance::io::server::Backend;
///
/// interface! {
///     mod math {
///         fn double(u32) -> u32;
///     }
/// }
///
/// interface! {
///     mod sign {
///         fn negate(i32) -> i32;
///     }
/// }
///
/// compose_interfaces! {
///     mod: both,
///     interfaces: [
///         crate::math,
///         crate::sign,
///     ]
/// }
///
/// struct ServerImpl;
///
/// impl math::Server for ServerImpl {
///     fn double(&mut self, rqst: Request<u32>) -> u32 {
///         *rqst.body * 2
///     }
/// }
///
/// impl sign::Server for ServerImpl {
///     fn negate(&mut self, rqst: Request<i32>) -> i32 {
///         -*rqst.body
///     }
/// }
///
/// // `ServerImpl` implements the `Server` traits of both interfaces, so it
/// // gets `both::Server` and serves requests for either one.
/// fn serve<B: Backend>(backend: &mut B) {
///     use both::Server as _;
///     match ServerImpl.serve_one(backend) {
///         Ok(Served::Rejected(e)) => println!("rejected: {e}"),
///         Ok(_) => {}
///         Err(e) => println!("error: {e:?}"),
///     }
/// }
///
/// fn main() {}
/// ```
#[macro_export]
macro_rules! compose_interfaces {
    (
        mod: $mod_name:ident,
        interfaces: [
            $(
                $($segment:ident)::+
            ),* $(,)?
        ]
    ) => {
        #[doc = concat!("`", stringify!($mod_name), "` composite interface definition")]
        pub mod $mod_name {
            /// Calculated keys for all methods in this interface
            pub mod keys {
                use $crate::__private::Key;
                use super::info::ALL_METHOD_INFOS;
                const LEN: usize = ALL_METHOD_INFOS.len();
                /// All calculated [`Key`]s used for methods in this interface
                pub const ALL_KEYS: &[Key] = &$crate::__private::extract_keys::<LEN>(ALL_METHOD_INFOS);
            }

            /// The `info` module contains metadata about the interface itself
            ///
            /// You don't usually need to use these items directly.
            pub mod info {
                #[allow(unused_imports)]
                use super::*;
                use $crate::interface::{MethodInfo, InterfaceInfo};

                /// The name of this interface
                pub const NAME: &str = stringify!($mod_name);

                /// A list of [`MethodInfo`] for all methods of this interface
                pub const ALL_METHOD_INFOS: &[MethodInfo] = {
                    const SETS: &[&[MethodInfo]] = &[
                        $(
                            $($segment)::+::info::INTERFACE_INFO.methods,
                        )*
                    ];
                    const N: usize = $crate::__private::total_len(SETS);
                    const ARR: [MethodInfo; N] = $crate::__private::flatten(SETS);
                    &ARR
                };

                /// Information about the interface, including the list of all methods
                /// and the max request/response body size (NOT including any headers!).
                pub const INTERFACE_INFO: InterfaceInfo = InterfaceInfo {
                    max_request_size: $crate::__private::rqst_body_max_buf_required(ALL_METHOD_INFOS),
                    max_response_size: $crate::__private::resp_body_max_buf_required(ALL_METHOD_INFOS),
                    methods: ALL_METHOD_INFOS,
                };
            }

            #[doc = concat!("The `", stringify!($mod_name), "` composite interface server trait")]
            pub trait Server<__Meta = ()> {
                /// Dispatches to the first composed interface with a matching method
                ///
                /// Returns `Continue` with the untouched `output` buffer if the key
                /// didn't match a method of any of the composed interfaces.
                fn try_dispatch_one<'out>(
                    &mut self,
                    rqst_raw: &mut $crate::RequestRaw<'_, __Meta>,
                    output: &'out mut [u8],
                ) -> $crate::io::server::Dispatched<'out>;

                /// Like [`Server::try_dispatch_one`], but returns `Err(UnknownMethod)` if
                /// the key didn't match.
                fn dispatch_one<'out>(
                    &mut self,
                    rqst_raw: &mut $crate::RequestRaw<'_, __Meta>,
                    output: &'out mut [u8],
                ) -> Result<&'out [u8], $crate::ServerError> {
                    match self.try_dispatch_one(rqst_raw, output) {
                        ::core::ops::ControlFlow::Break(res) => res,
                        ::core::ops::ControlFlow::Continue(_) => Err($crate::ServerError::UnknownMethod),
                    }
                }

                /// Receives and serves (at most) one request from the backend
                ///
                /// The returned [`Served`] reports what was done with the request:
                ///
                /// * [`Served::Idle`]: no request was ready, nothing was sent.
                /// * [`Served::Responded`]: a request was dispatched, and its response sent.
                /// * [`Served::Rejected`]: a frame was received but could not be served; the
                ///   reason is returned as a [`ServerError`], and the client is sent a
                ///   [`WireError`].
                ///
                /// `Err` is only returned when the I/O exchange itself fails.
                ///
                /// [`Served`]: crate::io::server::Served
                /// [`Served::Idle`]: crate::io::server::Served::Idle
                /// [`Served::Responded`]: crate::io::server::Served::Responded
                /// [`Served::Rejected`]: crate::io::server::Served::Rejected
                /// [`ServerError`]: crate::io::server::ServerError
                /// [`WireError`]: crate::wire::WireError
                fn serve_one<B: $crate::io::server::Backend>(
                    &mut self,
                    backend: &mut B,
                ) -> Result<$crate::io::server::Served, $crate::io::server::ServerIoError<<B::Io as $crate::io::server::Io>::Error>>
                where
                    __Meta: $crate::io::server::FromMeta<<B::Io as $crate::io::server::Io>::Meta>,
                {
                    $crate::io::server::serve_one_with_dispatcher::<B, __Meta>(
                        backend,
                        |rqst_raw, resp_buf| self.dispatch_one(rqst_raw, resp_buf)
                    )
                }
            }

            // This blanket impl only covers types that implement the `Server`
            // traits of all the composed interfaces. A server that serves some
            // interfaces itself and forwards the rest to other servers
            // uses `route_interfaces!` instead.
            impl<T, __Meta> Server<__Meta> for T
            where
                $(T: $($segment)::+::Server<__Meta>,)*
            {
                fn try_dispatch_one<'out>(
                    &mut self,
                    rqst_raw: &mut $crate::RequestRaw<'_, __Meta>,
                    output: &'out mut [u8],
                ) -> $crate::io::server::Dispatched<'out> {
                    // Check all the merged keys to make sure that none of the composed
                    // methods have a collision
                    const _: () = assert!(
                        $crate::__private::all_unique(keys::ALL_KEYS),
                        concat!("key collision in composite interface `", stringify!($mod_name), "`"),
                    );
                    const _: () = assert!(
                        !$crate::__private::contains_key(keys::ALL_KEYS, $crate::wire::WireError::KEY),
                        concat!("a method of composite interface `", stringify!($mod_name), "` has the error key"),
                    );

                    $(
                        // All keys are unique, so we don't pre-check whether a sub-interface
                        // can handle a request. We give it to each sub-interface in turn until one
                        // handles it or none are left.
                        //
                        // A sub-interface that doesn't handle the request hands the output buffer
                        // back to us by value. Checking the result of a plain `dispatch_one` for
                        // `UnknownMethod` instead would keep `output` borrowed on the fallthrough
                        // path too, which is NLL problem case #3:
                        // https://rust-lang.github.io/rfcs/2094-nll.html#problem-case-3-conditional-control-flow-across-functions
                        // Revisit this once Polonius lands someday.
                        let output = match <Self as $($segment)::+::Server<__Meta>>::try_dispatch_one(self, rqst_raw, output) {
                            ::core::ops::ControlFlow::Break(res) => return ::core::ops::ControlFlow::Break(res),
                            ::core::ops::ControlFlow::Continue(output) => output,
                        };
                    )*

                    ::core::ops::ControlFlow::Continue(output)
                }
            }
        }
    };
}

/// Macro to serve several interfaces from one server, serving some locally and
/// forwarding the rest to other servers.
///
/// Like [`compose_interfaces!`], this produces an interface module with `keys`,
/// `info` and a `Server` trait covering the methods of all routes. `Server` is
/// implemented for `server` only. Each route declares how its
/// interface should be served:
///
/// * `local`: `server` implements the interface's `Server` trait.
/// * `proxy(field)`: requests are forwarded over `server.field` and the
///   other server's response is sent back. The field is a [`ProxyLink`] around
///   a client [`Io`].
///
/// If the `local` routes use a request's metadata, then they all have to
/// implement `Server<M>` for the same `M`, which is given as `meta: M` after
/// `server`. Forwarded requests don't include the original metadata.
///
/// ## Example
///
/// ```rust
/// use temperance::{ProxyLink, Request, interface, route_interfaces};
/// use temperance::io::client::Io;
///
/// interface! {
///     mod a {
///         fn one(u32) -> u32;
///     }
/// }
///
/// interface! {
///     mod b {
///         fn two(u32) -> u32;
///     }
/// }
///
/// struct Gateway<L> {
///     b_link: ProxyLink<L>,
/// }
///
/// impl<L> a::Server for Gateway<L> {
///     fn one(&mut self, rqst: Request<u32>) -> u32 {
///         *rqst.body
///     }
/// }
///
/// struct Link;
/// impl Io for Link {
///     type Error = ();
///     fn send_then_receive_raw_frames(&mut self, _: &[u8], _: &mut [u8], _: Option<usize>)
///         -> Result<usize, ()> { Err(()) }
///     fn receive_raw_frame(&mut self, _: &mut [u8], _: Option<usize>)
///         -> Result<Option<usize>, ()> { Ok(None) }
/// }
///
/// route_interfaces! {
///     mod: gateway,
///     server: Gateway<Link>,
///     routes: [
///         crate::a => local,
///         crate::b => proxy(b_link),
///     ]
/// }
///
/// fn main() {}
/// ```
///
/// Routing the same interface twice is a key collision, and fails to build:
///
/// ```rust,compile_fail
/// use temperance::{ProxyLink, Request, interface, route_interfaces};
/// use temperance::io::client::Io;
///
/// interface! {
///     mod a {
///         fn one(u32) -> u32;
///     }
/// }
///
/// struct Gateway<L> {
///     a_link: ProxyLink<L>,
/// }
///
/// impl<L> a::Server for Gateway<L> {
///     fn one(&mut self, rqst: Request<u32>) -> u32 {
///         *rqst.body
///     }
/// }
///
/// struct Link;
/// impl Io for Link {
///     type Error = ();
///     fn send_then_receive_raw_frames(&mut self, _: &[u8], _: &mut [u8], _: Option<usize>)
///         -> Result<usize, ()> { Err(()) }
///     fn receive_raw_frame(&mut self, _: &mut [u8], _: Option<usize>)
///         -> Result<Option<usize>, ()> { Ok(None) }
/// }
///
/// route_interfaces! {
///     mod: gateway,
///     server: Gateway<Link>,
///     routes: [
///         crate::a => local,
///         crate::a => proxy(a_link),
///     ]
/// }
///
/// fn main() {}
/// ```
///
/// [`compose_interfaces!`]: crate::compose_interfaces
/// [`Io`]: crate::io::client::Io
/// [`ProxyLink`]: crate::io::proxy::ProxyLink
#[macro_export]
macro_rules! route_interfaces {
    (
        mod: $mod_name:ident,
        server: $server:ty,
        meta: $meta:ty,
        routes: [
            $(
                $($segment:ident)::+ => $kind:ident $(($field:ident))?
            ),* $(,)?
        ]
    ) => {
        #[doc = concat!("`", stringify!($mod_name), "` routed interface definition")]
        pub mod $mod_name {
            /// Calculated keys for all methods in this interface
            pub mod keys {
                use $crate::__private::Key;
                use super::info::ALL_METHOD_INFOS;
                const LEN: usize = ALL_METHOD_INFOS.len();
                /// All calculated [`Key`]s used for methods in this interface
                pub const ALL_KEYS: &[Key] = &$crate::__private::extract_keys::<LEN>(ALL_METHOD_INFOS);
            }

            /// The `info` module contains metadata about the interface itself
            ///
            /// You don't usually need to use these items directly.
            pub mod info {
                #[allow(unused_imports)]
                use super::*;
                use $crate::interface::{MethodInfo, InterfaceInfo};

                /// The name of this interface
                pub const NAME: &str = stringify!($mod_name);

                /// A list of [`MethodInfo`] for all methods of this interface
                pub const ALL_METHOD_INFOS: &[MethodInfo] = {
                    const SETS: &[&[MethodInfo]] = &[
                        $(
                            $($segment)::+::info::INTERFACE_INFO.methods,
                        )*
                    ];
                    const N: usize = $crate::__private::total_len(SETS);
                    const ARR: [MethodInfo; N] = $crate::__private::flatten(SETS);
                    &ARR
                };

                /// Information about the interface, including the list of all methods
                /// and the max request/response body size (NOT including any headers!).
                pub const INTERFACE_INFO: InterfaceInfo = InterfaceInfo {
                    max_request_size: $crate::__private::rqst_body_max_buf_required(ALL_METHOD_INFOS),
                    max_response_size: $crate::__private::resp_body_max_buf_required(ALL_METHOD_INFOS),
                    methods: ALL_METHOD_INFOS,
                };
            }

            /// Serves each route of this interface, either locally or by forwarding
            pub trait Server<__Meta = ()> {
                /// Offers the request to each route in turn, in the order they were listed
                ///
                /// Returns `Continue` with the untouched `output` buffer if the key didn't
                /// match a method of any route.
                fn try_dispatch_one<'out>(
                    &mut self,
                    rqst_raw: &mut $crate::RequestRaw<'_, __Meta>,
                    output: &'out mut [u8],
                ) -> $crate::io::server::Dispatched<'out>;

                /// Like [`Server::try_dispatch_one`], but returns `Err(UnknownMethod)` if
                /// the key didn't match.
                fn dispatch_one<'out>(
                    &mut self,
                    rqst_raw: &mut $crate::RequestRaw<'_, __Meta>,
                    output: &'out mut [u8],
                ) -> Result<&'out [u8], $crate::ServerError> {
                    match self.try_dispatch_one(rqst_raw, output) {
                        ::core::ops::ControlFlow::Break(res) => res,
                        ::core::ops::ControlFlow::Continue(_) => Err($crate::ServerError::UnknownMethod),
                    }
                }

                /// Receives and serves (at most) one request from the backend
                ///
                /// The returned [`Served`] reports what was done with the request:
                ///
                /// * [`Served::Idle`]: no request was ready, nothing was sent.
                /// * [`Served::Responded`]: a request was dispatched, and its response sent.
                /// * [`Served::Rejected`]: a frame was received but could not be served; the
                ///   reason is returned as a [`ServerError`], and the client is sent a
                ///   [`WireError`].
                ///
                /// A request that fails to forward is [`Served::Rejected`] with a
                /// [`ServerError::Proxy`].
                ///
                /// `Err` is only returned when the I/O exchange itself fails.
                ///
                /// [`Served`]: crate::io::server::Served
                /// [`Served::Idle`]: crate::io::server::Served::Idle
                /// [`Served::Responded`]: crate::io::server::Served::Responded
                /// [`Served::Rejected`]: crate::io::server::Served::Rejected
                /// [`ServerError`]: crate::io::server::ServerError
                /// [`ServerError::Proxy`]: crate::io::server::ServerError::Proxy
                /// [`WireError`]: crate::wire::WireError
                fn serve_one<B: $crate::io::server::Backend>(
                    &mut self,
                    backend: &mut B,
                ) -> Result<$crate::io::server::Served, $crate::io::server::ServerIoError<<B::Io as $crate::io::server::Io>::Error>>
                where
                    __Meta: $crate::io::server::FromMeta<<B::Io as $crate::io::server::Io>::Meta>,
                {
                    $crate::io::server::serve_one_with_dispatcher::<B, __Meta>(
                        backend,
                        |rqst_raw, resp_buf| self.dispatch_one(rqst_raw, resp_buf)
                    )
                }
            }
        }

        impl $mod_name::Server<$meta> for $server {
            fn try_dispatch_one<'out>(
                &mut self,
                rqst_raw: &mut $crate::RequestRaw<'_, $meta>,
                output: &'out mut [u8],
            ) -> $crate::io::server::Dispatched<'out> {
                const _: () = assert!(
                    $crate::__private::all_unique($mod_name::keys::ALL_KEYS),
                    concat!("key collision in routed interface `", stringify!($mod_name), "`"),
                );
                const _: () = assert!(
                    !$crate::__private::contains_key($mod_name::keys::ALL_KEYS, $crate::wire::WireError::KEY),
                    concat!("a method of routed interface `", stringify!($mod_name), "` has the error key"),
                );

                // The `@route` arms are a separate expansion, so hygiene keeps
                // them from naming this function's `self`, `rqst_raw` and
                // `output`. They're passed in instead. Each route hands
                // `output`
                // back on `Continue` as in `compose_interfaces!`.
                $(
                    let output = match $crate::route_interfaces!(
                        @route self, rqst_raw, output, [$($segment)::+] $kind $(($field))?
                    ) {
                        ::core::ops::ControlFlow::Break(res) => return ::core::ops::ControlFlow::Break(res),
                        ::core::ops::ControlFlow::Continue(output) => output,
                    };
                )*

                ::core::ops::ControlFlow::Continue(output)
            }
        }
    };

    // `meta` defaults to `()` if it's not given
    (
        mod: $mod_name:ident,
        server: $server:ty,
        routes: $routes:tt
    ) => {
        $crate::route_interfaces! {
            mod: $mod_name,
            server: $server,
            meta: (),
            routes: $routes
        }
    };

    (@route $self:ident, $rqst:ident, $out:ident, [$($segment:ident)::+] local) => {
        <Self as $($segment)::+::Server<_>>::try_dispatch_one($self, $rqst, $out)
    };

    (@route $self:ident, $rqst:ident, $out:ident, [$($segment:ident)::+] proxy($field:ident)) => {
        $crate::__private::try_forward(
            &mut $self.$field,
            const {
                &$crate::__private::method_limits::<
                    { $($segment)::+::info::INTERFACE_INFO.methods.len() }
                >(&$($segment)::+::info::INTERFACE_INFO)
            },
            $rqst,
            $out,
        )
    };

    (@route $self:ident, $rqst:ident, $out:ident, [$($segment:ident)::+] $($other:tt)*) => {
        compile_error!(concat!(
            "unknown route for `", stringify!($($segment)::+),
            "`, expected `local` or `proxy(field)`",
        ))
    };
}

/// Defines a `static` containing a flat form of a given interface
///
/// The first form defines a [`FlatInterface`]: the de-duplicated names and
/// schemas of all methods of the interface with no references. This makes it
/// suitable for placing in a non-loaded (debug only) linker section to be
/// read out of the binary by a debugger. See the [`flat`] module for more
/// details.
///
/// The second form defines the flat bytes: the postcard encoding of that
/// [`FlatInterface`], as a `[u8; N]` with `N` inferred. It's written as `[u8; _]`.
///
/// Attributes like `#[used]` or `#[unsafe(link_section = "...")]` are
/// applied to the `static`.
///
/// ```rust
/// use temperance::{interface, flat_interface};
///
/// interface! {
///     mod example {
///         fn method(u32) -> Option<u64>;
///     }
/// }
///
/// flat_interface! {
///     #[used]
///     static EXAMPLE_SCHEMA = example;
/// }
///
/// flat_interface! {
///     static EXAMPLE_BYTES: [u8; _] = bytes(example);
/// }
///
/// assert_eq!(EXAMPLE_SCHEMA.methods.len(), 1);
/// assert_eq!(EXAMPLE_BYTES.len(), EXAMPLE_SCHEMA.encoded_len());
/// ```
///
/// [`FlatInterface`]: crate::flat::FlatInterface
/// [`flat`]: crate::flat
#[macro_export]
macro_rules! flat_interface {
    (
        $(#[$attr:meta])*
        $vis:vis static $name:ident = $($segment:ident)::+;
    ) => {
        $crate::__flat_interface_consts!($name, $($segment)::+);

        $(#[$attr])*
        $vis static $name: $crate::__flat_interface_type!($name) = $name::FLAT;
    };
    (
        $(#[$attr:meta])*
        $vis:vis static $name:ident: [u8; _] = bytes($($segment:ident)::+);
    ) => {
        $crate::__flat_interface_consts!($name, $($segment)::+);

        $(#[$attr])*
        $vis static $name: [u8; $name::FLAT.encoded_len()] = $name::FLAT.to_bytes();
    };
}

/// The helper struct of [`flat_interface!`]
///
/// Building a `FlatInterface` takes several const passes, and each const
/// generic argument is evaluated separately. To only evaluate each pass once,
/// the results are kept in associated consts of a helper struct. A braced struct
/// is only in the type namespace, so it can share the static's name without
/// conflicting with it.
///
/// `impl_schema_table!` adds the table to the same struct, as
/// `SCHEMA_TABLE` and `SCHEMA_INPUTS`.
#[doc(hidden)]
#[macro_export]
macro_rules! __flat_interface_consts {
    ($name:ident, $($segment:ident)::+) => {
        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        struct $name {}

        impl $name {
            const NAME: &'static str = $($segment)::+::info::NAME;
            const INFO: $crate::interface::InterfaceInfo = $($segment)::+::info::INTERFACE_INFO;
            const METHODS: usize = $name::INFO.methods.len();
            const NAMES: usize = $crate::__private::flat_names_len($name::NAME, &$name::INFO);
            const SCHEMAS: [&'static $crate::__private::DataModelType; 2 * $name::METHODS] =
                $crate::__private::flat_schemas(&$name::INFO);
            const FLAT: $crate::__flat_interface_type!($name) = $crate::flat::FlatInterface::new(
                $name::NAME,
                &$name::INFO,
                &$name::SCHEMA_TABLE,
                &$name::SCHEMA_INPUTS,
            );
        }

        $crate::__private::impl_schema_table!($name, schemas = &$name::SCHEMAS);
    };
}

/// The type of the `FlatInterface` in the helper struct of [`flat_interface!`]
#[doc(hidden)]
#[macro_export]
macro_rules! __flat_interface_type {
    ($name:ident) => {
        $crate::flat::FlatInterface<
            { $name::METHODS },
            { $name::NAMES },
            $crate::__private::schema_table_type!($name),
        >
    };
}

/// Defines a buffer type for a given interface
///
/// This defines a struct with two fields that are `[u8; N]` arrays that are of
/// sufficient size to hold the largest single request and largest single
/// response for the given interface, including headers.
///
/// This generated struct also implements the [`Storage`](crate::io::Storage)
/// trait.
///
/// ```rust
/// use temperance::{interface, autobuffer};
///
/// interface! {
///     mod example {
///         fn method(u32) -> u64;
///     }
/// }
///
/// autobuffer!(ApiBufs, example);
///
/// let bufs = ApiBufs::new();
/// assert_eq!(core::mem::size_of_val(&bufs.rqst_buf), 17);
/// assert_eq!(core::mem::size_of_val(&bufs.resp_buf), 22);
/// ```
#[macro_export]
macro_rules! autobuffer {
    ($name:ident, $($segment:ident)::+) => {
        #[doc = concat!("Automatically sized buffers for the `", stringify!($($segment)::+), "` interface")]
        pub struct $name {
            /// Room for the largest request frame including its header
            pub rqst_buf: [u8; Self::_RQST_SIZE],
            /// Room for the largest response frame including its header
            pub resp_buf: [u8; Self::_RESP_SIZE],
        }

        impl $name {
            const _HDR_SIZE: usize = $crate::wire::HEADER_LEN;
            const _RQST_BODY_SIZE: usize = $($segment)::+::info::INTERFACE_INFO.max_request_size
                .expect("Unable to automatically size buffer. \
                    One or more request types don't have a max size.");
            const _RESP_BODY_SIZE: usize = $($segment)::+::info::INTERFACE_INFO.max_response_size
                .expect("Unable to automatically size buffer. \
                    One or more response types don't have a max size.");
            const _RQST_SIZE: usize = Self::_HDR_SIZE + Self::_RQST_BODY_SIZE;
            const _RESP_SIZE: usize = Self::_HDR_SIZE + Self::_RESP_BODY_SIZE;

            /// Returns zeroed buffers
            pub const fn new() -> Self {
                Self {
                    rqst_buf: [0u8; Self::_RQST_SIZE],
                    resp_buf: [0u8; Self::_RESP_SIZE],
                }
            }
        }

        impl $crate::io::Storage for $name {
            fn buffers(&mut self) -> $crate::io::StorageView<'_> {
                let Self { rqst_buf, resp_buf } = self;
                $crate::io::StorageView { rqst_buf, resp_buf }
            }
        }
    };
}

/// Asserts at compile time that an interface's [`WireVersion::V1`] keys are
/// unique, with the `legacy-keys` feature. Does nothing without it.
///
/// Also asserts that none of them is the V1 error key,
/// [`WireError::KEY_V1`](crate::wire::WireError::KEY_V1).
///
/// A `legacy-keys` client could otherwise send a new method's v1 key to an old
/// server that uses the same v1 key for a different method. This is a macro
/// rather than a function so that the `cfg` is checked against
/// `temperance`'s features instead of those of the crate using `interface!`.
///
/// [`WireVersion::V1`]: crate::wire::WireVersion::V1
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "legacy-keys")]
macro_rules! __assert_unique_v1 {
    ($name:ident, $keys:tt) => {
        const _: () = assert!(
            $crate::__private::all_unique(&$keys),
            concat!("V1 key collision in interface `", stringify!($name), "`"),
        );
        const _: () = assert!(
            !$crate::__private::contains_key(&$keys, $crate::wire::WireError::KEY_V1),
            concat!(
                "a method of interface `",
                stringify!($name),
                "` has the V1 error key"
            ),
        );
    };
}

/// See the `legacy-keys` version
#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "legacy-keys"))]
macro_rules! __assert_unique_v1 {
    ($name:ident, $keys:tt) => {};
}
