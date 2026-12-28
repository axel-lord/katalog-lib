//! Common Library used by spel-katalog and arkiv-katalog.

#[cfg(feature = "ipc")]
#[doc(inline)]
pub use ::katalog_lib_ipc as ipc;
#[cfg(feature = "label")]
#[doc(inline)]
pub use ::katalog_lib_label as label;
#[cfg(feature = "timeout")]
#[doc(inline)]
pub use ::katalog_lib_timeout as timeout;
#[cfg(feature = "unsync")]
#[doc(inline)]
pub use ::katalog_lib_unsync as unsync;
