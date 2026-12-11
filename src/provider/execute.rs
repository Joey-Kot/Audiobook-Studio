use super::{Engine, Options, auth::CachedToken, schema::*};
use crate::{audio, credentials::Tokens, wire};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt, pin_mut};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{Cursor, Read},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpStream, sync::watch, time::Instant};
use tokio_tungstenite::{
    Connector, client_async_tls_with_config,
    tungstenite::{
        Error as WebSocketError, Message, client::IntoClientRequest, protocol::WebSocketConfig,
    },
};
use url::Url;

#[derive(Clone)]
pub struct Executor {
    pub client: reqwest::Client,
    pub network: wire::NetworkSettings,
    pub request_pacer: Arc<wire::RequestPacer>,
    download_client: reqwest::Client,
    websocket_tls: Option<Arc<rustls::ClientConfig>>,
    pub(super) tokens: Arc<Mutex<HashMap<String, CachedToken>>>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Checkpoint {
    pub task_id: Value,
}

#[derive(Debug, thiserror::Error)]
#[error("厂商确认任务失败：{0}")]
pub struct TerminalFailure(String);

#[derive(Debug, thiserror::Error)]
#[error("厂商业务错误：{detail}")]
struct BusinessFailure {
    detail: String,
    rejected: bool,
}

#[derive(Clone)]
pub struct RequestContext<'a> {
    pub text: &'a str,
    pub options: &'a Options,
    pub tokens: &'a Tokens,
    pub id: &'a str,
    pub resume: Option<Checkpoint>,
}

pub(super) struct Synthesis<'a> {
    provider: &'a Provider,
    pub(super) tokens: &'a Tokens,
    received_audio_url: AtomicBool,
    submitted: AtomicBool,
    deadline: watch::Sender<Option<Instant>>,
}

impl Synthesis<'_> {
    async fn wait_for_request(&self, pacer: &wire::RequestPacer) {
        if self.submitted.load(Ordering::Relaxed) {
            pacer.wait().await;
            return;
        }
        // Before submission, local pacing must not spend the workflow's execution budget.
        let remaining = self
            .deadline
            .borrow()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));
        self.deadline.send_replace(None);
        pacer.wait().await;
        self.deadline
            .send_replace(remaining.map(|remaining| Instant::now() + remaining));
    }

    pub(super) async fn send(
        &self,
        executor: &Executor,
        request: reqwest::RequestBuilder,
        paid: bool,
    ) -> Result<reqwest::Response> {
        self.wait_for_request(&executor.request_pacer).await;
        if paid {
            self.submitted.store(true, Ordering::Relaxed);
        }
        wire::send(request, paid).await
    }
}

async fn workflow_expired(mut deadlines: watch::Receiver<Option<Instant>>) {
    loop {
        let deadline = *deadlines.borrow_and_update();
        tokio::select! {
            _ = deadlines.changed() => {}
            _ = async {
                match deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            } => {
                // A pacing wait may have paused or extended the deadline since this timer began.
                if *deadlines.borrow() == deadline {
                    return;
                }
            }
        }
    }
}

pub(super) struct Prepared {
    pub method: String,
    pub url: Url,
    pub headers: HeaderMap,
    pub raw_body: Vec<u8>,
    form: Option<reqwest::multipart::Form>,
}

impl Prepared {
    fn compile(spec: &Request, values: &Values<'_>) -> Result<Self> {
        let mut url = spec.resolved_url(values.options)?;
        for template in &spec.path {
            let value = values.render(template)?.context("路径参数不能为空")?;
            let value = scalar(&value)?;
            ensure!(
                !value.is_empty() && value != "." && value != "..",
                "路径参数无效"
            );
            url.path_segments_mut()
                .map_err(|_| anyhow!("请求 URL 不支持路径段"))?
                .pop_if_empty()
                .push(&value);
        }
        let query = values.fields(&spec.query, spec.array_encoding)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut headers = HeaderMap::new();
        for (name, value) in values.fields(&spec.headers, ArrayEncoding::Csv)? {
            headers.insert(
                HeaderName::try_from(name)?,
                HeaderValue::from_str(&value).context("请求头值无效")?,
            );
        }
        if let Some(name) = &spec.idempotency_header {
            check_header(name)?;
            headers.insert(
                HeaderName::try_from(name)?,
                HeaderValue::from_str(values.id)?,
            );
        }
        let (raw_body, form) = match &spec.body {
            Body::Multipart { fields, files } => {
                ensure!(
                    !headers.contains_key(CONTENT_TYPE),
                    "multipart 由程序填写 Content-Type 和边界"
                );
                let mut parts = reqwest::multipart::Form::new();
                for (key, value) in values.fields(fields, spec.array_encoding)? {
                    parts = parts.text(key, value);
                }
                for file in files {
                    let value = values
                        .render(&file.value)?
                        .context("multipart 文件内容为空")?;
                    let part = reqwest::multipart::Part::bytes(scalar(&value)?.into_bytes())
                        .file_name(file.filename.clone())
                        .mime_str(&file.mime)?;
                    parts = parts.part(file.field.clone(), part);
                }
                (Vec::new(), Some(parts))
            }
            _ => {
                let (content_type, raw_body) = encode_body(spec, values)?;
                if let Some(content_type) = content_type {
                    headers
                        .entry(CONTENT_TYPE)
                        .or_insert(HeaderValue::from_static(content_type));
                }
                (raw_body, None)
            }
        };
        Ok(Self {
            method: spec.method.as_str().into(),
            url,
            headers,
            raw_body,
            form,
        })
    }

    fn builder(self, client: &reqwest::Client) -> Result<reqwest::RequestBuilder> {
        let request = client
            .request(
                reqwest::Method::from_bytes(self.method.as_bytes())?,
                self.url,
            )
            .headers(self.headers);
        Ok(match self.form {
            Some(form) => request.multipart(form),
            None if self.raw_body.is_empty() => request,
            None => request.body(self.raw_body),
        })
    }
}

fn encode_body(spec: &Request, values: &Values<'_>) -> Result<(Option<&'static str>, Vec<u8>)> {
    Ok(match &spec.body {
        Body::Empty => (None, Vec::new()),
        Body::Json { value } => (
            Some("application/json"),
            serde_json::to_vec(&values.render(value)?)?,
        ),
        Body::Text { value } => (
            Some("text/plain; charset=utf-8"),
            scalar(&values.render(value)?.context("纯文本正文为空")?)?.into_bytes(),
        ),
        Body::Ssml { template } => (
            Some("application/ssml+xml"),
            values.ssml(template)?.into_bytes(),
        ),
        Body::Form { fields } => (
            Some("application/x-www-form-urlencoded"),
            url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(values.fields(fields, spec.array_encoding)?)
                .finish()
                .into_bytes(),
        ),
        Body::Multipart { .. } => bail!("multipart 请使用片段原文作为长度计算依据"),
    })
}

impl Provider {
    pub fn fits(&self, text: &str, options: &Options) -> Result<bool> {
        if matches!(self.input_limit.measure, Measure::SegmentText) {
            return Ok(self.input_limit.count(text) < self.input_limit.max_exclusive);
        }
        let captures = self
            .prepare
            .iter()
            .flat_map(|stage| stage.output.captures.keys())
            .map(|key| (key.clone(), Value::String(String::new())))
            .collect();
        let values = Values {
            input: text,
            options,
            captures: &captures,
            id: "00000000-0000-0000-0000-000000000000",
        };
        let (_, body) = encode_body(&self.request, &values)?;
        Ok(self.input_limit.count(std::str::from_utf8(&body)?) < self.input_limit.max_exclusive)
    }
}

impl Executor {
    #[cfg(test)]
    pub fn new() -> Result<Self> {
        Self::configured(wire::NetworkSettings::default())
    }

    pub fn configured(network: wire::NetworkSettings) -> Result<Self> {
        Ok(Self {
            client: wire::http_client(network)?,
            download_client: wire::download_client(network)?,
            websocket_tls: wire::websocket_tls(network),
            network,
            request_pacer: Arc::new(wire::RequestPacer::new(network.request_interval_ms)),
            tokens: Arc::default(),
        })
    }

    pub async fn send(
        &self,
        request: reqwest::RequestBuilder,
        paid: bool,
    ) -> Result<reqwest::Response> {
        self.request_pacer.wait().await;
        wire::send(request, paid).await
    }

    pub async fn preview(
        &self,
        engine: &Engine,
        mut request: RequestContext<'_>,
    ) -> Result<Vec<u8>> {
        let mut retries = 0;
        loop {
            let result = self
                .synthesize(engine, request.clone(), |checkpoint| {
                    request.resume = Some(checkpoint);
                    Ok(())
                })
                .await;
            let Err(error) = result else {
                return result;
            };
            let resumable =
                request.resume.is_some() || engine.provider.request.idempotency_header.is_some();
            let Some(wait) = self.network.retry_wait(retries, &error, resumable) else {
                return Err(error);
            };
            tokio::time::sleep(wait).await;
            retries += 1;
        }
    }

    pub async fn synthesize(
        &self,
        engine: &Engine,
        request: RequestContext<'_>,
        mut checkpoint: impl FnMut(Checkpoint) -> Result<()> + Send,
    ) -> Result<Vec<u8>> {
        let provider = &engine.provider;
        provider.validate()?;
        let options = provider.options(request.options)?;
        ensure!(!request.text.trim().is_empty(), "请填写合成文本");
        ensure!(
            provider.fits(request.text, &options)?,
            "片段超过 Provider 的长度限制"
        );
        let workflow_timeout = Duration::from_secs(provider.timeout_seconds);
        let workflow_timeout = if provider.transport == Transport::Websocket {
            self.network.limit_timeout(workflow_timeout)
        } else {
            workflow_timeout
        };
        let (deadline, deadlines) = watch::channel(Some(Instant::now() + workflow_timeout));
        let synthesis = Synthesis {
            provider,
            tokens: request.tokens,
            received_audio_url: AtomicBool::new(false),
            submitted: AtomicBool::new(request.resume.is_some()),
            deadline,
        };
        let workflow = async {
            let resume = request.resume;
            let mut captures = Options::new();
            if resume.is_none() {
                for stage in &provider.prepare {
                    let values = Values {
                        input: request.text,
                        options: &options,
                        captures: &captures,
                        id: request.id,
                    };
                    let response = self
                        .http(&synthesis, &stage.request, &values, false, false)
                        .await?;
                    captures.extend(read_stage(response, &stage.output).await?);
                }
            }
            let values = Values {
                input: request.text,
                options: &options,
                captures: &captures,
                id: request.id,
            };
            Ok(match provider.transport {
                Transport::Async => {
                    let poll = provider.poll.as_ref().context("缺少轮询定义")?;
                    let task_id = if let Some(resume) = resume {
                        resume.task_id
                    } else {
                        let submit = provider.submit.as_ref().context("缺少提交响应定义")?;
                        let response = self
                            .http(&synthesis, &provider.request, &values, true, true)
                            .await?;
                        let task_id = read_submission(response, submit, &poll.task_id).await?;
                        checkpoint(Checkpoint {
                            task_id: task_id.clone(),
                        })
                        .context(wire::Uncertain)?;
                        task_id
                    };
                    let captures = Options::from([(poll.task_id.clone(), task_id)]);
                    let values = Values {
                        captures: &captures,
                        ..values
                    };
                    self.poll(&synthesis, poll, &values).await?
                }
                Transport::Websocket => self.websocket(&synthesis, &values).await?,
                transport => {
                    let response = self
                        .http(&synthesis, &provider.request, &values, true, true)
                        .await?;
                    if !provider.response.http_status.is_empty() {
                        ensure!(
                            provider
                                .response
                                .http_status
                                .contains(&response.status().as_u16()),
                            "厂商未返回 Provider 声明的 HTTP 状态"
                        );
                    }
                    match transport {
                        Transport::Http => self.http_audio(&synthesis, response).await?,
                        Transport::Sse => {
                            let events = wire::sse(response, wire::MAX_RESPONSE);
                            pin_mut!(events);
                            let mut track = Track::new(&provider.response);
                            while let Some(event) = events.next().await {
                                let event = event?;
                                if event.data == "[DONE]" {
                                    track.completed = track.response.complete.is_none();
                                    break;
                                }
                                if event.name == "error" {
                                    bail!("厂商 SSE 返回错误事件");
                                }
                                let mut value: Value = serde_json::from_str(&event.data)
                                    .context("SSE 数据不是 JSON")?;
                                if let Some(fields) = value.as_object_mut() {
                                    fields.insert("_event".into(), Value::String(event.name));
                                }
                                if track.push(self, &synthesis, &value).await? {
                                    break;
                                }
                            }
                            track.finish()?
                        }
                        Transport::JsonLines | Transport::JsonStream => {
                            let frames =
                                wire::json_stream(response, transport == Transport::JsonLines);
                            pin_mut!(frames);
                            let mut track = Track::new(&provider.response);
                            while let Some(value) = frames.next().await {
                                if track.push(self, &synthesis, &value?).await? {
                                    break;
                                }
                            }
                            track.finish()?
                        }
                        _ => unreachable!("transport handled by the outer match"),
                    }
                }
            })
        };
        let result = if engine.openai.is_some() {
            workflow.await
        } else {
            tokio::select! {
                result = workflow => result,
                _ = workflow_expired(deadlines) => Err(wire::Uncertain.into()),
            }
        };
        let bytes = if synthesis.received_audio_url.load(Ordering::Relaxed) {
            result.context(wire::AudioRetrievalFailure)?
        } else {
            result?
        };
        normalize(bytes, &provider.response.audio)
    }

    async fn http(
        &self,
        synthesis: &Synthesis<'_>,
        request: &Request,
        values: &Values<'_>,
        paid: bool,
        length: bool,
    ) -> Result<reqwest::Response> {
        let provider = synthesis.provider;
        let mut compiled = Prepared::compile(request, values)?;
        self.authorize(&mut compiled, provider.auth_for(request), synthesis)
            .await?;
        if length && matches!(provider.input_limit.measure, Measure::RenderedBody) {
            ensure!(
                compiled.form.is_none()
                    && provider
                        .input_limit
                        .count(std::str::from_utf8(&compiled.raw_body)?)
                        < provider.input_limit.max_exclusive,
                "最终请求正文超过 Provider 的长度限制"
            );
        }
        let response = synthesis
            .send(self, compiled.builder(&self.client)?, paid)
            .await?;
        wire::check_status(&response)?;
        Ok(response)
    }

    async fn http_audio(
        &self,
        synthesis: &Synthesis<'_>,
        response: reqwest::Response,
    ) -> Result<Vec<u8>> {
        let spec = &synthesis.provider.response;
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = wire::bytes(response, wire::MAX_RESPONSE).await?;
        if spec.audio.decode == Decode::Raw {
            if content_type.contains("json") || bytes.starts_with(b"{") {
                let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                check_business(
                    &value,
                    spec.success.as_ref(),
                    spec.error.as_ref(),
                    spec.error_message.as_ref(),
                    true,
                )?;
                bail!("厂商返回 JSON，预期直接返回音频");
            }
            return Ok(bytes);
        }
        let value = serde_json::from_slice(&bytes).context("语音服务响应不是有效 JSON")?;
        check_business(
            &value,
            spec.success.as_ref(),
            spec.error.as_ref(),
            spec.error_message.as_ref(),
            true,
        )?;
        self.extract(synthesis, &value)
            .await?
            .context("厂商响应缺少音频字段")
    }

    async fn extract(&self, synthesis: &Synthesis<'_>, value: &Value) -> Result<Option<Vec<u8>>> {
        let result = &synthesis.provider.response.audio;
        let Some(data) = result
            .pointer
            .as_ref()
            .and_then(|pointer| value.pointer(pointer))
        else {
            return Ok(None);
        };
        let Some(data) = data.as_str() else {
            if data.is_null() {
                return Ok(None);
            }
            bail!("厂商音频字段需要字符串");
        };
        if data.is_empty() {
            return Ok(None);
        }
        if let Some(pointer) = &result.mime_pointer {
            let mime = value
                .pointer(pointer)
                .and_then(Value::as_str)
                .context("响应缺少音频 MIME")?;
            ensure!(
                mime.to_ascii_lowercase().starts_with("audio/"),
                "响应声明的 MIME 不是音频"
            );
        }
        let bytes = match result.decode {
            Decode::Base64 => STANDARD.decode(data).context("厂商 Base64 音频损坏")?,
            Decode::Hex => hex::decode(data).context("厂商十六进制音频损坏")?,
            Decode::Url | Decode::ZipUrl => self.extract_link(synthesis, data, result).await?,
            Decode::Raw => bail!("JSON 音频需要声明解码方式"),
        };
        Ok(Some(bytes))
    }

    async fn extract_link(
        &self,
        synthesis: &Synthesis<'_>,
        address: &str,
        result: &AudioResult,
    ) -> Result<Vec<u8>> {
        let retry_download = synthesis.provider.transport != Transport::Async;
        if retry_download {
            // Keep this state visible if the workflow timeout cancels the download or backoff.
            synthesis.received_audio_url.store(true, Ordering::Relaxed);
        }
        let mut retries = 0;
        let bytes = loop {
            match self.download(address).await {
                Ok(bytes) => break bytes,
                Err(error) => {
                    let Some(wait) = self
                        .network
                        .retry_wait(retries, &error, true)
                        .filter(|_| retry_download)
                    else {
                        return Err(error);
                    };
                    tokio::time::sleep(wait).await;
                    retries += 1;
                }
            }
        };
        if result.decode == Decode::ZipUrl {
            let entry = result.archive_entry.clone();
            tokio::task::spawn_blocking(move || unzip(bytes, entry.as_deref())).await?
        } else {
            Ok(bytes)
        }
    }

    async fn download(&self, address: &str) -> Result<Vec<u8>> {
        let mut url = wire::validate_url(address, false)?;
        for _ in 0..5 {
            wire::check_download_url(&url)?;
            let response = self
                .send(self.download_client.get(url.clone()), false)
                .await?;
            if response.status().is_redirection() {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .context("取件重定向缺少地址")?
                    .to_str()?;
                url = url.join(location).context("取件重定向地址无效")?;
            } else {
                wire::check_status(&response)?;
                return wire::bytes(response, wire::MAX_RESPONSE).await;
            }
        }
        bail!("取件地址重定向过多")
    }

    async fn poll(
        &self,
        synthesis: &Synthesis<'_>,
        poll: &Poll,
        values: &Values<'_>,
    ) -> Result<Vec<u8>> {
        let spec = &synthesis.provider.response;
        loop {
            tokio::time::sleep(Duration::from_secs(poll.interval_seconds)).await;
            let response = self
                .http(synthesis, &poll.request, values, false, false)
                .await?;
            let headers = response.headers().clone();
            let bytes = wire::bytes(response, wire::MAX_RESPONSE).await?;
            let value: Value =
                serde_json::from_slice(&bytes).context("任务查询响应不是有效 JSON")?;
            if poll.failed.as_ref().is_some_and(|rule| rule.agrees(&value)) {
                let message = spec
                    .error_message
                    .as_ref()
                    .and_then(|pointer| value.pointer(&pointer.pointer))
                    .and_then(Value::as_str)
                    .unwrap_or("请核对厂商任务记录");
                return Err(TerminalFailure(wire::diagnostic(message, 250)).into());
            }
            check_business(
                &value,
                None,
                spec.error.as_ref(),
                spec.error_message.as_ref(),
                false,
            )?;
            if poll.done.agrees(&value) {
                return self
                    .poll_result(synthesis, poll, values, &value, &headers)
                    .await
                    .map_err(|error| {
                        if let Some(status) = error.downcast_ref::<wire::UpstreamStatus>()
                            && matches!(status.status, 401 | 403 | 404 | 410)
                        {
                            wire::ExpiredResult(status.status).into()
                        } else {
                            error
                        }
                    });
            }
        }
    }

    async fn poll_result(
        &self,
        synthesis: &Synthesis<'_>,
        poll: &Poll,
        values: &Values<'_>,
        value: &Value,
        headers: &HeaderMap,
    ) -> Result<Vec<u8>> {
        let spec = &synthesis.provider.response;
        if let Some(request) = &poll.result_request {
            let mut captures = values.captures.clone();
            captures.extend(captured(&poll.captures, value, headers)?);
            for stage in &poll.prepare_result {
                let vars = Values {
                    captures: &captures,
                    ..*values
                };
                let response = self
                    .http(synthesis, &stage.request, &vars, false, false)
                    .await?;
                captures.extend(read_stage(response, &stage.output).await?);
            }
            let vars = Values {
                captures: &captures,
                ..*values
            };
            let response = self.http(synthesis, request, &vars, false, false).await?;
            self.http_audio(synthesis, response).await
        } else {
            check_business(
                value,
                spec.success.as_ref(),
                spec.error.as_ref(),
                spec.error_message.as_ref(),
                true,
            )?;
            self.extract(synthesis, value)
                .await?
                .context("已完成的厂商任务没有音频地址")
        }
    }

    async fn websocket(&self, synthesis: &Synthesis<'_>, values: &Values<'_>) -> Result<Vec<u8>> {
        let provider = synthesis.provider;
        let session = provider
            .session
            .as_ref()
            .context("缺少 WebSocket 会话定义")?;
        let mut compiled = Prepared::compile(&provider.request, values)?;
        self.authorize(
            &mut compiled,
            provider.auth_for(&provider.request),
            synthesis,
        )
        .await?;
        let host = compiled.url.host_str().context("WebSocket 缺少主机名")?;
        let port = compiled
            .url
            .port_or_known_default()
            .context("WebSocket 缺少端口")?;
        let connect_error = |error: std::io::Error| wire::ConnectFailure(error.to_string());
        let addresses = wire::addresses(host, port).await.map_err(connect_error)?;
        let tcp = TcpStream::connect(addresses.as_slice())
            .await
            .map_err(connect_error)?;
        let mut request = compiled
            .url
            .as_str()
            .into_client_request()
            .context("WebSocket 地址无效")?;
        request.headers_mut().extend(compiled.headers);
        if let Some(protocol) = &session.subprotocol {
            request
                .headers_mut()
                .insert("sec-websocket-protocol", HeaderValue::from_str(protocol)?);
        }
        let config = WebSocketConfig::default()
            .max_message_size(Some(wire::MAX_RESPONSE))
            .max_frame_size(Some(wire::MAX_RESPONSE));
        let connector = self.websocket_tls.clone().map(Connector::Rustls);
        synthesis.wait_for_request(&self.request_pacer).await;
        synthesis.submitted.store(true, Ordering::Relaxed);
        let (mut socket, _) = client_async_tls_with_config(request, tcp, Some(config), connector)
            .await
            .map_err(|error| match error {
                WebSocketError::Http(response) => wire::UpstreamStatus::from_headers(
                    response.status().as_u16(),
                    response.headers(),
                )
                .into(),
                _ => anyhow!("WebSocket 握手失败，请核对地址和认证"),
            })?;
        for message in &session.start {
            send_message(&mut socket, values, message).await?;
        }
        let mut track = Track::new(&provider.response);
        let mut sent = false;
        let mut ready = session.ready.is_none();
        let mut received = 0;
        loop {
            if ready && !sent {
                for message in session.input.iter().chain(&session.finish) {
                    send_message(&mut socket, values, message).await?;
                }
                sent = true;
            }
            let Some(message) = socket.next().await else {
                break;
            };
            let message = message.map_err(|_| wire::Uncertain)?;
            received += message.len();
            ensure!(received <= wire::MAX_RESPONSE, "WebSocket 响应超出大小限制");
            match message {
                Message::Text(message) => {
                    let value: Value =
                        serde_json::from_str(&message).context("WebSocket 响应不是有效 JSON")?;
                    if let Some(rule) = &session.ready
                        && rule.agrees(&value)
                    {
                        ready = true;
                    }
                    if track.push(self, synthesis, &value).await? {
                        break;
                    }
                }
                Message::Binary(bytes) if session.binary_audio => track.append(&bytes)?,
                Message::Ping(payload) => socket
                    .send(Message::Pong(payload))
                    .await
                    .map_err(|_| wire::Uncertain)?,
                Message::Close(_) => break,
                _ => (),
            }
        }
        ensure!(sent, "厂商 WebSocket 在接收输入前结束");
        track.finish()
    }
}

async fn send_message<S>(socket: &mut S, values: &Values<'_>, message: &Value) -> Result<()>
where
    S: futures_util::Sink<Message> + Unpin,
{
    let message = serde_json::to_string(&values.render(message)?)?;
    socket
        .send(Message::Text(message.into()))
        .await
        .map_err(|_| wire::Uncertain)?;
    Ok(())
}

async fn read_submission(
    response: reqwest::Response,
    output: &StageOutput,
    key: &str,
) -> Result<Value> {
    let result = async {
        let task_id = read_stage(response, output)
            .await?
            .remove(key)
            .context("厂商未返回任务 ID")?;
        let id = scalar(&task_id)?;
        ensure!(
            !id.trim().is_empty() && id.len() <= 250 && !id.contains(['?', '#', '\r', '\n']),
            "厂商任务 ID 无效"
        );
        Ok(task_id)
    }
    .await;
    result.map_err(|error: anyhow::Error| {
        if error.is::<wire::Uncertain>()
            || error
                .downcast_ref::<BusinessFailure>()
                .is_some_and(|error| error.rejected)
        {
            error
        } else {
            error.context(wire::Uncertain)
        }
    })
}

async fn read_stage(response: reqwest::Response, output: &StageOutput) -> Result<Options> {
    let headers = response.headers().clone();
    let bytes = wire::bytes(response, wire::MAX_TEXT_RESPONSE).await?;
    let needs_json = output.success.is_some()
        || output.error.is_some()
        || output
            .captures
            .values()
            .any(|source| matches!(source, Location::Json { .. }));
    let value: Value = if needs_json {
        serde_json::from_slice(&bytes).context("厂商阶段响应不是有效 JSON")?
    } else {
        Value::Null
    };
    check_business(
        &value,
        output.success.as_ref(),
        output.error.as_ref(),
        output.error_message.as_ref(),
        true,
    )?;
    captured(&output.captures, &value, &headers)
}

fn captured(
    fields: &std::collections::BTreeMap<String, Location>,
    value: &Value,
    headers: &HeaderMap,
) -> Result<Options> {
    fields
        .iter()
        .map(|(name, source)| {
            let value = match source {
                Location::Json { pointer } => value
                    .pointer(pointer)
                    .filter(|value| !value.is_null())
                    .cloned(),
                Location::Header { header } => headers
                    .get(header)
                    .and_then(|value| value.to_str().ok())
                    .map(|value| json!(value)),
            }
            .with_context(|| format!("厂商响应缺少阶段输出 {name}"))?;
            Ok((name.clone(), value))
        })
        .collect()
}

fn check_business(
    value: &Value,
    success: Option<&Match>,
    error: Option<&Match>,
    message: Option<&Pointer>,
    strict: bool,
) -> Result<()> {
    let error_matches = error.is_some_and(|rule| rule.agrees(value));
    let failed = success
        .filter(|rule| (strict || value.pointer(&rule.pointer).is_some()) && !rule.agrees(value));
    if !error_matches && failed.is_none() {
        return Ok(());
    }
    let detail = message
        .and_then(|message| value.pointer(&message.pointer))
        .and_then(Value::as_str)
        .unwrap_or("请核对厂商业务状态和请求参数");
    let rejected = error_matches
        || failed
            .and_then(|rule| value.pointer(&rule.pointer))
            .is_some_and(|status| !status.is_null());
    Err(BusinessFailure {
        detail: wire::diagnostic(detail, 250),
        rejected,
    }
    .into())
}

struct Track<'a> {
    response: &'a Response,
    bytes: Vec<u8>,
    final_audio: Option<Vec<u8>>,
    completed: bool,
}

impl<'a> Track<'a> {
    fn new(response: &'a Response) -> Self {
        Self {
            response,
            bytes: Vec::new(),
            final_audio: None,
            completed: false,
        }
    }
    fn append(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(
            bytes.len() <= wire::MAX_RESPONSE - self.bytes.len(),
            "合成音频超出大小限制"
        );
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
    async fn push(
        &mut self,
        runner: &Executor,
        synthesis: &Synthesis<'_>,
        value: &Value,
    ) -> Result<bool> {
        let spec = self.response;
        check_business(
            value,
            spec.success.as_ref(),
            spec.error.as_ref(),
            spec.error_message.as_ref(),
            false,
        )?;
        let summary = spec.summary.as_ref().is_some_and(|rule| rule.agrees(value));
        if spec.audio.decode != Decode::Raw
            && (!summary || spec.use_summary || self.bytes.is_empty())
            && let Some(bytes) = runner.extract(synthesis, value).await?
        {
            if summary {
                self.final_audio = Some(bytes);
            } else {
                self.append(&bytes)?;
            }
        }
        self.completed = spec
            .complete
            .as_ref()
            .is_some_and(|rule| rule.agrees(value));
        Ok(self.completed)
    }
    fn finish(self) -> Result<Vec<u8>> {
        if self.response.complete.is_some() && !self.completed {
            return Err(wire::Uncertain.into());
        }
        if (self.response.use_summary || self.bytes.is_empty())
            && let Some(audio) = self.final_audio
        {
            return Ok(audio);
        }
        Ok(self.bytes)
    }
}

fn unzip(bytes: Vec<u8>, selected: Option<&str>) -> Result<Vec<u8>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).context("厂商 ZIP 文件损坏")?;
    let entry = if let Some(name) = selected {
        archive.by_name(name).context("归档中缺少指定音频条目")?
    } else {
        let candidates: Vec<_> = archive
            .file_names()
            .filter(|name| {
                name.rsplit_once('.')
                    .is_some_and(|(_, ext)| audio::EXTENSIONS.contains(&ext))
            })
            .map(str::to_owned)
            .collect();
        ensure!(
            candidates.len() == 1,
            "归档需包含一份音频或指定 archive_entry"
        );
        archive.by_name(&candidates[0])?
    };
    ensure!(
        entry.is_file()
            && entry.enclosed_name().is_some()
            && entry.size() <= wire::MAX_RESPONSE as u64,
        "归档条目名称或大小无效"
    );
    let mut audio = Vec::new();
    entry
        .take(wire::MAX_RESPONSE as u64 + 1)
        .read_to_end(&mut audio)?;
    ensure!(audio.len() <= wire::MAX_RESPONSE, "解包音频超出大小限制");
    Ok(audio)
}

fn normalize(mut bytes: Vec<u8>, result: &AudioResult) -> Result<Vec<u8>> {
    if let Some(pcm) = &result.pcm {
        let width = usize::from(pcm.bits) / 8;
        ensure!(
            bytes
                .len()
                .is_multiple_of(width * usize::from(pcm.channels)),
            "PCM 采样帧不完整"
        );
        for sample in bytes.chunks_exact_mut(width) {
            if pcm.big_endian {
                sample.reverse();
            }
            if pcm.unsigned != (width == 1) {
                sample[width - 1] ^= 0x80;
            }
        }
        let length = u32::try_from(bytes.len())?;
        let alignment = pcm.channels * (pcm.bits / 8);
        let mut wav = Vec::with_capacity(44 + bytes.len());
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(length + 36 + (length % 2)).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&pcm.channels.to_le_bytes());
        wav.extend_from_slice(&pcm.sample_rate.to_le_bytes());
        wav.extend_from_slice(&(pcm.sample_rate * u32::from(alignment)).to_le_bytes());
        wav.extend_from_slice(&alignment.to_le_bytes());
        wav.extend_from_slice(&pcm.bits.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&length.to_le_bytes());
        wav.extend_from_slice(&bytes);
        if length % 2 == 1 {
            wav.push(0);
        }
        return Ok(wav);
    }
    let detected = audio::format(&bytes)?;
    if let Some(format) = &result.format {
        ensure!(
            format == detected || (format == "opus" && matches!(detected, "ogg" | "webm")),
            "厂商返回的音频格式与 Provider 声明不一致"
        );
    }
    Ok(bytes)
}

#[cfg(test)]
mod signing_check {
    use super::*;

    #[test]
    fn sigv4_matches_hmac_documentation_vector() -> Result<()> {
        let request: Request = serde_json::from_value(json!({
            "url": "https://examplebucket.s3.amazonaws.com/?lifecycle",
            "method": "GET",
            "headers": {"x-amz-content-sha256": audio::hash(&[])}
        }))?;
        let values = Values {
            input: "",
            id: "",
            options: &Options::new(),
            captures: &Options::new(),
        };
        let mut prepared = Prepared::compile(&request, &values)?;
        super::super::auth::sig_v4(
            &mut prepared,
            "us-east-1",
            "s3",
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            time::macros::datetime!(2013-05-24 00:00:00 UTC),
        )?;
        let header = prepared.headers[reqwest::header::AUTHORIZATION].to_str()?;
        assert!(
            header.ends_with(
                "Signature=fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543"
            ),
            "{header}"
        );
        Ok(())
    }
}
