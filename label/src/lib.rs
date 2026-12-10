//! Create types labeling other types.
//!
//! The intended usecase is serialization and deserizlization.

/// Label target with a constant.
pub trait Label<L> {
    /// Labeled type.
    type Target;

    /// Label to attach.
    const LABEL: L;
}

/// Create a type labeling another type.
///
/// ```
/// # #[macro_use] extern crate katalog_lib_label; fn main() {
/// # use katalog_lib_label::Label;
/// label!{
///     /// Assign label to i32.
///     pub IntSigned32("integer.signed.32") => i32
/// }
///
/// assert_eq!(IntSigned32::LABEL, "integer.signed.32")
/// # }
/// ```
#[macro_export]
macro_rules! label {
    ($(#[doc = $doc:expr])* $vis:vis $ident:ident($label:literal) => $target:ty) => {
        $(#[doc = $doc])*
        #[derive(
            Debug, Clone, Copy, PartialEq,
            Eq, PartialOrd, Ord, Hash
        )]
        $vis enum $ident {}

        impl<'a> $crate::Label<&'a str> for $ident {
            type Target = $target;
            const LABEL: &'a str = $label;
        }

    };
}

