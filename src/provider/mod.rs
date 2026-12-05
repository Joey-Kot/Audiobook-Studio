mod auth;
mod execute;
mod schema;

pub use execute::{Checkpoint, Executor, RequestContext, TerminalFailure};
pub use schema::Provider;

use anyhow::{Context, Result, ensure};
use schemars::schema_for;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::{credentials::Credentials, wire};

pub type Options = BTreeMap<String, Value>;

#[derive(Clone, Serialize, Deserialize)]
pub struct Engine {
    pub id: Uuid,
    pub version: Uuid,
    pub provider: Provider,
    pub credentials: Credentials,
    pub openai: Option<OpenAi>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenAi {
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub voice: String,
    #[serde(default)]
    pub speed: bool,
    #[serde(default)]
    pub instructions: bool,
    #[serde(default)]
    pub response_format: bool,
}

impl OpenAi {
    pub fn provider(&self) -> Result<Provider> {
        use schema::*;
        ensure!(
            !self.model.trim().is_empty() && !self.voice.trim().is_empty(),
            "请填写模型和音色"
        );
        let mut endpoint = wire::validate_url(self.base_url.trim(), false)?;
        if !endpoint
            .path()
            .trim_end_matches('/')
            .ends_with("/audio/speech")
        {
            endpoint
                .path_segments_mut()
                .map_err(|_| anyhow::anyhow!("无效的 API 根地址"))?
                .pop_if_empty()
                .extend(["audio", "speech"]);
        }

        let mut options = Options::new();
        let mut body = json!({
            "model": self.model.trim(), "input": {"$input": "segment_text"},
            "voice": {"$option": "voice"}
        });
        options.insert(
            "voice".to_owned(),
            json!({
                "type": "text", "label": "音色", "required": true, "default": self.voice.trim()
            }),
        );
        if self.speed {
            body["speed"] = json!({"$option": "speed"});
            options.insert(
                "speed".into(),
                json!({
                    "type": "number", "label": "语速", "default": 1.0, "min": 0.25, "max": 4.0
                }),
            );
        }
        if self.instructions {
            body["instructions"] = json!({"$option": "instructions"});
            options.insert(
                "instructions".into(),
                json!({"type": "text", "label": "朗读指令"}),
            );
        }
        if self.response_format {
            body["response_format"] = json!({"$option": "response_format"});
            options.insert(
                "response_format".into(),
                json!({
                    "type": "select", "label": "音频格式", "default": "mp3",
                    "choices": ["mp3", "wav", "flac", "opus", "aac"]
                }),
            );
        }
        let provider: Provider = serde_json::from_value(json!({
            "schema_version": 1, "name": self.name.trim(), "transport": "http",
            "input_limit": {"unit": "character", "max_exclusive": 4097},
            "auth": {"kind": "bearer", "credential_ref": "api_key"},
            "options": options,
            "request": {"method": "POST", "url": endpoint.as_str(), "body": {"kind": "json", "value": body}},
            "response": {"audio": {"decode": "raw"}}
        })).context("无法建立兼容协议")?;
        ensure!(
            matches!(provider.transport, Transport::Http),
            "兼容引擎需要 HTTP"
        );
        provider.validate()?;
        Ok(provider)
    }
}

pub fn capabilities() -> Value {
    json!({
        "schema_version": 1,
        "transport": ["http", "sse", "json_lines", "json_stream", "async", "websocket"],
        "authentication": ["none", "bearer", "basic", "header", "query", "form",
            "oauth_client", "google_service_account", "sig_v4", "tc3", "xfyun"],
        "request_body": ["empty", "json", "text", "ssml", "form", "multipart"],
        "request_address": {
            "url": "fixed URL with the service hostname suffix and any fixed path",
            "subdomain": {"$option": "one editable DNS label prepended to the fixed hostname"},
            "path": "optional appended path segments"
        },
        "audio": ["raw", "base64", "hex", "url", "zip_url"],
        "raw_audio": {
            "http": "audio bytes in the response body",
            "async": "audio bytes in the poll.result_request response body, with JSON for polling",
            "websocket": "binary audio frames with session.binary_audio enabled"
        },
        "audio_containers": ["mp3", "wav", "flac", "ogg", "aac", "m4a", "webm", "pcm"],
        "value_sources": {
            "$input": "segment_text", "$option": "option name", "$capture": "name from earlier stage",
            "$task": "request_id", "$encode": {"as": "base64 or percent", "value": "template"}
        },
        "unsupported": ["grpc_protobuf", "aws_event_stream", "doubao_binary_frames",
            "messagepack", "cloud_object_storage", "public_callback"],
        "schema": schema_for!(Provider)
    })
}

pub fn parse(value: Value) -> Result<Provider> {
    let definition: Provider = serde_json::from_value(value).context("Provider JSON 结构无效")?;
    definition.validate()?;
    Ok(definition)
}
