//! The one Pangram job this plugin can run (create a text task, poll it) and
//! the shaping of its reply for nu.
//!
//! The constraints are the point of the plugin, so they live here as
//! constants rather than flags: one fixed host, text only, a word floor and
//! ceiling, no public dashboard link, and a deadline.

use std::thread::sleep;
use std::time::{Duration, Instant};

use nu_protocol::{LabeledError, Record, Span, Value};
use serde_json::{Value as Json, json};

/// The only endpoint the plugin talks to. Not configurable on purpose.
const ENDPOINT: &str = "https://text.external-api.pangram.com/task";

/// Shorter texts are not sent: too little signal to be worth paying for.
pub const MIN_WORDS: usize = 50;

/// Longer texts are refused. Pangram bills by the word ($0.05 per 100 in
/// December 2026), so this caps one call at about $1.
pub const MAX_WORDS: usize = 2_000;

/// Backstop for text that has few "words" but is huge (base64, minified HTML).
const MAX_BYTES: usize = 64 * 1024;

/// For the whole check: create plus polling.
const DEADLINE: Duration = Duration::from_secs(60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(750);

/// Where the key is read from, relative to `$HOME`. A file rather than an
/// environment variable, so an agent's nu script never sees the key in
/// `$env`.
const KEY_FILE: &str = ".config/pangram/api_key";

/// Fallback for interactive use when there is no key file.
pub const KEY_ENV: &str = "PANGRAM_API_KEY";

pub fn err(msg: impl Into<String>, span: Span) -> LabeledError {
    let msg = msg.into();
    LabeledError::new(msg.clone()).with_label(msg, span)
}

/// The API key: `~/.config/pangram/api_key`, else `$env.PANGRAM_API_KEY` as
/// nu sees it.
pub fn api_key(env_value: Option<Value>, span: Span) -> Result<String, LabeledError> {
    if let Some(home) = std::env::var_os("HOME") {
        let path = std::path::Path::new(&home).join(KEY_FILE);
        if let Ok(text) = std::fs::read_to_string(&path) {
            let key = text.trim();
            if !key.is_empty() {
                return Ok(key.to_string());
            }
        }
    }
    match env_value {
        Some(Value::String { val, .. }) if !val.trim().is_empty() => Ok(val.trim().to_string()),
        _ => Err(err("no Pangram API key", span).with_help(format!(
            "put the key in ~/{KEY_FILE} (preferred) or set ${KEY_ENV}"
        ))),
    }
}

/// Whitespace-separated words.
pub fn count_words(text: &str) -> usize {
    text.split_whitespace().count()
}

/// Refuse text over the word or byte ceiling. Truncating silently would
/// return a verdict on text the caller did not choose.
pub fn check_size(text: &str, words: usize, span: Span) -> Result<(), LabeledError> {
    let msg = if words > MAX_WORDS {
        format!("text is {words} words, over the {MAX_WORDS} word cap")
    } else if text.len() > MAX_BYTES {
        format!(
            "text is {} KiB, over the {} KiB cap",
            text.len() / 1024,
            MAX_BYTES / 1024
        )
    } else {
        return Ok(());
    };
    Err(err(msg, span).with_help(
        "pipe in only the message body, or a part of it: \
         $text | split row -r '\\s+' | first 500 | str join ' '",
    ))
}

/// Run one check to completion; returns the finished task. `interrupted` is
/// asked between polls so ctrl-c works.
pub fn detect(
    key: &str,
    text: &str,
    interrupted: impl Fn() -> bool,
    span: Span,
) -> Result<Json, LabeledError> {
    let start = Instant::now();
    // Status codes come back as responses, not errors, so a 4xx can surface
    // the API's own explanation.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(REQUEST_TIMEOUT))
        // The OS trust store, as in nu_plugin_jev: sandbox proxies that
        // inject the key present their own CA, installed system-wide.
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into();

    // Never retried: a create that seemed to fail may still have been billed.
    let body = json!({ "model": "default", "text": text, "public_dashboard_link": false });
    let created = read(
        agent
            .post(ENDPOINT)
            .header("x-api-key", key)
            .send_json(&body),
    )
    .map_err(|f| f.into_error(span))?;
    let id = created
        .get("task_id")
        .and_then(Json::as_str)
        .ok_or_else(|| err("Pangram's reply has no task_id", span))?;

    let url = format!("{ENDPOINT}/{id}");
    let mut last_failure = None;
    while start.elapsed() < DEADLINE {
        sleep(POLL_INTERVAL);
        if interrupted() {
            return Err(err("interrupted", span));
        }
        match read(agent.get(&url).header("x-api-key", key).call()) {
            Ok(task) => match task.get("stage").and_then(Json::as_str) {
                Some("STAGE_SUCCESS") => return Ok(task),
                Some("STAGE_FAILED") => {
                    let why = task.get("headline").and_then(Json::as_str).unwrap_or("");
                    return Err(err("Pangram could not check this text", span).with_help(why));
                }
                _ => last_failure = None,
            },
            // The check is already paid for, so ride out a blip.
            Err(f) if f.transient => last_failure = Some(f),
            Err(f) => return Err(f.into_error(span)),
        }
    }
    Err(match last_failure {
        Some(f) => f.into_error(span),
        None => err(
            format!("no result from Pangram after {} s", DEADLINE.as_secs()),
            span,
        )
        .with_help(format!("task {id} was still running")),
    })
}

#[derive(Debug)]
struct Failure {
    message: String,
    help: Option<String>,
    transient: bool,
}

impl Failure {
    fn into_error(self, span: Span) -> LabeledError {
        let e = err(self.message, span);
        match self.help {
            Some(help) => e.with_help(help),
            None => e,
        }
    }
}

/// A response as JSON, or why not.
fn read(response: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Json, Failure> {
    let fail = |message, transient| Failure {
        message,
        help: None,
        transient,
    };
    let mut response =
        response.map_err(|e| fail(format!("request to Pangram failed: {e}"), true))?;
    let status = response.status();
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|e| fail(format!("reading Pangram's reply failed: {e}"), true))?;
    if !status.is_success() {
        let hint = match status.as_u16() {
            401 => "check the API key: ",
            402 => "out of Pangram credits: ",
            _ => "",
        };
        return Err(Failure {
            message: format!("Pangram returned {status}"),
            help: Some(format!("{hint}{text}")),
            transient: status.as_u16() == 429 || status.is_server_error(),
        });
    }
    serde_json::from_str(&text)
        .map_err(|e| fail(format!("Pangram's reply is not JSON: {e}"), false))
}

/// The result for text under `MIN_WORDS`: the same columns as a real one, so
/// a table of checks stays rectangular.
pub fn skipped(words: usize, span: Span) -> Value {
    let headline = format!("Not checked: under {MIN_WORDS} words");
    let nothing = || Value::nothing(span);
    row(
        [
            Value::string("Skipped", span),
            Value::string(headline, span),
            nothing(),
            nothing(),
            nothing(),
            nothing(),
            nothing(),
        ],
        words,
        span,
    )
}

/// A finished task as one flat record.
pub fn summary(task: &Json, words: usize, span: Span) -> Result<Value, LabeledError> {
    let string = |key: &str| {
        task.get(key)
            .and_then(Json::as_str)
            .map(|s| Value::string(s, span))
            .ok_or_else(|| err(format!("Pangram's reply has no {key}"), span))
    };
    let fraction = |key: &str| {
        task.get(key)
            .and_then(Json::as_f64)
            // Three decimals: the API returns noise like 6.2e-35.
            .map(|f| Value::float((f * 1000.0).round() / 1000.0, span))
            .ok_or_else(|| err(format!("Pangram's reply has no {key}"), span))
    };
    let windows = task
        .get("windows")
        .and_then(Json::as_array)
        .map_or(&[][..], Vec::as_slice);
    // The weakest window's confidence: the verdict is no surer than that.
    let confidence = ["Low", "Medium", "High"]
        .into_iter()
        .find(|level| windows.iter().any(|w| w["confidence"] == *level))
        .map_or_else(|| Value::nothing(span), |c| Value::string(c, span));
    let humanized = windows.iter().any(|w| w["is_humanized"] == true);
    Ok(row(
        [
            string("prediction_short")?,
            string("headline")?,
            confidence,
            fraction("fraction_ai")?,
            fraction("fraction_ai_assisted")?,
            fraction("fraction_human")?,
            Value::bool(humanized, span),
        ],
        words,
        span,
    ))
}

fn row(values: [Value; 7], words: usize, span: Span) -> Value {
    let columns = [
        "verdict",
        "headline",
        "confidence",
        "ai",
        "ai_assisted",
        "human",
        "humanized",
    ];
    let mut record: Record = columns.map(String::from).into_iter().zip(values).collect();
    record.push("words", Value::int(words as i64, span));
    Value::record(record, span)
}

/// JSON -> nu value, for `--raw` replies.
pub fn from_json(json: &Json, span: Span) -> Value {
    match json {
        Json::Null => Value::nothing(span),
        Json::Bool(b) => Value::bool(*b, span),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Value::int(i, span),
            None => Value::float(n.as_f64().unwrap_or(f64::NAN), span),
        },
        Json::String(s) => Value::string(s.clone(), span),
        Json::Array(items) => Value::list(items.iter().map(|j| from_json(j, span)).collect(), span),
        Json::Object(map) => {
            let mut record = Record::new();
            for (k, v) in map {
                record.push(k.clone(), from_json(v, span));
            }
            Value::record(record, span)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPAN: Span = Span::test_data();

    fn get<'a>(v: &'a Value, key: &str) -> &'a Value {
        v.as_record().unwrap().get(key).unwrap()
    }

    #[test]
    fn words_are_whitespace_separated() {
        assert_eq!(count_words(""), 0);
        assert_eq!(count_words("  Kia ora,\r\n\tDavid  "), 3);
    }

    #[test]
    fn size_caps() {
        assert!(check_size("fine", MAX_WORDS, SPAN).is_ok());
        assert!(check_size("long", MAX_WORDS + 1, SPAN).is_err());
        assert!(check_size(&"x".repeat(MAX_BYTES + 1), 60, SPAN).is_err());
    }

    #[test]
    fn summary_takes_the_weakest_confidence_and_any_humanized() {
        let task = json!({
            "stage": "STAGE_SUCCESS", "prediction_short": "Mixed", "headline": "Mixed text",
            "fraction_ai": 0, "fraction_ai_assisted": 0.6, "fraction_human": 6.2e-35,
            "windows": [
                { "confidence": "High", "is_humanized": false },
                { "confidence": "Medium", "is_humanized": true },
            ],
        });
        let v = summary(&task, 80, SPAN).unwrap();
        assert_eq!(get(&v, "verdict").as_str().unwrap(), "Mixed");
        assert_eq!(get(&v, "confidence").as_str().unwrap(), "Medium");
        assert!(get(&v, "humanized").as_bool().unwrap());
        assert_eq!(get(&v, "human").as_float().unwrap(), 0.0);
        // A whole-number fraction is still a float.
        assert!(matches!(get(&v, "ai"), Value::Float { .. }));
    }

    #[test]
    fn a_reply_without_a_verdict_is_an_error() {
        assert!(summary(&json!({ "stage": "STAGE_SUCCESS" }), 80, SPAN).is_err());
    }

    #[test]
    fn skipped_has_the_same_columns() {
        let task = json!({
            "prediction_short": "AI", "headline": "h", "fraction_ai": 1.0,
            "fraction_ai_assisted": 0.0, "fraction_human": 0.0, "windows": [],
        });
        let (a, b) = (skipped(3, SPAN), summary(&task, 80, SPAN).unwrap());
        let columns = |v: &Value| {
            v.as_record()
                .unwrap()
                .columns()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(columns(&a), columns(&b));
        assert_eq!(get(&a, "verdict").as_str().unwrap(), "Skipped");
    }
}
