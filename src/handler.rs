use std::fmt;

pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// What a handler returns.
pub type HandlerResult = Result<(), HandlerError>;

/// Why a handler failed, and so what happens to the message.
///
/// Any error converts into [`HandlerError::Retry`], so `?` works in handlers. Return
/// [`HandlerError::reject`] for a message that will never succeed.
#[derive(Debug)]
pub enum HandlerError {
    /// Temporary failure: the message is delivered again, following the consumer's retry policy.
    Retry(BoxError),
    /// Permanent failure: the message is removed, as Symfony does on reject.
    Reject(BoxError),
}

impl HandlerError {
    pub fn retry(error: impl Into<BoxError>) -> Self {
        Self::Retry(error.into())
    }

    pub fn reject(error: impl Into<BoxError>) -> Self {
        Self::Reject(error.into())
    }
}

// HandlerError does not implement std::error::Error on purpose: it would make this blanket
// conversion overlap with `From<T> for T`.
impl<E: Into<BoxError>> From<E> for HandlerError {
    fn from(error: E) -> Self {
        Self::Retry(error.into())
    }
}

impl fmt::Display for HandlerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Retry(error) => write!(f, "{error} (will be retried)"),
            Self::Reject(error) => write!(f, "{error} (rejected, never retried)"),
        }
    }
}
