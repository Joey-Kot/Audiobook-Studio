use super::Options;
use crate::wire;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};
use url::{Host, Url};

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    pub schema_version: u32,
    pub name: String,
    pub transport: Transport,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub input_limit: InputLimit,
    #[serde(default)]
    pub options: BTreeMap<String, OptionDef>,
    pub request: Request,
    pub response: Response,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prepare: Vec<Stage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit: Option<StageOutput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<Poll>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<Session>,
    /// Maximum simultaneous segment synthesis workflows per engine. Omit to use the global limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concurrency: Option<u32>,
    #[serde(default = "timeout")]
    pub timeout_seconds: u64,
}

fn timeout() -> u64 {
    120
}
fn interval() -> u64 {
    2
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    Http,
    Sse,
    JsonLines,
    JsonStream,
    Async,
    Websocket,
}

#[derive(Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Auth {
    #[default]
    None,
    Bearer {
        credential_ref: String,
    },
    Header {
        name: String,
        credential_ref: String,
    },
    Query {
        name: String,
        credential_ref: String,
    },
    Form {
        name: String,
        credential_ref: String,
    },
    Basic {
        username: String,
        credential_ref: String,
    },
    OAuthClient {
        token_url: String,
        client_id: String,
        credential_ref: String,
        scope: Option<String>,
    },
    GoogleServiceAccount {
        credential_ref: String,
        scope: Option<String>,
    },
    SigV4 {
        region: String,
        service: String,
        access_key_ref: String,
        credential_ref: String,
        token_ref: Option<String>,
    },
    Tc3 {
        service: String,
        secret_id_ref: String,
        credential_ref: String,
        token_ref: Option<String>,
    },
    Xfyun {
        api_key_ref: String,
        credential_ref: String,
    },
}

impl Auth {
    pub fn refs(&self) -> Vec<&str> {
        let (primary, secondary, token) = match self {
            Self::None => return Vec::new(),
            Self::SigV4 {
                credential_ref,
                access_key_ref,
                token_ref,
                ..
            } => (credential_ref, Some(access_key_ref), token_ref.as_ref()),
            Self::Tc3 {
                credential_ref,
                secret_id_ref,
                token_ref,
                ..
            } => (credential_ref, Some(secret_id_ref), token_ref.as_ref()),
            Self::Xfyun {
                credential_ref,
                api_key_ref,
            } => (credential_ref, Some(api_key_ref), None),
            Self::Bearer { credential_ref }
            | Self::Header { credential_ref, .. }
            | Self::Query { credential_ref, .. }
            | Self::Form { credential_ref, .. }
            | Self::Basic { credential_ref, .. }
            | Self::OAuthClient { credential_ref, .. }
            | Self::GoogleServiceAccount { credential_ref, .. } => (credential_ref, None, None),
        };
        std::iter::once(primary)
            .chain(secondary)
            .chain(token)
            .map(String::as_str)
            .collect()
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Character,
    Utf8Bytes,
    MinimaxChinese,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Measure {
    #[default]
    SegmentText,
    RenderedBody,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InputLimit {
    pub unit: Unit,
    #[serde(default)]
    pub measure: Measure,
    pub max_exclusive: usize,
}

impl Default for InputLimit {
    fn default() -> Self {
        Self {
            unit: Unit::Character,
            measure: Measure::SegmentText,
            max_exclusive: 501,
        }
    }
}

impl InputLimit {
    pub fn count(&self, text: &str) -> usize {
        match self.unit {
            Unit::Character => text.chars().count(),
            Unit::Utf8Bytes => text.len(),
            Unit::MinimaxChinese => text
                .chars()
                .map(|c| match c as u32 {
                    0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af => 2,
                    _ => 1,
                })
                .sum(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OptionType {
    Text,
    Integer,
    Number,
    Boolean,
    Select,
    MultiSelect,
    Object,
    Array,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OptionDef {
    pub label: String,
    #[serde(rename = "type")]
    pub kind: OptionType,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<Value>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    #[serde(default)]
    pub choices: Vec<Value>,
    pub when: Option<Condition>,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub option: String,
    pub equals: Value,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub method: Method,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subdomain: Option<Subdomain>,
    #[serde(default)]
    pub path: Vec<Value>,
    #[serde(default)]
    pub query: Options,
    #[serde(default)]
    pub headers: Options,
    #[serde(default)]
    pub array_encoding: ArrayEncoding,
    #[serde(default)]
    pub body: Body,
    pub auth: Option<Auth>,
    pub idempotency_header: Option<String>,
}

/// Prepends one DNS label to the fixed hostname in `url`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Subdomain {
    #[serde(rename = "$option")]
    pub option: String,
}

fn dns_label(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() <= 63
        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

impl Subdomain {
    fn label<'a>(&self, value: &'a Value) -> Result<&'a str> {
        value
            .as_str()
            .filter(|label| dns_label(label))
            .with_context(|| {
                format!(
                    "子域名参数 {} 需要单个 DNS 名称段，请填写 1 至 63 个英文字母、数字或连字符",
                    self.option
                )
            })
    }
}

impl Request {
    fn subdomain_root(url: &Url) -> Result<&str> {
        let Some(Host::Domain(host)) = url.host() else {
            bail!("配置子域名时，request.url 需要 DNS 域名");
        };
        let domain = host.strip_suffix('.').unwrap_or(host);
        ensure!(
            domain.len() <= 251 && domain.split('.').all(dns_label),
            "配置子域名时，request.url 需要有效的固定域名"
        );
        Ok(host)
    }

    pub fn resolved_url(&self, options: &Options) -> Result<Url> {
        let mut url = Url::parse(&self.url).context("请求 URL 无效")?;
        if let Some(subdomain) = &self.subdomain {
            let value = options
                .get(&subdomain.option)
                .with_context(|| format!("请填写子域名参数 {}", subdomain.option))?;
            let host = format!(
                "{}.{}",
                subdomain.label(value)?,
                Self::subdomain_root(&url)?
            );
            ensure!(host.trim_end_matches('.').len() <= 253, "最终主机名过长");
            url.set_host(Some(&host)).context("最终主机名无效")?;
        }
        Ok(url)
    }

    fn origin_template(&self) -> Option<String> {
        let url = Url::parse(&self.url).ok()?;
        let origin = url.origin().ascii_serialization();
        if let Some(subdomain) = &self.subdomain {
            let (scheme, host) = origin.split_once("://")?;
            return Some(format!("{scheme}://{{{}}}.{host}", subdomain.option));
        }
        Some(origin)
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "UPPERCASE")]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArrayEncoding {
    #[default]
    Repeat,
    Csv,
    Json,
}

#[derive(Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Body {
    #[default]
    Empty,
    Json {
        value: Value,
    },
    Text {
        value: Value,
    },
    Ssml {
        template: String,
    },
    Form {
        fields: Options,
    },
    Multipart {
        #[serde(default)]
        fields: Options,
        #[serde(default)]
        files: Vec<Part>,
    },
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub field: String,
    pub filename: String,
    pub mime: String,
    pub value: Value,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub request: Request,
    pub output: StageOutput,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StageOutput {
    pub success: Option<Match>,
    pub error: Option<Match>,
    pub error_message: Option<Pointer>,
    #[serde(default)]
    pub captures: BTreeMap<String, Location>,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum Location {
    Json { pointer: String },
    Header { header: String },
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pointer {
    pub pointer: String,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Match {
    pub pointer: String,
    pub equals: Value,
}

impl Match {
    pub fn agrees(&self, value: &Value) -> bool {
        value.pointer(&self.pointer) == Some(&self.equals)
    }
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Poll {
    pub request: Request,
    pub task_id: String,
    pub done: Match,
    pub failed: Option<Match>,
    #[serde(default = "interval")]
    pub interval_seconds: u64,
    #[serde(default)]
    pub captures: BTreeMap<String, Location>,
    #[serde(default)]
    pub prepare_result: Vec<Stage>,
    pub result_request: Option<Request>,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub subprotocol: Option<String>,
    #[serde(default)]
    pub start: Vec<Value>,
    pub ready: Option<Match>,
    pub input: Vec<Value>,
    #[serde(default)]
    pub finish: Vec<Value>,
    #[serde(default)]
    pub binary_audio: bool,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Response {
    #[serde(default)]
    pub http_status: Vec<u16>,
    pub success: Option<Match>,
    pub error: Option<Match>,
    pub error_message: Option<Pointer>,
    pub audio: AudioResult,
    pub complete: Option<Match>,
    pub summary: Option<Match>,
    #[serde(default)]
    pub use_summary: bool,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioResult {
    pub pointer: Option<String>,
    pub decode: Decode,
    pub format: Option<String>,
    pub pcm: Option<Pcm>,
    pub archive_entry: Option<String>,
    pub mime_pointer: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Decode {
    Raw,
    Base64,
    Hex,
    Url,
    ZipUrl,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pcm {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits: u16,
    #[serde(default)]
    pub big_endian: bool,
    #[serde(default)]
    pub unsigned: bool,
}

pub fn check_header(key: &str) -> Result<()> {
    reqwest::header::HeaderName::from_bytes(key.as_bytes()).context("无效的请求头名称")?;
    ensure!(
        ![
            "host",
            "content-length",
            "connection",
            "upgrade",
            "transfer-encoding",
            "proxy-authorization",
            "cookie",
            "set-cookie",
            "accept-encoding"
        ]
        .contains(&key.to_ascii_lowercase().as_str())
            && !key.to_ascii_lowercase().starts_with("sec-"),
        "受保护的请求头 {key}"
    );
    Ok(())
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

fn json_pointer(value: &str) -> Result<()> {
    ensure!(
        value.is_empty() || value.starts_with('/'),
        "JSON 指针须从 / 开始"
    );
    Ok(())
}

fn check_match(rule: Option<&Match>) -> Result<()> {
    if let Some(rule) = rule {
        json_pointer(&rule.pointer)?;
    }
    Ok(())
}

impl OptionDef {
    fn check(&self, name: &str, value: &Value) -> Result<()> {
        let valid_type = match self.kind {
            OptionType::Text => value.as_str().is_some(),
            OptionType::Integer => value.is_i64() || value.is_u64(),
            OptionType::Number => value.is_number(),
            OptionType::Boolean => value.is_boolean(),
            OptionType::Select => self.choices.contains(value),
            OptionType::MultiSelect => value
                .as_array()
                .is_some_and(|values| values.iter().all(|value| self.choices.contains(value))),
            OptionType::Object => value.is_object(),
            OptionType::Array => value.is_array(),
        };
        ensure!(valid_type, "朗读参数 {name} 的类型或取值无效");
        if let Some(number) = value.as_f64() {
            ensure!(
                self.min.is_none_or(|min| number >= min)
                    && self.max.is_none_or(|max| number <= max),
                "朗读参数 {name} 超出范围"
            );
        }
        Ok(())
    }
}

fn whole_number(value: &Value) -> Option<i128> {
    if let Some(value) = value.as_u64() {
        return Some(i128::from(value));
    }
    if let Some(value) = value.as_i64() {
        return Some(i128::from(value));
    }
    let value = value.as_f64()?;
    // Compare within the JSON integer range without rounding existing integers to f64.
    if (i64::MIN as f64..u64::MAX as f64).contains(&value) && value.fract() == 0.0 {
        Some(value as i128)
    } else {
        None
    }
}

impl Provider {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == 1,
            "不支持 schema_version {}",
            self.schema_version
        );
        ensure!(
            !self.name.trim().is_empty() && self.name.chars().count() <= 100,
            "Provider 名称无效"
        );
        ensure!(
            (2..=1_000_001).contains(&self.input_limit.max_exclusive),
            "input_limit.max_exclusive 超出范围"
        );
        ensure!(
            self.concurrency != Some(0) && (5..=1800).contains(&self.timeout_seconds),
            "Provider 并发数或超时超出范围"
        );
        ensure!(
            self.options.len() <= 64 && self.prepare.len() <= 5,
            "朗读参数或准备阶段过多"
        );
        for (name, spec) in &self.options {
            ensure!(
                identifier(name) && !spec.label.trim().is_empty(),
                "无效的朗读参数声明 {name}"
            );
            ensure!(
                spec.min.zip(spec.max).is_none_or(|(min, max)| min <= max),
                "{name} 的范围无效"
            );
            if let Some(value) = &spec.default {
                spec.check(name, value)?;
            }
            if matches!(spec.kind, OptionType::Select | OptionType::MultiSelect) {
                ensure!(!spec.choices.is_empty(), "请为 {name} 提供候选值");
            }
            if let Some(condition) = &spec.when {
                let control = self
                    .options
                    .get(&condition.option)
                    .context("when.option 未声明")?;
                ensure!(control.when.is_none(), "when.option 须引用无条件的朗读参数");
                control.check(&condition.option, &condition.equals)?;
            }
        }
        let ws = self.transport == Transport::Websocket;
        let root = wire::validate_url(&self.request.url, ws)?;
        let mut captures = BTreeSet::new();
        for stage in &self.prepare {
            self.check_stage(stage, &root, &mut captures)?;
        }
        self.check_request(&self.request, ws, &root, &captures)
            .context("request")?;
        if let Transport::Async = self.transport {
            let submit = self.submit.as_ref().context("异步工作流需要 submit")?;
            let poll = self.poll.as_ref().context("异步工作流需要 poll")?;
            ensure!(
                submit.captures.contains_key(&poll.task_id),
                "poll.task_id 须由 submit 捕获"
            );
            submit.validate(&mut captures)?;
            let mut resume_captures = BTreeSet::from([poll.task_id.clone()]);
            self.check_request(&poll.request, false, &root, &resume_captures)
                .context("poll.request")?;
            json_pointer(&poll.done.pointer)?;
            check_match(poll.failed.as_ref())?;
            ensure!(poll.prepare_result.len() <= 5, "取件准备阶段过多");
            validate_captures(&poll.captures, &mut resume_captures)?;
            for stage in &poll.prepare_result {
                self.check_stage(stage, &root, &mut resume_captures)?;
            }
            if let Some(request) = &poll.result_request {
                self.check_request(request, false, &root, &resume_captures)
                    .context("poll.result_request")?;
            }
            ensure!(
                poll.interval_seconds > 0 && poll.interval_seconds <= 120,
                "轮询间隔须为 1 到 120 秒"
            );
        } else {
            ensure!(
                self.submit.is_none() && self.poll.is_none(),
                "submit 和 poll 只适用于异步任务"
            );
        }
        if ws {
            let session = self.session.as_ref().context("WebSocket 需要 session")?;
            ensure!(!session.input.is_empty(), "WebSocket 会话缺少输入消息");
            ensure!(
                self.response.complete.is_some(),
                "WebSocket 会话缺少终止条件"
            );
            ensure!(
                session.binary_audio || self.response.audio.decode != Decode::Raw,
                "原始 WebSocket 音频需要启用 binary_audio"
            );
            check_match(session.ready.as_ref())?;
            for message in session
                .start
                .iter()
                .chain(&session.input)
                .chain(&session.finish)
            {
                self.check_template(message, &captures)?;
            }
        } else {
            ensure!(self.session.is_none(), "session 只适用于 WebSocket");
        }
        for rule in [
            self.response.success.as_ref(),
            self.response.error.as_ref(),
            self.response.complete.as_ref(),
            self.response.summary.as_ref(),
        ] {
            check_match(rule)?;
        }
        if let Some(rule) = &self.response.error_message {
            json_pointer(&rule.pointer)?;
        }
        let audio = &self.response.audio;
        ensure!(
            audio.decode == Decode::Raw || audio.pointer.is_some(),
            "response.audio 缺少提取指针"
        );
        ensure!(
            audio.decode != Decode::Raw
                || matches!(self.transport, Transport::Http | Transport::Websocket)
                || self
                    .poll
                    .as_ref()
                    .is_some_and(|poll| poll.result_request.is_some()),
            "结构化传输需要声明音频字段"
        );
        if let Some(pointer) = &audio.pointer {
            json_pointer(pointer)?;
        }
        if let Some(pointer) = &audio.mime_pointer {
            json_pointer(pointer)?;
        }
        if let Some(extension) = &audio.format {
            ensure!(
                crate::audio::EXTENSIONS.contains(&extension.as_str())
                    || ["pcm", "opus"].contains(&extension.as_str()),
                "音频格式 {extension} 需要专用适配器"
            );
        }
        if let Some(pcm) = &audio.pcm {
            ensure!(
                (8_000..=192_000).contains(&pcm.sample_rate)
                    && (1..=8).contains(&pcm.channels)
                    && [8, 16, 24, 32].contains(&pcm.bits),
                "PCM 位深、声道或采样率无效"
            );
        }
        ensure!(
            audio.format.as_deref() != Some("pcm") || audio.pcm.is_some(),
            "裸 PCM 需要音频规格"
        );
        ensure!(
            !self.response.use_summary || self.response.summary.is_some(),
            "需声明汇总音频的匹配条件"
        );
        Ok(())
    }

    fn check_stage(
        &self,
        stage: &Stage,
        root: &Url,
        captures: &mut BTreeSet<String>,
    ) -> Result<()> {
        self.check_request(&stage.request, false, root, captures)
            .context("阶段请求")?;
        stage.output.validate(captures)
    }

    pub fn auth_for<'a>(&'a self, request: &'a Request) -> &'a Auth {
        static NONE: Auth = Auth::None;
        request.auth.as_ref().unwrap_or_else(|| {
            let owner = Url::parse(&self.request.url).ok();
            let target = Url::parse(&request.url).ok();
            if owner.zip(target).is_some_and(|(owner, target)| {
                owner.host_str() == target.host_str()
                    && owner.port_or_known_default() == target.port_or_known_default()
                    && self.request.subdomain == request.subdomain
                    && (matches!(owner.scheme(), "https" | "wss")
                        == matches!(target.scheme(), "https" | "wss"))
            }) {
                &self.auth
            } else {
                &NONE
            }
        })
    }

    fn check_request(
        &self,
        request: &Request,
        ws: bool,
        root: &Url,
        captures: &BTreeSet<String>,
    ) -> Result<()> {
        let url = wire::validate_url(&request.url, ws)?;
        wire::check_config_query(&url)?;
        ensure!(
            !url.host_str().is_some_and(|host| host.contains(['{', '}'])),
            "主机名占位符须通过 subdomain 声明"
        );
        if let Some(subdomain) = &request.subdomain {
            Request::subdomain_root(&url)?;
            let spec = self
                .options
                .get(&subdomain.option)
                .with_context(|| format!("子域名参数 {} 尚未声明", subdomain.option))?;
            ensure!(
                spec.when.is_none()
                    && (spec.required || spec.default.is_some())
                    && matches!(spec.kind, OptionType::Text | OptionType::Select),
                "子域名参数 {} 需要无条件的文本或字符串单选，且须必填或有默认值",
                subdomain.option
            );
            if let Some(value) = &spec.default {
                subdomain.label(value)?;
            }
            if matches!(spec.kind, OptionType::Select) {
                for choice in &spec.choices {
                    subdomain.label(choice)?;
                }
            }
        }
        if ws {
            ensure!(
                matches!(request.method, Method::Get) && matches!(request.body, Body::Empty),
                "WebSocket 握手须使用 GET，消息内容在 session 中声明"
            );
        }
        let mut headers = BTreeSet::new();
        for (key, value) in &request.headers {
            check_header(key)?;
            let lower = key.to_ascii_lowercase();
            ensure!(headers.insert(lower.clone()), "请求头 {key} 重复");
            ensure!(
                ![
                    "authorization",
                    "x-api-key",
                    "api-key",
                    "xi-api-key",
                    "ocp-apim-subscription-key",
                    "x-goog-api-key",
                    "x-amz-security-token",
                    "x-tc-token"
                ]
                .contains(&lower.as_str()),
                "{key} 应通过 auth 配置"
            );
            self.check_template(value, captures)?;
        }
        if let Some(header) = &request.idempotency_header {
            check_header(header)?;
        }
        let auth = self.auth_for(request);
        for alias in auth.refs() {
            ensure!(identifier(alias), "无效的凭据引用 {alias}");
        }
        match auth {
            Auth::Header { name, .. } => check_header(name)?,
            Auth::OAuthClient { token_url, .. } => {
                wire::check_config_query(&wire::validate_url(token_url, false)?)?;
            }
            Auth::Form { .. } => ensure!(
                matches!(request.body, Body::Form { .. }),
                "表单凭据需要表单正文"
            ),
            Auth::Xfyun { .. } => ensure!(ws, "讯飞签名用于 WebSocket 握手"),
            Auth::SigV4 { .. } | Auth::Tc3 { .. } => ensure!(
                !ws && !matches!(request.body, Body::Multipart { .. }),
                "当前签名适配器需要可预先编码的 HTTP 正文"
            ),
            _ => (),
        }
        if request.auth.is_none() && url.host_str() != root.host_str() {
            ensure!(matches!(auth, Auth::None), "跨域阶段需要单独声明认证");
        }
        for value in request.path.iter().chain(request.query.values()) {
            self.check_template(value, captures)?;
        }
        match &request.body {
            Body::Json { value } | Body::Text { value } => self.check_template(value, captures)?,
            Body::Ssml { template } => {
                for part in ssml_variables(template) {
                    self.check_template(&part?.1, captures)?;
                }
            }
            Body::Form { fields } | Body::Multipart { fields, .. } => {
                for value in fields.values() {
                    self.check_template(value, captures)?;
                }
            }
            Body::Empty => (),
        }
        if let Body::Multipart { files, .. } = &request.body {
            for file in files {
                ensure!(
                    !file.filename.is_empty() && !file.filename.contains(['/', '\\', '\n', '\r']),
                    "multipart 文件名无效"
                );
                self.check_template(&file.value, captures)?;
            }
        }
        Ok(())
    }

    fn check_template(&self, value: &Value, captures: &BTreeSet<String>) -> Result<()> {
        match value {
            Value::Object(fields) if fields.keys().any(|key| key.starts_with('$')) => {
                ensure!(fields.len() == 1, "模板引用只接受一个值来源");
                let (key, value) = fields.iter().next().context("空模板引用")?;
                match key.as_str() {
                    "$input" => ensure!(value == "segment_text", "未知的 $input"),
                    "$option" => {
                        let id = value.as_str().context("$option 需要参数名称")?;
                        ensure!(self.options.contains_key(id), "未声明的参数引用 {id}");
                    }
                    "$capture" => {
                        let id = value.as_str().context("$capture 需要输出名称")?;
                        ensure!(captures.contains(id), "阶段输出 {id} 尚不可用");
                    }
                    "$task" => ensure!(value == "request_id", "未知的 $task"),
                    "$encode" => {
                        ensure!(
                            matches!(value["as"].as_str(), Some("base64" | "percent")),
                            "未知的 $encode"
                        );
                        self.check_template(
                            value.get("value").context("$encode 缺少 value")?,
                            captures,
                        )?;
                    }
                    _ => bail!("未知模板值来源 {key}"),
                }
            }
            Value::Array(values) => {
                for value in values {
                    self.check_template(value, captures)?;
                }
            }
            Value::Object(values) => {
                for value in values.values() {
                    self.check_template(value, captures)?;
                }
            }
            _ => (),
        }
        Ok(())
    }

    pub fn required_credentials(&self) -> Vec<String> {
        self.requests()
            .flat_map(|request| self.auth_for(request).refs())
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub fn binding_destinations(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut destinations = BTreeMap::<String, BTreeSet<String>>::new();
        for request in self.requests() {
            let auth = self.auth_for(request);
            let mut origins = Vec::new();
            if let Some(origin) = request.origin_template() {
                origins.push(origin);
            }
            match auth {
                Auth::OAuthClient { token_url, .. } => {
                    if let Ok(url) = Url::parse(token_url) {
                        origins.push(url.origin().ascii_serialization());
                    }
                }
                Auth::GoogleServiceAccount { .. } => {
                    origins.push("https://oauth2.googleapis.com".into())
                }
                _ => (),
            }
            for alias in auth.refs() {
                destinations
                    .entry(alias.to_owned())
                    .or_default()
                    .extend(origins.iter().cloned());
            }
        }
        destinations
    }

    fn requests(&self) -> impl Iterator<Item = &Request> {
        std::iter::once(&self.request)
            .chain(self.prepare.iter().map(|stage| &stage.request))
            .chain(self.poll.iter().map(|poll| &poll.request))
            .chain(
                self.poll
                    .iter()
                    .flat_map(|poll| poll.prepare_result.iter().map(|stage| &stage.request)),
            )
            .chain(self.poll.iter().flat_map(|poll| poll.result_request.iter()))
    }

    pub fn with_subdomain_defaults(&self, supplied: &Options) -> Result<Self> {
        let mut configured = self.clone();
        let names: BTreeSet<_> = self
            .requests()
            .filter_map(|request| {
                request
                    .subdomain
                    .as_ref()
                    .map(|subdomain| &subdomain.option)
            })
            .collect();
        if !names.is_empty() {
            let effective = self.options(supplied)?;
            for name in names {
                configured
                    .options
                    .get_mut(name)
                    .context("缺少子域名参数声明")?
                    .default = effective.get(name).cloned();
            }
        }
        Ok(configured)
    }

    pub fn options(&self, supplied: &Options) -> Result<Options> {
        ensure!(
            supplied.keys().all(|key| self.options.contains_key(key)),
            "存在未声明的朗读参数"
        );
        let mut effective = Options::new();
        for conditional in [false, true] {
            for (name, spec) in &self.options {
                if spec.when.is_some() != conditional {
                    continue;
                }
                if let Some(condition) = &spec.when
                    && effective.get(&condition.option) != Some(&condition.equals)
                {
                    continue;
                }
                let value = supplied
                    .get(name)
                    .filter(|value| !value.is_null())
                    .or(spec.default.as_ref());
                if let Some(value) = value {
                    spec.check(name, value)?;
                    ensure!(
                        !spec.required
                            || !value.as_str().is_some_and(|text| text.trim().is_empty()),
                        "请填写朗读参数 {name}"
                    );
                    effective.insert(name.clone(), value.clone());
                } else {
                    ensure!(!spec.required, "请填写朗读参数 {name}");
                }
            }
        }
        for request in self
            .requests()
            .filter(|request| request.subdomain.is_some())
        {
            request.resolved_url(&effective)?;
        }
        Ok(effective)
    }

    pub(crate) fn equivalent_options(&self, left: &Options, right: &Options) -> bool {
        left.len() == right.len()
            && left.iter().all(|(key, value)| {
                right.get(key).is_some_and(|other| {
                    value == other
                        || self
                            .options
                            .get(key)
                            .is_some_and(|spec| matches!(spec.kind, OptionType::Number))
                            && whole_number(value)
                                .is_some_and(|whole| whole_number(other) == Some(whole))
                })
            })
    }
}

impl StageOutput {
    fn validate(&self, captures: &mut BTreeSet<String>) -> Result<()> {
        check_match(self.success.as_ref())?;
        check_match(self.error.as_ref())?;
        if let Some(rule) = &self.error_message {
            json_pointer(&rule.pointer)?;
        }
        validate_captures(&self.captures, captures)
    }
}

fn validate_captures(
    output: &BTreeMap<String, Location>,
    captures: &mut BTreeSet<String>,
) -> Result<()> {
    for (name, origin) in output {
        ensure!(
            identifier(name) && captures.insert(name.clone()),
            "阶段输出 {name} 无效或重复"
        );
        match origin {
            Location::Header { header } => {
                reqwest::header::HeaderName::try_from(header)?;
            }
            Location::Json { pointer } => json_pointer(pointer)?,
        }
    }
    Ok(())
}

pub struct Values<'a> {
    pub input: &'a str,
    pub options: &'a Options,
    pub captures: &'a Options,
    pub id: &'a str,
}

impl Values<'_> {
    pub fn render(&self, template: &Value) -> Result<Option<Value>> {
        let result = match template {
            Value::Object(fields) if fields.len() == 1 => {
                let (key, value) = fields.iter().next().context("空模板")?;
                match key.as_str() {
                    "$input" => Some(Value::String(self.input.to_owned())),
                    "$option" => self
                        .options
                        .get(value.as_str().unwrap_or_default())
                        .cloned(),
                    "$capture" => Some(
                        self.captures
                            .get(value.as_str().unwrap_or_default())
                            .cloned()
                            .context("缺少前一阶段的输出")?,
                    ),
                    "$task" => Some(Value::String(self.id.to_owned())),
                    "$encode" => {
                        let Some(rendered) = self.render(&value["value"])? else {
                            return Ok(None);
                        };
                        let text = scalar(&rendered)?;
                        Some(Value::String(match value["as"].as_str() {
                            Some("base64") => STANDARD.encode(text),
                            Some("percent") => percent_encoding::utf8_percent_encode(
                                &text,
                                percent_encoding::NON_ALPHANUMERIC,
                            )
                            .to_string(),
                            _ => bail!("无效的编码方式"),
                        }))
                    }
                    _ => Some(Value::Object(self.object(fields.iter())?)),
                }
            }
            Value::Object(fields) => Some(Value::Object(self.object(fields.iter())?)),
            Value::Array(items) => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    if let Some(value) = self.render(item)? {
                        values.push(value);
                    }
                }
                Some(Value::Array(values))
            }
            literal => Some(literal.clone()),
        };
        Ok(result)
    }

    fn object<'a>(
        &self,
        fields: impl Iterator<Item = (&'a String, &'a Value)>,
    ) -> Result<serde_json::Map<String, Value>> {
        let mut result = serde_json::Map::new();
        for (key, template) in fields {
            if let Some(value) = self.render(template)? {
                result.insert(key.clone(), value);
            }
        }
        Ok(result)
    }

    pub fn fields(&self, values: &Options, array: ArrayEncoding) -> Result<Vec<(String, String)>> {
        let mut fields = Vec::new();
        for (key, value) in self.object(values.iter())? {
            match (array, &value) {
                (ArrayEncoding::Repeat, Value::Array(values)) => {
                    for value in values {
                        fields.push((key.clone(), scalar(value)?));
                    }
                }
                (ArrayEncoding::Csv, Value::Array(values)) => fields.push((
                    key,
                    values
                        .iter()
                        .map(scalar)
                        .collect::<Result<Vec<_>>>()?
                        .join(","),
                )),
                _ => fields.push((key, scalar(&value)?)),
            }
        }
        Ok(fields)
    }

    pub fn ssml(&self, template: &str) -> Result<String> {
        let mut text = String::new();
        let mut cursor = 0;
        for variable in ssml_variables(template) {
            let (span, value) = variable?;
            text.push_str(&template[cursor..span.start()]);
            let value = self
                .render(&value)?
                .context("SSML 引用了未填写的可选字段")?;
            for character in scalar(&value)?.chars() {
                match character {
                    '&' => text.push_str("&amp;"),
                    '<' => text.push_str("&lt;"),
                    '>' => text.push_str("&gt;"),
                    '\'' => text.push_str("&apos;"),
                    '"' => text.push_str("&quot;"),
                    character => text.push(character),
                }
            }
            cursor = span.end();
        }
        text.push_str(&template[cursor..]);
        Ok(text)
    }
}

fn ssml_variables(template: &str) -> impl Iterator<Item = Result<(regex::Match<'_>, Value)>> {
    static VAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{([^{}]+)\}\}").unwrap());
    VAR.captures_iter(template).map(|part| {
        let span = part.get(0).context("无效的 SSML 插值")?;
        let term = &part[1];
        if term == "segment_text" {
            return Ok((span, serde_json::json!({"$input": term})));
        }
        for (prefix, source) in [("option.", "$option"), ("capture.", "$capture")] {
            if let Some(name) = term.strip_prefix(prefix) {
                return Ok((span, serde_json::json!({(source): name})));
            }
        }
        bail!("未知的 SSML 插值 {term}")
    })
}

pub fn scalar(value: &Value) -> Result<String> {
    Ok(match value {
        Value::String(text) => text.clone(),
        Value::Null => bail!("请求字段不能使用空值"),
        other => serde_json::to_string(other)?,
    })
}
