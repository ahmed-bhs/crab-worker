//! One struct per PHP message class routed to the Rust transport.
//!
//! Fields mirror the PHP class's properties, as Symfony's serializer writes them to JSON.

use crab_worker::Message;
use serde::{Deserialize, Serialize};

/// `App\Message\Sum`
///
/// ```php
/// final class Sum
/// {
///     public function __construct(public int $a, public int $b) {}
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sum {
    pub a: i64,
    pub b: i64,
}

impl Message for Sum {
    const TYPE: &'static str = r"App\Message\Sum";
}

/// `App\Message\SumComputed`, sent back to Symfony: a PHP handler saves it with Doctrine.
///
/// ```php
/// final class SumComputed
/// {
///     public function __construct(public int $total) {}
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SumComputed {
    pub total: i64,
}

impl Message for SumComputed {
    const TYPE: &'static str = r"App\Message\SumComputed";
}

/// `App\Message\OrderPlaced`
///
/// ```php
/// final class OrderPlaced
/// {
///     public function __construct(public int $orderId) {}
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderPlaced {
    pub order_id: i64,
}

impl Message for OrderPlaced {
    const TYPE: &'static str = r"App\Message\OrderPlaced";
}
