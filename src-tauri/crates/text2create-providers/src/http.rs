//! The HTTP client shared by the adapters (ADR-0022).

use std::io;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::Arc;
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
    /// Where plain HTTP goes, or `None` for HTTPS.
    plain: Option<PlainHttp>,
}

/// The hosts that a plain HTTP endpoint may have. Plain HTTP is not
/// encrypted, so it is used only where the network is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlainHttp {
    /// This computer: `localhost`, `127.0.0.1`, or `::1`.
    Local,
    /// A computer of the user's Tailscale network, whose traffic Tailscale
    /// encrypts (ADR-0026): an address in `100.64.0.0/10` or
    /// `fd7a:115c:a1e0::/48`, or a name under `.ts.net` that resolves only
    /// to such addresses.
    Tailscale,
}

impl Endpoint {
    /// Accepts an HTTPS URL, or an HTTP URL on this computer, without
    /// credentials, query, or fragment.
    pub(crate) fn parse(url: &str) -> Result<Self, ProviderError> {
        Self::parse_allowing(url, false)
    }

    /// Like [`Endpoint::parse`], and with `tailscale`, also plain HTTP to a
    /// computer of the user's Tailscale network ([`PlainHttp::Tailscale`]).
    pub(crate) fn parse_allowing(url: &str, tailscale: bool) -> Result<Self, ProviderError> {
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
        let plain = match parsed.scheme() {
            "https" => None,
            "http" if is_local(&parsed) => Some(PlainHttp::Local),
            "http" if tailscale && is_tailscale(&parsed) => Some(PlainHttp::Tailscale),
            "http" if tailscale => {
                return Err(invalid(
                    "must use HTTPS, unless it is on this computer or in your Tailscale network",
                ));
            }
            _ => return Err(invalid("must use HTTPS")),
        };
        Ok(Self {
            base: parsed.as_str().trim_end_matches('/').to_owned(),
            plain,
        })
    }

    /// Whether the endpoint is plain HTTP on this computer.
    pub(crate) fn is_local(&self) -> bool {
        self.plain == Some(PlainHttp::Local)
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
            .https_only(self.plain.is_none());
        if self.plain.is_some() {
            builder = builder.no_proxy();
        }
        if self.plain == Some(PlainHttp::Tailscale) {
            // A `.ts.net` name is used only if it resolves to Tailscale
            // addresses, so plain HTTP never leaves the Tailscale network.
            builder = builder.dns_resolver(Arc::new(TailscaleOnly));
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

/// The Tailscale address ranges: `100.64.0.0/10` and `fd7a:115c:a1e0::/48`.
pub(crate) fn is_tailscale_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            a == 100 && (64..128).contains(&b)
        }
        IpAddr::V6(ip) => ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

/// Whether a URL's host is a Tailscale address or a name under `.ts.net`.
fn is_tailscale(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    if let Ok(ip) = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
    {
        return is_tailscale_address(ip);
    }
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    name.len() > ".ts.net".len() && name.ends_with(".ts.net")
}

/// Resolves names with the system, and refuses a name that resolves to any
/// address outside Tailscale's ranges.
struct TailscaleOnly;

impl reqwest::dns::Resolve for TailscaleOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let name = name.as_str().to_owned();
        Box::pin(async move {
            let addresses = tokio::task::spawn_blocking(move || {
                (name.as_str(), 0)
                    .to_socket_addrs()
                    .map(Iterator::collect::<Vec<SocketAddr>>)
            })
            .await
            .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)??;
            tailscale_only(addresses)
                .map(|a| Box::new(a.into_iter()) as reqwest::dns::Addrs)
                .map_err(|e| e.into())
        })
    }
}

/// The addresses, if every one is a Tailscale address.
fn tailscale_only(addresses: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, io::Error> {
    if !addresses.is_empty() && addresses.iter().all(|a| is_tailscale_address(a.ip())) {
        Ok(addresses)
    } else {
        Err(io::Error::other(
            "the name does not resolve to Tailscale addresses",
        ))
    }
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
        assert!(
            !Endpoint::parse("https://api.openai.com/v1")
                .unwrap()
                .is_local()
        );
        // Tailscale is only accepted where it is allowed.
        assert!(Endpoint::parse("http://100.101.102.103:11434").is_err());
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
    fn plain_http_may_reach_the_tailscale_network_where_allowed() {
        for url in [
            "http://100.101.102.103:11434",
            "http://100.64.0.1",
            "http://100.127.255.254:11434",
            "http://[fd7a:115c:a1e0::1]:11434",
            "http://home-mac.tail1234.ts.net:11434",
            "http://HOME.tail1234.TS.NET.:11434",
            "http://127.0.0.1:11434",
            "https://ollama.example.com",
        ] {
            let endpoint = Endpoint::parse_allowing(url, true).unwrap();
            endpoint.client().unwrap();
        }
        assert_eq!(
            Endpoint::parse_allowing("http://100.64.0.1", true)
                .unwrap()
                .plain,
            Some(PlainHttp::Tailscale)
        );
        for url in [
            "http://192.168.1.20:11434",
            "http://10.0.0.5:11434",
            "http://100.63.255.255:11434",
            "http://100.128.0.1:11434",
            "http://[fd7a:115c:a1e1::1]:11434",
            "http://ts.net:11434",
            "http://home.ts.net.example.com:11434",
            "http://home.example.com:11434",
        ] {
            let error = Endpoint::parse_allowing(url, true).unwrap_err();
            assert!(
                matches!(&error, ProviderError::InvalidRequest { reason } if reason.contains("Tailscale")),
                "{url}: {error:?}"
            );
        }
    }

    #[test]
    fn tailscale_names_must_resolve_only_to_tailscale_addresses() {
        let at = |ip: &str| SocketAddr::new(ip.parse().unwrap(), 11434);
        assert!(tailscale_only(vec![at("100.101.102.103"), at("fd7a:115c:a1e0::5")]).is_ok());
        assert!(tailscale_only(vec![at("100.101.102.103"), at("93.184.216.34")]).is_err());
        assert!(tailscale_only(vec![at("192.168.1.2")]).is_err());
        assert!(tailscale_only(Vec::new()).is_err());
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
