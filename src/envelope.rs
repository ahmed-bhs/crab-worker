use std::collections::HashMap;

use serde::de::DeserializeOwned;

/// Header in which Symfony's serializer stores the PHP class of the message.
pub const TYPE_HEADER: &str = "type";

/// Header in which this crate counts the retries of a message.
pub const RETRY_COUNT_HEADER: &str = "X-Crab-Worker-Retry-Count";

/// A message as Symfony sent it: a body and its headers.
///
/// With `messenger.transport.symfony_serializer` the body is the JSON of the message, and the
/// headers hold its class (`type`), its `Content-Type` and its stamps (`X-Message-Stamp-…`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Envelope {
    body: String,
    headers: HashMap<String, String>,
}

impl Envelope {
    /// `message` as Symfony's serializer writes it: JSON body, PHP class in the `type` header.
    pub fn of<M: crate::Message + serde::Serialize>(message: &M) -> Result<Self, serde_json::Error> {
        Ok(Self::json(M::TYPE, serde_json::to_string(message)?))
    }

    /// A JSON body already written, for the PHP class `message_type`.
    pub fn json(message_type: &str, body: impl Into<String>) -> Self {
        let headers = HashMap::from([
            (TYPE_HEADER.to_owned(), normalize_type(message_type).to_owned()),
            ("Content-Type".to_owned(), "application/json".to_owned()),
        ]);

        Self::new(body, headers)
    }

    pub fn new(body: impl Into<String>, headers: HashMap<String, String>) -> Self {
        Self {
            body: body.into(),
            headers,
        }
    }

    #[must_use]
    pub fn body(&self) -> &str {
        &self.body
    }

    #[must_use]
    pub fn headers(&self) -> &HashMap<String, String> {
        &self.headers
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    /// PHP class of the message, as sent by Symfony (for example `App\Message\Sum`).
    #[must_use]
    pub fn message_type(&self) -> Option<&str> {
        self.header(TYPE_HEADER)
    }

    /// How many times the message was already retried.
    #[must_use]
    pub fn headers_mut(&mut self) -> &mut HashMap<String, String> {
        &mut self.headers
    }

    #[must_use]
    pub fn retry_count(&self) -> u32 {
        self.header(RETRY_COUNT_HEADER)
            .and_then(|count| count.parse().ok())
            .unwrap_or(0)
    }

    pub(crate) fn with_retry_count(mut self, count: u32) -> Self {
        self.headers.insert(RETRY_COUNT_HEADER.to_owned(), count.to_string());
        self
    }

    /// Decodes the JSON body into `T`.
    pub fn decode<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_str(&self.body)
    }

    /// Reads headers stored as a JSON object, as the Doctrine and Redis transports do.
    ///
    /// Values that are not strings are kept as their JSON text.
    #[cfg_attr(
        not(all(feature = "postgres", feature = "amqp", feature = "redis")),
        allow(dead_code)
    )]
    pub(crate) fn headers_from_json(raw: &str) -> Result<HashMap<String, String>, serde_json::Error> {
        if raw.trim().is_empty() {
            return Ok(HashMap::new());
        }

        let value: serde_json::Value = serde_json::from_str(raw)?;

        Ok(headers_from_value(value))
    }
}

#[cfg_attr(
    not(all(feature = "postgres", feature = "amqp", feature = "redis")),
    allow(dead_code)
)]
pub(crate) fn headers_from_value(value: serde_json::Value) -> HashMap<String, String> {
    match value {
        serde_json::Value::Object(map) => map
            .into_iter()
            .map(|(name, value)| {
                let value = match value {
                    serde_json::Value::String(text) => text,
                    other => other.to_string(),
                };
                (name, value)
            })
            .collect(),
        _ => HashMap::new(),
    }
}

/// PHP class names may be written with or without a leading backslash.
pub(crate) fn normalize_type(message_type: &str) -> &str {
    message_type.trim_start_matches('\\')
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Deserialize, PartialEq)]
    struct Sum {
        a: i64,
        b: i64,
    }

    #[test]
    fn reads_symfony_headers() {
        let headers = Envelope::headers_from_json(
            r#"{"type":"App\\Message\\Sum","X-Message-Stamp-Symfony\\Component\\Messenger\\Stamp\\BusNameStamp":"[{\"busName\":\"messenger.bus.default\"}]","Content-Type":"application/json","retry":2}"#,
        )
        .unwrap();

        let envelope = Envelope::new(r#"{"a":1,"b":2}"#, headers);

        assert_eq!(envelope.message_type(), Some(r"App\Message\Sum"));
        assert_eq!(envelope.header("Content-Type"), Some("application/json"));
        assert_eq!(envelope.header("retry"), Some("2"));
        assert_eq!(envelope.decode::<Sum>().unwrap(), Sum { a: 1, b: 2 });
    }

    #[test]
    fn counts_retries_in_a_header() {
        let envelope = Envelope::new("{}", HashMap::new());
        assert_eq!(envelope.retry_count(), 0);

        let envelope = envelope.with_retry_count(2);
        assert_eq!(envelope.retry_count(), 2);
        assert_eq!(envelope.header(RETRY_COUNT_HEADER), Some("2"));
    }

    #[test]
    fn empty_headers_are_allowed() {
        assert!(Envelope::headers_from_json("").unwrap().is_empty());
        assert!(Envelope::headers_from_json("[]").unwrap().is_empty());
    }

    #[test]
    fn leading_backslash_is_ignored() {
        assert_eq!(normalize_type(r"\App\Message\Sum"), r"App\Message\Sum");
    }
}
