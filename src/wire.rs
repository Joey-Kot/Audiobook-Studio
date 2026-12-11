use anyhow::{Context, Result, anyhow, ensure};
use async_stream::try_stream;
use eventsource_stream::Eventsource;
use futures_util::{Stream, StreamExt};
use regex::Regex;
use rustls::{
    ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use url::{Host, Url};

pub const MAX_RESPONSE: usize = 40 * 1024 * 1024;
pub const MAX_TEXT_RESPONSE: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkSettings {
    pub concurrency_enabled: bool,
    pub concurrency: u32,
    pub request_interval_ms: u32,
    pub http2: bool,
    pub ssl_verify: bool,
    pub timeout_enabled: bool,
    pub timeout_seconds: u32,
    pub retry_enabled: bool,
    pub max_retries: u32,
    pub retry_delay_seconds: f64,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            concurrency_enabled: true,
            concurrency: 10,
            request_interval_ms: 300,
            http2: true,
            ssl_verify: true,
            timeout_enabled: true,
            timeout_seconds: 120,
            retry_enabled: false,
            max_retries: 3,
            retry_delay_seconds: 0.5,
        }
    }
}

impl NetworkSettings {
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.concurrency > 0,
            "Maximum concurrency must be greater than zero."
        );
        ensure!(
            self.timeout_seconds > 0,
            "The timeout must be greater than zero."
        );
        ensure!(
            (0.0..=f64::from(u32::MAX)).contains(&self.retry_delay_seconds),
            "The initial retry delay is out of range."
        );
        Ok(())
    }

    pub fn parallelism(self) -> usize {
        if self.concurrency_enabled {
            self.concurrency as usize
        } else {
            1
        }
    }

    pub fn timeout(self) -> Option<Duration> {
        self.timeout_enabled
            .then(|| Duration::from_secs(self.timeout_seconds.into()))
    }

    pub fn limit_timeout(self, timeout: Duration) -> Duration {
        self.timeout().map_or(timeout, |global| timeout.min(global))
    }

    pub fn retry_wait(
        self,
        retries: u32,
        error: &anyhow::Error,
        safely_repeatable: bool,
    ) -> Option<Duration> {
        // A returned audio URL gets its own retry budget. Do not replay the submission afterward.
        if !self.retry_enabled || retries >= self.max_retries || error.is::<AudioRetrievalFailure>()
        {
            return None;
        }
        let response = error.downcast_ref::<UpstreamStatus>();
        let retryable = error.is::<ConnectFailure>()
            || response.is_some_and(|response| response.status == 429)
            || safely_repeatable && (is_uncertain(error) || error.is::<ExpiredResult>());
        retryable.then(|| {
            let max_delay = Duration::from_secs(u32::MAX.into());
            let backoff = self.retry_delay_seconds * 2f64.powi(retries.min(63) as i32);
            let delay = Duration::from_secs_f64(backoff.min(max_delay.as_secs_f64()));
            delay
                .max(
                    response
                        .and_then(|response| response.retry_after)
                        .unwrap_or_default(),
                )
                .min(max_delay)
        })
    }
}

pub struct RequestPacer {
    interval_ms: AtomicU32,
    last_start: tokio::sync::Mutex<Option<tokio::time::Instant>>,
    changed: tokio::sync::Notify,
}

impl RequestPacer {
    pub fn new(interval_ms: u32) -> Self {
        Self {
            interval_ms: AtomicU32::new(interval_ms),
            last_start: tokio::sync::Mutex::new(None),
            changed: tokio::sync::Notify::new(),
        }
    }

    pub fn set_interval(&self, interval_ms: u32) {
        self.interval_ms.store(interval_ms, Ordering::Relaxed);
        self.changed.notify_waiters();
    }

    pub async fn wait(&self) {
        let mut last = self.last_start.lock().await;
        while let Some(previous) = *last {
            let changed = self.changed.notified();
            let interval = Duration::from_millis(self.interval_ms.load(Ordering::Relaxed).into());
            let next = previous + interval;
            if next <= tokio::time::Instant::now() {
                break;
            }
            // Recheck after waking: a delayed worker must not release a burst of requests.
            tokio::select! {
                _ = tokio::time::sleep_until(next) => {}
                _ = changed => {}
            }
        }
        *last = Some(tokio::time::Instant::now());
    }
}

struct PublicDns;

impl reqwest::dns::Resolve for PublicDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let addresses: Vec<_> = addresses(name.as_str(), 0)
                .await?
                .into_iter()
                .filter(|address| public_address(address.ip()))
                .collect();
            if addresses.is_empty() {
                return Err(io::Error::other("取件地址必须解析到公网 IP").into());
            }
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

pub async fn addresses(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    Ok(
        tokio::net::lookup_host((host.trim_matches(['[', ']']), port))
            .await?
            .collect(),
    )
}

fn public_address(ip: IpAddr) -> bool {
    if cfg!(test) && ip.is_loopback() {
        return true;
    }
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..=127).contains(&b))
                || (a == 192 && b == 0 && matches!(c, 0 | 2))
                || (a == 198 && matches!(b, 18 | 19)))
        }
        IpAddr::V6(ip) => {
            if let Some(ip) = ip.to_ipv4_mapped() {
                return public_address(ip.into());
            }
            let bits = ip.segments();
            bits[0] & 0xe000 == 0x2000
                && !(bits[0] == 0x2001 && (bits[1] <= 0x01ff || bits[1] == 0x0db8))
                && bits[0] != 0x2002
        }
    }
}

pub fn validate_url(raw: &str, websocket: bool) -> Result<Url> {
    let url = Url::parse(raw).context("端点必须是完整 URL")?;
    check_url(&url, websocket)?;
    Ok(url)
}

pub fn check_url(url: &Url, websocket: bool) -> Result<()> {
    let schemes = if websocket {
        ["ws", "wss"]
    } else {
        ["http", "https"]
    };
    ensure!(
        schemes.contains(&url.scheme()),
        "端点须使用 {} 或 {}",
        schemes[0],
        schemes[1]
    );
    ensure!(
        url.username().is_empty() && url.password().is_none() && url.fragment().is_none(),
        "端点 URL 不能包含用户凭据或锚点"
    );
    ensure!(url.host().is_some(), "端点缺少主机名");
    Ok(())
}

pub fn check_download_url(url: &Url) -> Result<()> {
    check_url(url, false)?;
    match url.host().context("取件地址缺少主机名")? {
        Host::Ipv4(ip) => ensure!(public_address(ip.into()), "取件地址须使用公网 IP"),
        Host::Ipv6(ip) => ensure!(public_address(ip.into()), "取件地址须使用公网 IP"),
        Host::Domain(_) => (),
    }
    Ok(())
}

#[cfg(test)]
pub fn client() -> Result<reqwest::Client> {
    http_client(NetworkSettings::default())
}

pub fn http_client(network: NetworkSettings) -> Result<reqwest::Client> {
    Ok(client_builder(network).build()?)
}

pub fn download_client(network: NetworkSettings) -> Result<reqwest::Client> {
    Ok(client_builder(network)
        .dns_resolver(Arc::new(PublicDns))
        .build()?)
}

fn client_builder(network: NetworkSettings) -> reqwest::ClientBuilder {
    let mut client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .retry(reqwest::retry::never())
        .danger_accept_invalid_certs(!network.ssl_verify);
    if !network.http2 {
        client = client.http1_only();
    }
    if let Some(timeout) = network.timeout() {
        client = client.timeout(timeout);
    }
    client
}

pub fn websocket_tls(network: NetworkSettings) -> Option<Arc<ClientConfig>> {
    if network.ssl_verify {
        return None;
    }
    let config = ClientConfig::builder();
    let verifier = UnverifiedServer(config.crypto_provider().signature_verification_algorithms);
    let config = config
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Some(Arc::new(config))
}

#[derive(Debug)]
struct UnverifiedServer(WebPkiSupportedAlgorithms);

impl ServerCertVerifier for UnverifiedServer {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(message, cert, signature, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, signature, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}

pub fn check_config_query(url: &Url) -> Result<()> {
    for (name, _) in url.query_pairs() {
        ensure!(
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "key"
                    | "api_key"
                    | "api-key"
                    | "access_token"
                    | "token"
                    | "tok"
                    | "authorization"
                    | "x-amz-signature"
            ),
            "URL 的 {name} 需在凭据配置中设置"
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub struct UpstreamStatus {
    pub status: u16,
    pub retry_after: Option<Duration>,
}

impl UpstreamStatus {
    pub fn from_headers(status: u16, headers: &reqwest::header::HeaderMap) -> Self {
        let retry_after = headers
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| {
                value
                    .parse::<u64>()
                    .ok()
                    .map(Duration::from_secs)
                    .or_else(|| {
                        httpdate::parse_http_date(value).ok().map(|date| {
                            date.duration_since(std::time::SystemTime::now())
                                .unwrap_or_default()
                        })
                    })
            });
        Self {
            status,
            retry_after,
        }
    }
}

impl std::fmt::Display for UpstreamStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "厂商返回 HTTP {}", self.status)
    }
}

impl std::error::Error for UpstreamStatus {}

#[derive(Debug, thiserror::Error)]
#[error("请求发送后未收到完整响应，请检查厂商任务或确认重试")]
pub struct Uncertain;

#[derive(Debug, thiserror::Error)]
#[error("无法连接厂商服务：{0}")]
pub struct ConnectFailure(pub String);

#[derive(Debug, thiserror::Error)]
#[error("厂商取件响应 HTTP {0}，可重新查询音频地址")]
pub struct ExpiredResult(pub u16);

#[derive(Debug, thiserror::Error)]
#[error("厂商已返回音频地址，但取件失败")]
pub struct AudioRetrievalFailure;

pub fn is_uncertain(error: &anyhow::Error) -> bool {
    error.is::<Uncertain>()
        || error.is::<AudioRetrievalFailure>()
        || error
            .downcast_ref::<UpstreamStatus>()
            .is_some_and(|status| (500..600).contains(&status.status))
}

pub async fn send(request: reqwest::RequestBuilder, paid: bool) -> Result<reqwest::Response> {
    request.send().await.map_err(|error| {
        if error.is_connect() {
            ConnectFailure(error.without_url().to_string()).into()
        } else if error.is_timeout() || paid && !error.is_builder() {
            anyhow!(Uncertain)
        } else {
            anyhow!("无法连接厂商服务：{}", error.without_url())
        }
    })
}

pub fn check_status(response: &reqwest::Response) -> Result<()> {
    if response.status().is_success() {
        return Ok(());
    }
    Err(UpstreamStatus::from_headers(response.status().as_u16(), response.headers()).into())
}

pub async fn bytes(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    ensure!(
        response.content_length().is_none_or(|n| n <= limit as u64),
        "厂商响应超出大小限制"
    );
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Uncertain)? {
        ensure!(chunk.len() <= limit - body.len(), "厂商响应超出大小限制");
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub struct Event {
    pub name: String,
    pub data: String,
}

pub fn sse(response: reqwest::Response, limit: usize) -> impl Stream<Item = Result<Event>> {
    try_stream! {
        let mut total = 0;
        let chunks = response.bytes_stream().map(move |result| {
            let chunk = result.map_err(|_| anyhow!(Uncertain))?;
            total += chunk.len();
            ensure!(total <= limit, "厂商事件流超出大小限制");
            Ok::<_, anyhow::Error>(chunk)
        });
        let events = chunks.eventsource();
        futures_util::pin_mut!(events);
        while let Some(event) = events.next().await {
            let event = event.map_err(|error| match error {
                eventsource_stream::EventStreamError::Transport(error) => error,
                _ => anyhow!("无法解析厂商 SSE 事件"),
            })?;
            yield Event { name: event.event, data: event.data };
        }
    }
}

pub fn json_stream(response: reqwest::Response, lines: bool) -> impl Stream<Item = Result<Value>> {
    try_stream! {
        let mut chunks = response.bytes_stream();
        let mut pending = Vec::new();
        let mut total = 0;
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk.map_err(|_| Uncertain)?;
            total += chunk.len();
            if total > MAX_RESPONSE { Err(anyhow!("厂商 JSON 流超出大小限制"))?; }
            pending.extend_from_slice(&chunk);
            if lines {
                let mut used = 0;
                for line in pending.split_inclusive(|&byte| byte == b'\n') {
                    if !line.ends_with(b"\n") { break; }
                    if !line.iter().all(u8::is_ascii_whitespace) {
                        yield serde_json::from_slice(line).context("无法解析厂商 JSON 行")?;
                    }
                    used += line.len();
                }
                pending.drain(..used);
            } else {
                let mut values = serde_json::Deserializer::from_slice(&pending).into_iter();
                let used = loop {
                    match values.next() {
                        Some(Ok(value)) => yield value,
                        Some(Err(error)) if !error.is_eof() => Err(anyhow!("无法解析厂商连续 JSON"))?,
                        _ => break values.byte_offset(),
                    }
                };
                pending.drain(..used);
            }
        }
        if !pending.iter().all(u8::is_ascii_whitespace) {
            yield serde_json::from_slice(&pending).map_err(|_| Uncertain)?;
        }
    }
}

pub fn redact(material: &str) -> String {
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"(?i)\bBearer\s+[A-Za-z0-9_.~+/-]{8,}=*|\b(?:sk[-_](?:proj-|ant-)?[a-z0-9_-]{12,}|AIza[a-z0-9_-]{25,}|eyJ[a-z0-9_-]+\.[a-z0-9_-]+\.[a-z0-9_-]+)\b"#
    ).unwrap()
    });
    static FIELDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"(?i)\b((?:authorization|api[-_]?key|secret[-_]?key|api[-_]?secret|subscription[-_]?key|x-api-key|xi-api-key|access[-_]?token|client[-_]?secret|password|token|tok|x-amz-signature)["']?\s*[:=]\s*)(?:"[^"\r\n]+"|'[^'\r\n]+'|[A-Za-z0-9_.~+/-]{8,}=*)"#
    ).unwrap()
    });
    static PRIVATE_KEYS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?s)-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----.*?-----END (?:[A-Z0-9]+ )*PRIVATE KEY-----"
    ).unwrap()
    });
    let material = PRIVATE_KEYS.replace_all(material, "[REDACTED PRIVATE KEY]");
    let material = TOKENS.replace_all(&material, "Bearer [REDACTED]");
    FIELDS.replace_all(&material, "${1}[REDACTED]").into_owned()
}

pub fn diagnostic(message: &str, limit: usize) -> String {
    redact(message).chars().take(limit).collect()
}
