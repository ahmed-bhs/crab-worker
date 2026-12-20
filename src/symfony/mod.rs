//! Symfony Messenger's transports, read and written as Symfony does.
//!
//! The DSN is the one in Symfony's `.env`: `doctrine://`, `amqp://` or `redis://`. Messages are
//! JSON from `messenger.transport.symfony_serializer`, the PHP class in the `type` header.

#[cfg(feature = "amqp")]
pub mod amqp;
#[cfg(feature = "postgres")]
pub mod doctrine;
#[cfg(feature = "redis")]
pub mod redis;
