//! Common Library used by spel-katalog and arkiv-katalog.
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "ipc")]
#[cfg_attr(docsrs, doc(feature =  "ipc"))]
#[doc(inline)]
pub use ::katalog_lib_ipc as ipc;
#[cfg(feature = "label")]
#[cfg_attr(docsrs, doc(feature =  "label"))]
#[doc(inline)]
pub use ::katalog_lib_label as label;
#[cfg(feature = "timeout")]
#[cfg_attr(docsrs, doc(feature =  "timeout"))]
#[doc(inline)]
pub use ::katalog_lib_timeout as timeout;
#[cfg(feature = "unsync")]
#[cfg_attr(docsrs, doc(feature =  "unsync"))]
#[doc(inline)]
pub use ::katalog_lib_unsync as unsync;
