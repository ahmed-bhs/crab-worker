//! Laravel's job payload: JSON around the job, whose `data.command` is PHP's `serialize()`.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::php;
use crate::retry::{BACKOFF_HEADER, FAIL_ON_TIMEOUT_HEADER, MAX_RETRIES_HEADER, RETRY_UNTIL_HEADER, TIMEOUT_HEADER};
use crate::{Envelope, RETRY_COUNT_HEADER, TYPE_HEADER};

/// Header holding the job's `uuid`, for logs and `php artisan queue:retry <uuid>`.
pub const UUID_HEADER: &str = "X-Laravel-Uuid";

const CALL_QUEUED_HANDLER: &str = r"Illuminate\Queue\CallQueuedHandler@call";

/// The envelope for handlers, from a payload whose `attempts` already count this one.
///
/// Errors explain why a job cannot be handled in Rust; the transport fails it.
pub(crate) fn envelope(payload: &str, attempts: u64) -> Result<Envelope, String> {
    let payload: Value =
        serde_json::from_str(payload).map_err(|error| format!("the payload is not Laravel's JSON: {error}"))?;
    let job = payload["job"].as_str().unwrap_or_default();
    let command_name = payload["data"]["commandName"].as_str().unwrap_or_default();
    let display_name = payload["displayName"].as_str().unwrap_or(command_name);

    if job != CALL_QUEUED_HANDLER {
        return Err(format!(
            "{display_name} is handled by {job}: crab-worker handles jobs (dispatched classes), not queued event \
             listeners or raw pushes; keep it on a PHP queue"
        ));
    }
    match command_name {
        r"Illuminate\Queue\CallQueuedClosure" => {
            return Err("a closure job cannot run in Rust; keep it on a PHP queue".into());
        }
        r"Illuminate\Notifications\SendQueuedNotifications" | r"Illuminate\Mail\SendQueuedMailable" => {
            return Err(format!("{command_name} is Laravel's own job; keep it on a PHP queue"));
        }
        _ => {}
    }
    let command = payload["data"]["command"].as_str().unwrap_or_default();
    if !command.starts_with("O:") {
        return Err(format!(
            "{command_name} is encrypted (ShouldBeEncrypted): crab-worker cannot read it; keep it on a PHP queue"
        ));
    }
    let properties = php::unserialize(command).map_err(|error| format!("cannot read {command_name}: {error}"))?;
    if properties["chained"].as_array().is_some_and(|chain| !chain.is_empty()) {
        return Err(format!(
            "{command_name} starts a job chain, whose next jobs would never run from Rust; keep it on a PHP queue"
        ));
    }
    if !payload["data"]["batchId"].is_null() || !properties["batchId"].is_null() {
        return Err(format!(
            "{command_name} belongs to a batch, whose progress Rust would not update; keep it on a PHP queue"
        ));
    }

    let mut headers = HashMap::from([
        (TYPE_HEADER.to_owned(), command_name.to_owned()),
        ("Content-Type".to_owned(), "application/json".to_owned()),
        (RETRY_COUNT_HEADER.to_owned(), attempts.saturating_sub(1).to_string()),
    ]);
    if let Some(uuid) = payload["uuid"].as_str() {
        headers.insert(UUID_HEADER.into(), uuid.into());
    }
    // $tries: attempts in all, so retries are one less. 0 means unlimited in Laravel.
    if let Some(tries) = payload["maxTries"].as_u64().filter(|tries| *tries > 0) {
        headers.insert(MAX_RETRIES_HEADER.into(), (tries - 1).to_string());
    }
    match &payload["backoff"] {
        Value::Number(seconds) => {
            headers.insert(BACKOFF_HEADER.into(), seconds.to_string());
        }
        Value::String(seconds) if !seconds.is_empty() => {
            headers.insert(BACKOFF_HEADER.into(), seconds.clone());
        }
        _ => {}
    }
    if let Some(until) = payload["retryUntil"].as_u64() {
        headers.insert(RETRY_UNTIL_HEADER.into(), until.to_string());
    }
    if let Some(timeout) = payload["timeout"].as_u64() {
        headers.insert(TIMEOUT_HEADER.into(), timeout.to_string());
    }
    if payload["failOnTimeout"].as_bool() == Some(true) {
        headers.insert(FAIL_ON_TIMEOUT_HEADER.into(), "1".into());
    }

    Ok(Envelope::new(properties.to_string(), headers))
}

/// A payload as Laravel's `dispatch()` writes it, for the JSON envelope of a message sent from Rust.
pub(crate) fn from_envelope(envelope: &Envelope, now: u64, with_id: bool) -> Result<String, String> {
    let class = envelope
        .message_type()
        .ok_or("a job sent to Laravel needs a class: the `type` header, or Message::TYPE")?;
    let properties: Value =
        serde_json::from_str(envelope.body()).map_err(|error| format!("the job is not JSON: {error}"))?;
    let command = php::serialize(class, &properties)?;
    let uuid = uuid::Uuid::new_v4();

    let mut payload = json!({
        "uuid": uuid.to_string(),
        "displayName": class,
        "job": CALL_QUEUED_HANDLER,
        "maxTries": null,
        "maxExceptions": null,
        "failOnTimeout": false,
        "backoff": null,
        "timeout": null,
        "retryUntil": null,
        "data": { "commandName": class, "command": command, "batchId": null },
        "createdAt": now,
        "delay": null,
    });
    if with_id {
        // The Redis queue keeps the id and the attempts in the payload.
        payload["id"] = json!(uuid.simple().to_string());
        payload["attempts"] = json!(0);
    }
    Ok(payload.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(job: &str, command_name: &str, command: &str, extra: &str) -> String {
        format!(
            r#"{{"uuid":"u-1","displayName":{name},"job":{job},"maxTries":3,"backoff":"1,5","retryUntil":null,
               "data":{{"commandName":{name},"command":{command},"batchId":null}},"attempts":0{extra}}}"#,
            name = serde_json::to_string(command_name).unwrap(),
            job = serde_json::to_string(job).unwrap(),
            command = serde_json::to_string(command).unwrap(),
        )
    }

    #[test]
    fn a_job_becomes_an_envelope() {
        let raw = payload(
            CALL_QUEUED_HANDLER,
            r"App\Jobs\Ping",
            r#"O:13:"App\Jobs\Ping":1:{s:2:"id";i:7;}"#,
            r#","timeout":30,"failOnTimeout":true"#,
        );

        let envelope = envelope(&raw, 2).unwrap();

        assert_eq!(envelope.message_type(), Some(r"App\Jobs\Ping"));
        assert_eq!(envelope.body(), r#"{"id":7}"#);
        assert_eq!(envelope.retry_count(), 1);
        assert_eq!(envelope.header(MAX_RETRIES_HEADER), Some("2"));
        assert_eq!(envelope.header(BACKOFF_HEADER), Some("1,5"));
        assert_eq!(envelope.header(TIMEOUT_HEADER), Some("30"));
        assert_eq!(envelope.header(FAIL_ON_TIMEOUT_HEADER), Some("1"));
        assert_eq!(envelope.header(UUID_HEADER), Some("u-1"));
    }

    #[test]
    fn explains_what_stays_in_php() {
        let closure = payload(
            CALL_QUEUED_HANDLER,
            r"Illuminate\Queue\CallQueuedClosure",
            "O:1:\"X\":0:{}",
            "",
        );
        let encrypted = payload(CALL_QUEUED_HANDLER, r"App\Jobs\Secret", "eyJpdiI6...", "");
        let listener = payload(
            r"Illuminate\Events\CallQueuedListener@call",
            r"App\Listeners\L",
            "O:1:\"X\":0:{}",
            "",
        );
        let chained = payload(
            CALL_QUEUED_HANDLER,
            r"App\Jobs\First",
            r#"O:14:"App\Jobs\First":1:{s:7:"chained";a:1:{i:0;s:3:"...";}}"#,
            "",
        );

        assert!(envelope(&closure, 1).unwrap_err().contains("closure"));
        assert!(envelope(&encrypted, 1).unwrap_err().contains("ShouldBeEncrypted"));
        assert!(envelope(&listener, 1).unwrap_err().contains("listeners"));
        assert!(envelope(&chained, 1).unwrap_err().contains("chain"));
    }

    #[test]
    fn a_message_from_rust_reads_back() {
        let sent = Envelope::json(r"App\Jobs\Ping", r#"{"id":7,"tags":["a"]}"#);

        let raw = from_envelope(&sent, 1_797_000_000, true).unwrap();
        let received = envelope(&raw, 1).unwrap();

        assert_eq!(received.message_type(), Some(r"App\Jobs\Ping"));
        assert_eq!(received.body(), r#"{"id":7,"tags":["a"]}"#);
        let payload: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(payload["attempts"], 0);
        assert_eq!(payload["job"], CALL_QUEUED_HANDLER);
    }
}
