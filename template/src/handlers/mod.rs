//! One file per handler, like `src/MessageHandler/` in Symfony.

mod order_placed;
mod sum;

pub use order_placed::order_placed;
pub use sum::sum;
