//! The HTTP client shared by the adapters (ADR-0022).

use std::net::IpAddr;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::{Client, Response, Url};
use text2create_ai::ProviderError;

/// The longest wait for a connection to the provider.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// The most bytes read of an error response or another short response.
pub(crate) const MAX_SHORT_BODY_BYTES: usize = 64 * 1024;

/// The longest delay before a retry that is taken from a response; longer
/// values are not trusted.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(3600);

/// A provider's API base URL, such as `https://api.openai.com/v1`.
#[derive(Debug, Clone)]
pub(crate) struct Endpoint {
    /// The URL without a trailing slash.
    base: String,
    /// Whether it is plain HTTP on this computer (`localhost`, `127.0.0.1`,
    /// or `::1`), which is only used for local servers and tests.
    local: bool,
}

impl Endpoint {
    /// Accepts an HTTPS URL, or an HTTP URL on this computer, without
    /// credentials, query, or fragment.
    pub(crate) fn parse(url: &str) -> Result<Self, ProviderError> {
        let invalid = |reason: &str| ProviderError::InvalidRequest {
            reason: format!("the provider endpoint {reason}"),
        };
        let parsed = Url::parse(url).map_err(|_| invalid("is not a valid URL"))?;
        if !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(invalid(
                "must not contain credentials, a query, or a fragment",
            ));
        }
        let local = match parsed.scheme() {
            "https" => false,
            "http" if is_local(&parsed) => true,
            _ => return Err(invalid("must use HTTPS")),
        };
        Ok(Self {
            base: parsed.as_str().trim_end_matches('/').to_owned(),
            local,
        })
    }

    /// Whether the endpoint is plain HTTP on this computer.
    pub(crate) fn is_local(&self) -> bool {
        self.local
    }

    /// The URL without a trailing slash.
    pub(crate) fn base(&self) -> &str {
        &self.base
    }

    /// The URL of a path below the base, such as `/responses`.
    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// A client for this endpoint. It follows no redirects, so requests and
    /// their credentials go nowhere else, and it only uses HTTPS unless the
    /// endpoint is on this computer. The time limits of whole requests are
    /// set by the caller.
    pub(crate) fn client(&self) -> Result<Client, ProviderError> {
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent(concat!("Text2Create/", env!("CARGO_PKG_VERSION")))
            .https_only(!self.local);
        if self.local {
            builder = builder.no_proxy();
        }
        builder.build().map_err(|_| ProviderError::Unavailable {
            reason: "the HTTP client could not be set up".to_owned(),
        })
    }
}

fn is_local(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// An `Authorization: Bearer` header for an API key. The header is marked
/// as sensitive, so it is redacted in debug output, and the temporary copy
/// that built it is overwritten. The header's own copy is freed, but not
/// overwritten, when the adapter is dropped.
pub(crate) fn bearer(api_key: &[u8]) -> Result<HeaderValue, ProviderError> {
    secret_header(b"Bearer ", api_key)
}

/// A header whose value is only the API key, such as Gemini's
/// `x-goog-api-key`, handled like [`bearer`].
pub(crate) fn api_key_header(api_key: &[u8]) -> Result<HeaderValue, ProviderError> {
    secret_header(b"", api_key)
}

fn secret_header(prefix: &[u8], api_key: &[u8]) -> Result<HeaderValue, ProviderError> {
    if api_key.is_empty() || !api_key.iter().all(u8::is_ascii_graphic) {
        return Err(ProviderError::Authentication);
    }
    let mut value = Vec::with_capacity(prefix.len() + api_key.len());
    value.extend_from_slice(prefix);
    value.extend_from_slice(api_key);
    let header = HeaderValue::from_bytes(&value);
    value.fill(0);
    std::hint::black_box(&value);
    let mut header = header.map_err(|_| ProviderError::Authentication)?;
    header.set_sensitive(true);
    Ok(header)
}

/// Reads a short response body, or `None` if it is longer than `limit` or
/// cannot be read.
pub(crate) async fn read_short(response: &mut Response, limit: usize) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len() + chunk.len() > limit {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
}

/// The delay that a response asks for before a retry, from `retry-after-ms`
/// or `retry-after` in seconds. Dates and implausible values are ignored.
pub(crate) fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
    };
    let delay = header("retry-after-ms")
        .map(|ms| ms / 1000.0)
        .or_else(|| header("retry-after"))?;
    (delay <= MAX_RETRY_AFTER.as_secs_f64()).then(|| Duration::from_secs_f64(delay))
}

/// The error of a request that failed without a response, or whose
/// response broke off. `timeout` is the limit that applied to it. The
/// client's own error text is not used: it is not written for users.
pub(crate) fn transport_error(error: &reqwest::Error, timeout: Duration) -> ProviderError {
    if error.is_timeout() {
        ProviderError::TimedOut { after: timeout }
    } else if error.is_connect() {
        ProviderError::Unavailable {
            reason: "it could not be reached; check the internet connection".to_owned(),
        }
    } else {
        ProviderError::Unavailable {
            reason: "the connection was interrupted".to_owned(),
        }
    }
}

/// Whether an error code from a provider can be shown: a short identifier
/// such as `invalid_json_schema`, not free text.
pub(crate) fn safe_code(code: Option<&str>) -> Option<&str> {
    code.filter(|c| {
        (1..=64).contains(&c.len())
            && c.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_must_use_https_unless_they_are_local() {
        for url in [
            "https://api.openai.com/v1",
            "https://api.openai.com/v1/",
            "http://127.0.0.1:8080/v1",
            "http://localhost:1234",
            "http://[::1]:9/v1",
        ] {
            let endpoint = Endpoint::parse(url).unwrap();
            assert!(!endpoint.url("/responses").contains("//responses"), "{url}");
            endpoint.client().unwrap();
        }
        assert!(!Endpoint::parse("https://api.openai.com/v1").unwrap().local);
        for url in [
            "http://api.openai.com/v1",
            "http://192.168.1.2/v1",
            "http://localhost.example.com/v1",
            "ftp://127.0.0.1/",
            "https://user:pass@api.openai.com/v1",
            "https://api.openai.com/v1?x=1",
            "https://api.openai.com/v1#x",
            "not a url",
        ] {
            assert!(
                matches!(
                    Endpoint::parse(url),
                    Err(ProviderError::InvalidRequest { .. })
                ),
                "{url}"
            );
        }
    }

    #[test]
    fn key_headers_are_sensitive_and_refuse_invalid_keys() {
        let header = bearer(b"sk-test-123").unwrap();
        assert!(header.is_sensitive());
        assert_eq!(header.as_bytes(), b"Bearer sk-test-123");
        assert!(!format!("{header:?}").contains("sk-test"));
        for key in [&b""[..], b"sk test", b"sk-\n", "sk-\u{e9}".as_bytes()] {
            assert_eq!(bearer(key).unwrap_err(), ProviderError::Authentication);
        }
        let header = api_key_header(b"AIza-test-123").unwrap();
        assert!(header.is_sensitive());
        assert_eq!(header.as_bytes(), b"AIza-test-123");
        assert!(!format!("{header:?}").contains("AIza"));
        assert_eq!(
            api_key_header(b"AIza test").unwrap_err(),
            ProviderError::Authentication
        );
    }

    #[test]
    fn retry_delays_come_from_the_headers_within_limits() {
        let headers = |pairs: &[(&'static str, &'static str)]| {
            let mut map = HeaderMap::new();
            for (name, value) in pairs {
                map.insert(*name, HeaderValue::from_static(value));
            }
            map
        };
        assert_eq!(
            retry_after(&headers(&[("retry-after", "20")])),
            Some(Duration::from_secs(20))
        );
        assert_eq!(
            retry_after(&headers(&[
                ("retry-after-ms", "1500"),
                ("retry-after", "9")
            ])),
            Some(Duration::from_millis(1500))
        );
        for value in ["-1", "NaN", "inf", "7200", "Wed, 21 Oct 2026 07:28:00 GMT"] {
            let mut map = HeaderMap::new();
            map.insert("retry-after", HeaderValue::from_str(value).unwrap());
            assert_eq!(retry_after(&map), None, "{value}");
        }
        assert_eq!(retry_after(&HeaderMap::new()), None);
    }

    #[test]
    fn only_identifier_codes_are_shown() {
        assert_eq!(
            safe_code(Some("invalid_json_schema")),
            Some("invalid_json_schema")
        );
        for code in [
            "",
            "Incorrect API key provided: sk-abc",
            "a b",
            &"a".repeat(65),
        ] {
            assert_eq!(safe_code(Some(code)), None, "{code}");
        }
        assert_eq!(safe_code(None), None);
    }
}
