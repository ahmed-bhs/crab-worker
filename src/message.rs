/// A Rust type for one Symfony message class.
///
/// ```
/// use crab_worker::Message;
/// use serde::Deserialize;
///
/// /// App\Message\Sum on the PHP side.
/// #[derive(Deserialize)]
/// struct Sum {
///     a: i64,
///     b: i64,
/// }
///
/// impl Message for Sum {
///     const TYPE: &'static str = r"App\Message\Sum";
/// }
/// ```
///
/// Then `Consumer::route(handler)` finds the class from the handler's argument type, and
/// [`Sender::send`](crate::Sender::send) sends it to Symfony (with `Serialize`).
pub trait Message: Send + 'static {
    /// The PHP class, as in Symfony's routing: `App\Message\Sum`.
    const TYPE: &'static str;
}
