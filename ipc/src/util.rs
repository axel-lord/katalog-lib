//! Utility functions for creating and parsing messages.

// use ::bytes::{Bytes, BytesMut};
//
// /// Key could not be extracted from message.
// #[derive(Debug, ::thiserror::Error)]
// pub enum KeyExtractionError {
//     /// The message was too short to extract the integer describing the
//     /// size of the key.
//     #[error(
//     "message not large enough to extract key size, required {}b, available {}b",
//     size_of::<KeySize>(),
//     available_size,
// )]
//     SizeExtraction {
//         /// Amount of bytes available for the key.
//         available_size: usize,
//     },
//     /// The message was shorter than the expected size of the key.
//     #[error(
//         "message not large enough to extract key size, required {}b, available {}b",
//         required_size,
//         available_size
//     )]
//     KeyExtraction {
//         /// How many bytes were available for the key.
//         available_size: usize,
//         /// How many bytes the key required.
//         required_size: usize,
//     },
// }
//
// /// Integer type used for key size.
// pub type KeySize = u16;
//
// /// Integer used for message size.
// pub type MessageSize = u64;
//
// /// From a message prefixed by the key, extract
// /// the key and remaining message.
// ///
// /// Returns a `key`, `message` tuple if successfull.
// ///
// /// # Errors
// /// If `full_message` is too short to extract either the size of the
// /// key, or the key itself.
// pub fn extract_key_message(full_message: Bytes) -> Result<(Bytes, Bytes), KeyExtractionError> {
//     let Some((key, message)) = full_message.split_first_chunk() else {
//         return Err(KeyExtractionError::SizeExtraction {
//             available_size: full_message.len(),
//         });
//     };
//     let key_size = KeySize::from_le_bytes(*key);
//     let Some((key, message)) = message.split_at_checked(key_size.into()) else {
//         return Err(KeyExtractionError::KeyExtraction {
//             available_size: message.len(),
//             required_size: key_size.into(),
//         });
//     };
//
//     Ok((full_message.slice_ref(key), full_message.slice_ref(message)))
// }
//
// /// Error returned when trying to create a message
// /// with a key of a dissallowed size.
// #[derive(Debug, ::thiserror::Error)]
// pub enum KeySizeError {
//     /// Key was too large.
//     #[error("key of size {size} is too large, maximum size is {}", size_of::<KeySize>())]
//     TooLarge {
//         /// Size of the key.
//         size: usize,
//     },
// }
//
// /// Create an initial message with a key prefixed.
// ///
// /// # Errors
// /// If the key is too long.
// pub fn message_with_key(key: &[u8]) -> Result<BytesMut, KeySizeError> {
//     let mut message = BytesMut::new();
//     let size = key.len();
//     let Ok(size) = KeySize::try_from(size) else {
//         return Err(KeySizeError::TooLarge { size });
//     };
//     message.extend_from_slice(&size.to_le_bytes());
//     message.extend_from_slice(key);
//
//     Ok(message)
// }
