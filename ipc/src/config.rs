//! Implementation of [Config]
//!

use ::core::time::Duration;

use crate::util::MessageSize;

/// Ipc configuration, contains message size limits, timeouts, and interrupt periods.
#[derive(Debug, Clone)]
pub struct Config {
    /// Period between interrupts when reading from stream.
    pub read_interrupt: Duration,
    /// Period between interrupts when writing to stream.
    pub write_interrupt: Duration,
    /// Period between interrupts when receiving outgoing messages.
    pub receive_interrupt: Duration,
    /// Timeout when writing to stream after which the stream is considered abandoned.
    pub write_timeout: Duration,
    /// Timeout when reading from a stream after which the stream is considered abandoned.
    /// Write end should ping the stream at a lower rate (write_interrupt) to avoid this
    /// when nothing is sent.
    pub read_timeout: Duration,
    /// Max received message size in bytes.
    pub max_received_size: MessageSize,
    /// Max sent message size in bytes.
    pub max_sent_size: MessageSize,
    /// How many attempts will be made to connect to a listener.
    pub connection_attempts: u32,
    /// Base delay between connection attempts, will be multiplied by the attempt count.
    pub connection_attempt_delay: Duration,
    /// Wait time between checks of file link count.
    pub nlink_check_sleep: Duration,
}

impl Config {
    /// Create a new config with default values.
    pub const fn new() -> Self {
        Self {
            read_interrupt: Duration::from_millis(50),
            write_interrupt: Duration::from_millis(50),
            receive_interrupt: Duration::from_millis(50),
            write_timeout: Duration::from_secs(150),
            read_timeout: Duration::from_secs(150),
            max_received_size: 4_294_967_295,
            max_sent_size: 4_294_967_295,
            connection_attempts: 7,
            connection_attempt_delay: Duration::from_millis(30),
            nlink_check_sleep: Duration::from_millis(150),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::new()
    }
}
