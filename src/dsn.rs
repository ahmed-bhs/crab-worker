//! Reads Symfony-style transport DSNs: `scheme://user:pass@host:port/path?option=value`.

// Each transport uses part of these helpers; a build with fewer transports leaves some unused.
#![cfg_attr(
    not(all(feature = "postgres", feature = "amqp", feature = "redis")),
    allow(dead_code)
)]

use std::collections::HashMap;
use std::str::FromStr;
use std::time::Duration;

use url::Url;

use crate::{Error, Result};

pub(crate) struct Dsn {
    pub url: Url,
    options: HashMap<String, String>,
}

impl Dsn {
    pub(crate) fn parse(dsn: &str) -> Result<Self> {
        let url = Url::parse(dsn).map_err(|error| {
            Error::Config(format!(
                "`{}` is not a valid DSN ({error}); expected for example redis://localhost:6379/messages, \
                 amqp://guest:guest@localhost:5672/%2f/messages or doctrine://default?queue_name=rust",
                crate::redact(dsn)
            ))
        })?;
        let options = url.query_pairs().into_owned().collect();

        Ok(Self { url, options })
    }

    /// Path segments, percent-decoded: `/%2f/messages` gives `["/", "messages"]`.
    pub(crate) fn segments(&self) -> Vec<String> {
        self.url
            .path_segments()
            .map(|segments| {
                segments
                    .filter(|segment| !segment.is_empty())
                    .map(percent_decode)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Raw path segments, still percent-encoded.
    pub(crate) fn raw_segments(&self) -> Vec<String> {
        self.url
            .path_segments()
            .map(|segments| {
                segments
                    .filter(|segment| !segment.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn take(&mut self, key: &str) -> Option<String> {
        self.options.remove(key)
    }

    pub(crate) fn take_parsed<T: FromStr>(&mut self, key: &str) -> Result<Option<T>> {
        match self.options.remove(key) {
            None => Ok(None),
            Some(value) => value.parse().map(Some).map_err(|_| {
                Error::Config(format!(
                    "the DSN option `{key}` is `{value}`, which is not a valid {}",
                    std::any::type_name::<T>()
                ))
            }),
        }
    }

    pub(crate) fn take_bool(&mut self, key: &str) -> Result<Option<bool>> {
        match self.options.remove(key).as_deref() {
            None => Ok(None),
            Some("1" | "true") => Ok(Some(true)),
            Some("0" | "false") => Ok(Some(false)),
            Some(value) => Err(Error::Config(format!(
                "the DSN option `{key}` is `{value}`; expected true, false, 1 or 0"
            ))),
        }
    }

    pub(crate) fn take_seconds(&mut self, key: &str) -> Result<Option<Duration>> {
        Ok(self.take_parsed::<u64>(key)?.map(Duration::from_secs))
    }

    pub(crate) fn take_millis(&mut self, key: &str) -> Result<Option<Duration>> {
        Ok(self.take_parsed::<u64>(key)?.map(Duration::from_millis))
    }

    /// Options not taken yet, for the driver's own connection string.
    pub(crate) fn remaining(&self) -> impl Iterator<Item = (&String, &String)> {
        self.options.iter()
    }

    /// Warns about the options left that are not Symfony's either: probably a typo. Options
    /// ending with `[` match a prefix (`queues[` matches `queues[orders]`).
    pub(crate) fn warn_unknown(&self, transport: &str, symfony_options: &[&str]) {
        let known = |key: &str| {
            symfony_options.iter().any(|option| match option.strip_suffix('[') {
                Some(prefix) => key.starts_with(prefix) && key[prefix.len()..].starts_with('['),
                None => key == *option,
            })
        };
        let mut unknown: Vec<&str> = self
            .options
            .keys()
            .map(String::as_str)
            .filter(|key| !known(key))
            .collect();
        unknown.sort_unstable();
        for option in unknown {
            tracing::warn!(
                option,
                "the DSN option `{option}` is not a {transport} option, it is ignored: check its spelling"
            );
        }
    }

    /// The connection URL: same scheme, credentials and host, with `path` and the remaining options.
    pub(crate) fn connection_url(&self, path: &str, keep_options: bool) -> String {
        let mut url = self.url.clone();
        url.set_path(path);
        url.set_query(None);

        if keep_options && !self.options.is_empty() {
            let mut options: Vec<_> = self.remaining().collect();
            options.sort();
            url.query_pairs_mut().extend_pairs(options);
        }

        url.to_string()
    }
}

fn percent_decode(segment: &str) -> String {
    percent_encoding::percent_decode_str(segment)
        .decode_utf8_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_path_and_options() {
        let mut dsn = Dsn::parse("amqp://guest:guest@localhost:5672/%2f/messages?prefetch_count=20&x=1").unwrap();

        assert_eq!(dsn.segments(), vec!["/", "messages"]);
        assert_eq!(dsn.raw_segments(), vec!["%2f", "messages"]);
        assert_eq!(dsn.take_parsed::<u16>("prefetch_count").unwrap(), Some(20));
        assert_eq!(
            dsn.connection_url("/%2f", true),
            "amqp://guest:guest@localhost:5672/%2f?x=1"
        );
    }

    #[test]
    fn refuses_invalid_values() {
        let mut dsn = Dsn::parse("redis://localhost/messages?delete_after_ack=maybe&claim_interval=soon").unwrap();

        assert!(dsn.take_bool("delete_after_ack").is_err());
        assert!(dsn.take_millis("claim_interval").is_err());
        assert!(Dsn::parse("not a dsn").is_err());
    }
}
