//! The webhook requests: `multipart/form-data` built by hand (a
//! `payload_json` part, and a `files[0]` part with the image), sent with
//! `ureq`, and Discord's answer sorted into what to do next.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::Value;

use super::embed::IMAGE_NAME;

/// How long one request may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// The most of an answer read.
const BODY_LIMIT: u64 = 1 << 20;
/// `retry_after` when a 429 names none, s.
const DEFAULT_RETRY_AFTER_S: f64 = 1.0;

/// POST a new message, or PATCH one posted before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    Post,
    Patch,
}

/// What Discord answered.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Reply {
    /// 2xx, with the body.
    Ok(String),
    /// 429: wait this many seconds, then try again.
    RateLimited(f64),
    /// 5xx, or no answer: worth trying again.
    Retry(String),
    /// 401, 403 or 404: the webhook (or, with code 10008, the message) is
    /// gone.
    Gone {
        status: u16,
        /// Discord's JSON error code: 10015 unknown webhook, 10008 unknown
        /// message.
        code: Option<u64>,
        message: String,
    },
    /// Another 4xx (or an unexpected status): this message is refused.
    Refused { status: u16, message: String },
}

/// Discord's code for a message that no longer exists.
pub(crate) const UNKNOWN_MESSAGE: u64 = 10008;

/// The webhook client. `base`, when set, takes the place of the URL's
/// `https://{host}` (tests point it at a loopback mock).
pub(crate) struct Http {
    agent: ureq::Agent,
    base: Option<String>,
}

impl Http {
    pub(crate) fn new(base: Option<String>) -> Http {
        let mut config = ureq::Agent::config_builder()
            .timeout_global(Some(REQUEST_TIMEOUT))
            .user_agent(format!("QuakeNeko/{}", crate::version()))
            .http_status_as_error(false);
        if base.is_some() {
            // A loopback base: no proxy from the environment.
            config = config.proxy(None);
        }
        Http {
            agent: config.build().into(),
            base: base.map(|b| b.trim().trim_end_matches('/').to_owned()),
        }
    }

    /// Where the request goes: `{url}?wait=true` to post (the reply then
    /// carries the message), `{url}/messages/{id}` to edit.
    pub(crate) fn endpoint(&self, url: &str, message: Option<&str>) -> String {
        let url = url.trim();
        let url = match (&self.base, url.find("/api/webhooks/")) {
            (Some(base), Some(at)) => format!("{base}{}", &url[at..]),
            _ => url.to_owned(),
        };
        match message {
            Some(id) => format!("{url}/messages/{id}"),
            None => format!("{url}?wait=true"),
        }
    }

    /// Sends one request: `payload` as `payload_json`, `image` as
    /// `files[0]` ([`IMAGE_NAME`]).
    pub(crate) fn send(
        &self,
        method: Method,
        url: &str,
        message: Option<&str>,
        payload: &Value,
        image: Option<&[u8]>,
    ) -> Reply {
        let endpoint = self.endpoint(url, message);
        let (content_type, body) = multipart(payload, image);
        let request = match method {
            Method::Post => self.agent.post(&endpoint),
            Method::Patch => self.agent.patch(&endpoint),
        };
        let response = request.header("Content-Type", &content_type).send(&body);
        let mut response = match response {
            Ok(r) => r,
            Err(err) => return Reply::Retry(err.to_string()),
        };
        let status = response.status().as_u16();
        let header_retry = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<f64>().ok());
        let text = response
            .body_mut()
            .with_config()
            .limit(BODY_LIMIT)
            .read_to_string()
            .unwrap_or_default();
        classify(status, header_retry, &text)
    }
}

/// Sorts an answer: see [`Reply`].
pub(crate) fn classify(status: u16, header_retry: Option<f64>, body: &str) -> Reply {
    let json: Option<Value> = serde_json::from_str(body).ok();
    let message = json
        .as_ref()
        .and_then(|v| v.get("message"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| reason(status).to_owned());
    match status {
        200..=299 => Reply::Ok(body.to_owned()),
        429 => {
            let after = json
                .as_ref()
                .and_then(|v| v.get("retry_after"))
                .and_then(Value::as_f64)
                .or(header_retry)
                .filter(|s| s.is_finite() && *s >= 0.0)
                .unwrap_or(DEFAULT_RETRY_AFTER_S);
            Reply::RateLimited(after)
        }
        500..=599 => Reply::Retry(format!("{status} {message}")),
        401 | 403 | 404 => Reply::Gone {
            status,
            code: json
                .as_ref()
                .and_then(|v| v.get("code"))
                .and_then(Value::as_u64),
            message,
        },
        _ => Reply::Refused { status, message },
    }
}

/// The message id of a post's answer.
pub(crate) fn message_id(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    match v.get("id")? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

/// A boundary no part contains: random, checked against the parts.
fn boundary(parts: &[&[u8]]) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    loop {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        let a = hasher.finish();
        hasher.write_u64(a);
        let b = hasher.finish();
        let candidate = format!("qn-discord-{a:016x}{b:016x}");
        let needle = candidate.as_bytes();
        let clash = parts
            .iter()
            .any(|p| p.windows(needle.len()).any(|w| w == needle));
        if !clash {
            return candidate;
        }
    }
}

/// The `Content-Type` and body of a `multipart/form-data` request:
/// `payload_json` (JSON), then `files[0]` ([`IMAGE_NAME`], PNG) when there
/// is an image.
pub(crate) fn multipart(payload: &Value, image: Option<&[u8]>) -> (String, Vec<u8>) {
    let json = payload.to_string();
    let mut parts: Vec<&[u8]> = vec![json.as_bytes()];
    if let Some(png) = image {
        parts.push(png);
    }
    let b = boundary(&parts);
    let mut body = Vec::with_capacity(json.len() + image.map_or(0, <[u8]>::len) + 512);
    body.extend_from_slice(
        format!(
            "--{b}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\n\
             Content-Type: application/json\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(json.as_bytes());
    body.extend_from_slice(b"\r\n");
    if let Some(png) = image {
        body.extend_from_slice(
            format!(
                "--{b}\r\nContent-Disposition: form-data; name=\"files[0]\"; \
                 filename=\"{IMAGE_NAME}\"\r\nContent-Type: image/png\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(png);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{b}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={b}"), body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discord::mock::parse_multipart;
    use serde_json::json;

    #[test]
    fn answers_are_sorted() {
        assert_eq!(classify(200, None, "{}"), Reply::Ok("{}".into()));
        assert_eq!(classify(204, None, ""), Reply::Ok(String::new()));
        assert_eq!(
            classify(429, Some(9.0), r#"{"retry_after": 1.5, "global": false}"#),
            Reply::RateLimited(1.5)
        );
        assert_eq!(classify(429, Some(3.0), ""), Reply::RateLimited(3.0));
        assert_eq!(classify(429, None, "x"), Reply::RateLimited(1.0));
        assert_eq!(
            classify(502, None, "<html>"),
            Reply::Retry("502 Bad Gateway".into())
        );
        assert_eq!(
            classify(
                404,
                None,
                r#"{"message": "Unknown Webhook", "code": 10015}"#
            ),
            Reply::Gone {
                status: 404,
                code: Some(10015),
                message: "Unknown Webhook".into()
            }
        );
        assert_eq!(
            classify(401, None, ""),
            Reply::Gone {
                status: 401,
                code: None,
                message: "Unauthorized".into()
            }
        );
        assert_eq!(
            classify(
                400,
                None,
                r#"{"message": "Invalid Form Body", "code": 50035}"#
            ),
            Reply::Refused {
                status: 400,
                message: "Invalid Form Body".into()
            }
        );
        assert_eq!(message_id(r#"{"id": "1234"}"#).as_deref(), Some("1234"));
        assert_eq!(message_id(r#"{"id": 99}"#).as_deref(), Some("99"));
        assert_eq!(message_id("{}"), None);
    }

    #[test]
    fn endpoints_post_with_wait_and_edit_a_message() {
        let http = Http::new(None);
        let url = "https://discord.com/api/webhooks/1/tok";
        assert_eq!(http.endpoint(url, None), format!("{url}?wait=true"));
        assert_eq!(http.endpoint(url, Some("77")), format!("{url}/messages/77"));
        let mock = Http::new(Some("http://127.0.0.1:9/".into()));
        assert_eq!(
            mock.endpoint("https://canary.discord.com/api/webhooks/1/tok", Some("7")),
            "http://127.0.0.1:9/api/webhooks/1/tok/messages/7"
        );
    }

    #[test]
    fn the_multipart_body_parses_back() {
        let payload = json!({"embeds": [{"title": "第 1 報｜M 4.3"}]});
        let png = [0x89, b'P', b'N', b'G', 0, 1, 2, b'\r', b'\n', 0xff];
        let (content_type, body) = multipart(&payload, Some(&png));
        let parts = parse_multipart(&content_type, &body).expect("well-formed");
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].name, "payload_json");
        assert_eq!(parts[0].content_type.as_deref(), Some("application/json"));
        let back: Value = serde_json::from_slice(&parts[0].data).expect("json");
        assert_eq!(back, payload);
        assert_eq!(parts[1].name, "files[0]");
        assert_eq!(parts[1].filename.as_deref(), Some("report.png"));
        assert_eq!(parts[1].content_type.as_deref(), Some("image/png"));
        assert_eq!(parts[1].data, png);

        let (content_type, body) = multipart(&payload, None);
        let parts = parse_multipart(&content_type, &body).expect("well-formed");
        assert_eq!(parts.len(), 1);
    }

    #[test]
    fn the_boundary_avoids_the_content() {
        let a = boundary(&[b"x"]);
        let b = boundary(&[b"x"]);
        assert_ne!(a, b);
        assert!(a.starts_with("qn-discord-"));
    }
}
