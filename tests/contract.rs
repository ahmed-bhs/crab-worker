//! `testing::assert_decodes`: the contract between a PHP class and its Rust struct.

use crab_worker::testing::assert_decodes;
use serde::Deserialize;

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct SendInvoice {
    order_id: i64,
    email: String,
}

#[test]
fn passes_when_rust_reads_every_field() {
    // A Laravel job: the Queueable properties need not be in the struct.
    let job: SendInvoice =
        assert_decodes(r#"{"orderId": 1, "email": "ada@example.com", "queue": "rust", "delay": null}"#);

    assert_eq!(job.order_id, 1);
}

#[test]
#[should_panic(expected = "PHP sends fields that contract::SendInvoice ignores: currency")]
fn fails_when_php_adds_a_field() {
    let _: SendInvoice = assert_decodes(r#"{"orderId": 1, "email": "ada@example.com", "currency": "EUR"}"#);
}

#[test]
#[should_panic(expected = "missing field `email`")]
fn fails_when_php_drops_a_field() {
    let _: SendInvoice = assert_decodes(r#"{"orderId": 1}"#);
}
