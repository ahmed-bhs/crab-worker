//! PHP's `serialize()` format, which Laravel uses for the data of a job.
//!
//! [`unserialize`] reads it into JSON, so that jobs decode into Rust types with serde:
//!
//! | PHP                                  | JSON                                            |
//! |--------------------------------------|-------------------------------------------------|
//! | `null`, `bool`, `int`, `float`       | the same                                        |
//! | `string`                             | string (invalid UTF-8 is replaced)              |
//! | list (`[0 => .., 1 => ..]`)          | array                                           |
//! | other array                          | object, integer keys as strings                 |
//! | object                               | object of its properties; `private` and `protected` names without their PHP prefix |
//! | `DateTime`, Carbon                   | string, `2026-12-31T10:00:00.000000Z`          |
//! | enum                                 | its case name: `High` for `Priority::High`      |
//! | Eloquent model (`SerializesModels`)  | `{"class": "App\\Models\\User", "id": 1, ...}` |
//!
//! [`serialize`] writes the other way, for jobs sent to Laravel: JSON objects nested in the job
//! become PHP arrays, so give the PHP job public properties of scalar or array types.

use std::fmt::Write as _;

use serde_json::{Map, Number, Value};

/// Reads PHP's `serialize()` output into JSON.
pub fn unserialize(input: &str) -> Result<Value, String> {
    let mut parser = Parser {
        bytes: input.as_bytes(),
        at: 0,
    };
    let value = parser.value()?;
    if parser.at != parser.bytes.len() {
        return parser.error("unexpected data after the value");
    }
    Ok(value)
}

/// Writes `properties` as PHP's `serialize()` of an object of class `class`.
///
/// # Errors
///
/// If `properties` is not a JSON object.
pub fn serialize(class: &str, properties: &Value) -> Result<String, String> {
    let Value::Object(properties) = properties else {
        return Err(format!("a job is a JSON object of its properties, not {properties}"));
    };
    let mut out = String::new();
    let _ = write!(out, "O:{}:\"{class}\":{}:{{", class.len(), properties.len());
    for (name, value) in properties {
        write_string(&mut out, name);
        write_value(&mut out, value);
    }
    out.push('}');
    Ok(out)
}

fn write_string(out: &mut String, text: &str) {
    let _ = write!(out, "s:{}:\"{text}\";", text.len());
}

fn write_value(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("N;"),
        Value::Bool(flag) => out.push_str(if *flag { "b:1;" } else { "b:0;" }),
        Value::Number(number) => match number.as_i64() {
            Some(integer) => {
                let _ = write!(out, "i:{integer};");
            }
            None => {
                let _ = write!(out, "d:{};", number.as_f64().unwrap_or_default());
            }
        },
        Value::String(text) => write_string(out, text),
        Value::Array(items) => {
            let _ = write!(out, "a:{}:{{", items.len());
            for (index, item) in items.iter().enumerate() {
                let _ = write!(out, "i:{index};");
                write_value(out, item);
            }
            out.push('}');
        }
        Value::Object(entries) => {
            let _ = write!(out, "a:{}:{{", entries.len());
            for (key, item) in entries {
                write_string(out, key);
                write_value(out, item);
            }
            out.push('}');
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn error<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("{what}, at byte {} of the serialized job", self.at))
    }

    fn expect(&mut self, byte: u8) -> Result<(), String> {
        if self.bytes.get(self.at) == Some(&byte) {
            self.at += 1;
            Ok(())
        } else {
            self.error(&format!("expected `{}`", byte as char))
        }
    }

    fn until(&mut self, end: u8) -> Result<&str, String> {
        let start = self.at;
        while self.bytes.get(self.at).is_some_and(|byte| *byte != end) {
            self.at += 1;
        }
        let text = std::str::from_utf8(&self.bytes[start..self.at]).map_err(|error| error.to_string())?;
        self.expect(end)?;
        Ok(text)
    }

    fn number<T: std::str::FromStr>(&mut self, end: u8) -> Result<T, String> {
        let text = self.until(end)?.to_owned();
        match text.parse() {
            Ok(number) => Ok(number),
            Err(_) => self.error(&format!("`{text}` is not a number")),
        }
    }

    /// `len:"bytes"`: the length counts bytes, not characters.
    fn string(&mut self) -> Result<String, String> {
        let len: usize = self.number(b':')?;
        self.expect(b'"')?;
        let Some(raw) = self.bytes.get(self.at..self.at + len) else {
            return self.error("a string runs past the end");
        };
        self.at += len;
        self.expect(b'"')?;
        Ok(String::from_utf8_lossy(raw).into_owned())
    }

    fn value(&mut self) -> Result<Value, String> {
        let Some(&kind) = self.bytes.get(self.at) else {
            return self.error("unexpected end");
        };
        self.at += 1;
        if b'N' == kind {
            self.expect(b';')?;
            return Ok(Value::Null);
        }
        self.expect(b':')?;
        match kind {
            b'b' => Ok(Value::Bool(1 == self.number::<u8>(b';')?)),
            b'i' => Ok(Value::Number(self.number::<i64>(b';')?.into())),
            b'd' => {
                let text = self.until(b';')?.to_owned();
                if matches!(text.as_str(), "INF" | "-INF" | "NAN") {
                    return Ok(Value::Null);
                }
                match text.parse::<f64>() {
                    Ok(float) => Ok(Number::from_f64(float).map_or(Value::Null, Value::Number)),
                    Err(_) => self.error(&format!("`{text}` is not a float")),
                }
            }
            b's' => {
                let text = self.string()?;
                self.expect(b';')?;
                Ok(Value::String(text))
            }
            b'E' => {
                let case = self.string()?;
                self.expect(b';')?;
                Ok(Value::String(case.rsplit(':').next().unwrap_or_default().to_owned()))
            }
            b'a' => {
                let entries = self.entries()?;
                let is_list = entries
                    .iter()
                    .enumerate()
                    .all(|(index, (key, _))| *key == index.to_string());
                Ok(if is_list {
                    Value::Array(entries.into_iter().map(|(_, value)| value).collect())
                } else {
                    Value::Object(entries.into_iter().collect())
                })
            }
            b'O' => {
                let class = self.string()?;
                self.expect(b':')?;
                let properties = self
                    .entries()?
                    .into_iter()
                    .map(|(name, value)| (demangle(&name).to_owned(), value))
                    .collect();
                Ok(object(&class, properties))
            }
            b'r' | b'R' => self.error("references (`r:`, `R:`) are not supported: the same object twice in a job"),
            b'C' => self.error("objects serialized by `Serializable` (`C:`) are not supported"),
            other => self.error(&format!("unknown PHP type `{}`", other as char)),
        }
    }

    /// `count:{key;value...}`
    fn entries(&mut self) -> Result<Vec<(String, Value)>, String> {
        let count: usize = self.number(b':')?;
        self.expect(b'{')?;
        let mut entries = Vec::with_capacity(count.min(1024));
        for _ in 0..count {
            let key = match self.value()? {
                Value::String(key) => key,
                Value::Number(key) => key.to_string(),
                _ => return self.error("an array key is neither an int nor a string"),
            };
            entries.push((key, self.value()?));
        }
        self.expect(b'}')?;
        Ok(entries)
    }
}

/// `\0*\0name` (protected) and `\0Class\0name` (private) are both `name`.
fn demangle(name: &str) -> &str {
    match name.strip_prefix('\0') {
        Some(rest) => rest.split_once('\0').map_or(name, |(_, property)| property),
        None => name,
    }
}

fn object(_class: &str, properties: Map<String, Value>) -> Value {
    // DateTime, DateTimeImmutable, Carbon, CarbonImmutable: {date, timezone_type, timezone}.
    if let (Some(Value::String(date)), Some(Value::String(zone))) = (properties.get("date"), properties.get("timezone"))
        && properties.contains_key("timezone_type")
    {
        let date = date.replacen(' ', "T", 1);
        return Value::String(match zone.as_str() {
            "UTC" | "Z" | "+00:00" => format!("{date}Z"),
            offset if offset.starts_with(['+', '-']) => format!("{date}{offset}"),
            named => format!("{date}[{named}]"),
        });
    }
    Value::Object(properties)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// As Laravel 13 serialized it.
    const SEND_INVOICE: &str = concat!(
        r#"O:20:"App\Jobs\SendInvoice":10:{s:7:"orderId";i:42;s:5:"email";s:15:"ada@example.com";"#,
        r#"s:5:"lines";a:2:{i:0;a:3:{s:3:"sku";s:2:"A1";s:3:"qty";i:2;s:5:"price";d:9.5;}"#,
        r#"i:1;a:3:{s:3:"sku";s:2:"B2";s:3:"qty";i:1;s:5:"price";d:20;}}s:5:"total";d:39;"#,
        r#"s:4:"note";N;s:6:"urgent";b:1;s:8:"priority";E:23:"App\Enums\Priority:High";"#,
        r#"s:5:"dueAt";O:22:"Carbon\CarbonImmutable":3:{s:4:"date";s:26:"2026-12-31 10:00:00.000000";"#,
        r#"s:13:"timezone_type";i:3;s:8:"timezone";s:3:"UTC";}"#,
        "s:11:\"\0*\0currency\";s:3:\"EUR\";s:28:\"\0App\\Jobs\\SendInvoice\0secret\";i:42;}"
    );

    #[test]
    fn reads_a_laravel_job() {
        let job = unserialize(SEND_INVOICE).unwrap();

        assert_eq!(
            job,
            json!({
                "orderId": 42, "email": "ada@example.com",
                "lines": [{"sku": "A1", "qty": 2, "price": 9.5}, {"sku": "B2", "qty": 1, "price": 20.0}],
                "total": 39.0, "note": null, "urgent": true, "priority": "High",
                "dueAt": "2026-12-31T10:00:00.000000Z", "currency": "EUR", "secret": 42
            })
        );
    }

    #[test]
    fn reads_an_eloquent_model_as_its_identifier() {
        let job = unserialize(concat!(
            r#"O:20:"App\Jobs\WelcomeUser":1:{s:4:"user";O:45:"Illuminate\Contracts\Database\ModelIdentifier":5:{"#,
            r#"s:5:"class";s:15:"App\Models\User";s:2:"id";i:1;s:9:"relations";a:0:{}"#,
            r#"s:10:"connection";s:5:"pgsql";s:15:"collectionClass";N;}}"#
        ))
        .unwrap();

        assert_eq!(job["user"]["class"], "App\\Models\\User");
        assert_eq!(job["user"]["id"], 1);
    }

    #[test]
    fn counts_string_lengths_in_bytes() {
        assert_eq!(unserialize(r#"s:6:"café!";"#).unwrap(), json!("café!"));
    }

    #[test]
    fn writes_what_it_reads() {
        let properties = json!({"orderId": 7, "email": "é@x.org", "lines": [{"qty": 1}], "total": 9.5, "note": null});

        let serialized = serialize(r"App\Jobs\SendInvoice", &properties).unwrap();

        assert!(
            serialized.starts_with(r#"O:20:"App\Jobs\SendInvoice":5:{"#),
            "{serialized}"
        );
        assert_eq!(unserialize(&serialized).unwrap(), properties);
    }

    #[test]
    fn says_where_the_data_is_broken() {
        let error = unserialize(r#"O:3:"Foo":1:{s:1:"a";r:1;}"#).unwrap_err();

        assert!(error.contains("references"), "{error}");
        assert!(error.contains("at byte"), "{error}");
    }
}
