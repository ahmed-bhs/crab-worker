//! The contract with PHP: each fixture is a message as PHP sent it, saved with
//! `make fixtures` (crab-worker peek --save tests/fixtures). When a PHP class changes, save the
//! messages again: these tests say which Rust struct is behind.

use crab_worker::testing::assert_decodes;
use worker::messages::{OrderPlaced, Sum};

#[test]
fn sum() {
    let _: Sum = assert_decodes(include_str!("fixtures/App.Message.Sum.json"));
}

#[test]
fn order_placed() {
    let _: OrderPlaced = assert_decodes(include_str!("fixtures/App.Message.OrderPlaced.json"));
}
