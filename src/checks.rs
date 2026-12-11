use crate::{
    api, audio, jobs,
    provider::{self, Engine, Executor, Options, RequestContext},
    store::Studio,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::net::TcpListener;
use uuid::Uuid;

fn wave(rate: u32) -> Vec<u8> {
    let len = (rate / 12) * 2;
    let mut data = b"RIFF".to_vec();
    data.extend_from_slice(&(len + 36).to_le_bytes());
    data.extend_from_slice(b"WAVEfmt ");
    data.extend_from_slice(&16_u32.to_le_bytes());
    data.extend_from_slice(&1_u16.to_le_bytes());
    data.extend_from_slice(&1_u16.to_le_bytes());
    data.extend_from_slice(&rate.to_le_bytes());
    data.extend_from_slice(&(rate * 2).to_le_bytes());
    data.extend_from_slice(&2_u16.to_le_bytes());
    data.extend_from_slice(&16_u16.to_le_bytes());
    data.extend_from_slice(b"data");
    data.extend_from_slice(&len.to_le_bytes());
    for sample in 0..len / 2 {
        let value = if sample % 24 < 12 { 1000_i16 } else { -1000 };
        data.extend_from_slice(&value.to_le_bytes());
    }
    data
}

#[tokio::test]
async fn embedded_audio_validates_input_and_exports_mixed_sample_rates() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("有声书");
    let mut corrupt = wave(16_000);
    corrupt.truncate(44);
    assert!(
        audio::save(&root, "audio/corrupt", Uuid::new_v4(), corrupt)
            .await
            .is_err()
    );
    assert!(!root.join("audio/corrupt.wav").exists());

    let first = audio::save(&root, "audio/first", Uuid::new_v4(), wave(16_000)).await?;
    let second = audio::save(&root, "audio/second", Uuid::new_v4(), wave(24_000)).await?;
    let mp3 = audio::export(
        &root,
        Uuid::new_v4(),
        "0001-第一章.mp3",
        vec![first, second],
    )
    .await?;
    assert!(audio::intact(&root, &mp3));
    assert!(
        (165..=169).contains(&mp3.duration_ms),
        "{}",
        mp3.duration_ms
    );
    Ok(())
}

#[tokio::test]
async fn book_archive_streams_chapters_and_publishes_only_after_success() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let source = audio::save(root, "audio/chapter", Uuid::new_v4(), wave(16_000)).await?;
    let chapters: Vec<_> = (1..=80)
        .map(|n| (format!("{n:04}.mp3"), vec![source.clone()]))
        .collect();
    let destination = root.join("book.zip");
    audio::bundle(root, destination.clone(), chapters).await?;
    let bytes = std::fs::read(&destination)?;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes))?;
    assert_eq!(zip.len(), 80);
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        assert_eq!(entry.name(), format!("{:04}.mp3", index + 1));
        let mut encoded = Vec::new();
        entry.read_to_end(&mut encoded)?;
        assert_eq!(audio::format(&encoded)?, "mp3");
    }
    let missing = audio::Audio {
        path: "missing.wav".into(),
        ..source.clone()
    };
    let broken = vec![
        ("0001.mp3".into(), vec![source]),
        ("0002.mp3".into(), vec![missing]),
    ];
    assert!(
        audio::bundle(root, destination.clone(), broken)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(destination)?, bytes);
    Ok(())
}

const TTS_TOKEN: &str = "tts-fixture-token";
const TEXT_TOKEN: &str = "text-fixture-token";

fn tts_tokens() -> crate::credentials::Tokens {
    crate::credentials::Tokens::from([("api_key".into(), TTS_TOKEN.into())])
}

async fn serve(router: Router) -> Result<(String, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok((format!("http://{address}"), task))
}

async fn run_app(root: &std::path::Path) -> Result<(String, tokio::task::JoinHandle<()>)> {
    run_studio(Studio::open(root.to_owned())?).await
}

async fn run_studio(studio: crate::store::App) -> Result<(String, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    jobs::start(studio.clone()).await?;
    let task = tokio::spawn(async move {
        let _ = api::serve(listener, studio).await;
    });
    Ok((format!("http://{address}"), task))
}

async fn json_request(
    client: &reqwest::Client,
    root: &str,
    method: &str,
    path: &str,
    body: Value,
) -> Result<Value> {
    let request = client.request(
        reqwest::Method::from_bytes(method.as_bytes())?,
        format!("{root}{path}"),
    );
    let response = if method == "GET" {
        request.send().await?
    } else {
        request.json(&body).send().await?
    };
    let status = response.status();
    if status == StatusCode::NO_CONTENT {
        return Ok(Value::Null);
    }
    let text = response.text().await?;
    ensure!(
        status.is_success(),
        "{method} {path} returned {status}: {text}"
    );
    Ok(serde_json::from_str(&text)?)
}

async fn completed(client: &reqwest::Client, app: &str, id: &str) -> Result<Value> {
    for _ in 0..250 {
        let job = json_request(client, app, "GET", &format!("/api/jobs/{id}"), Value::Null).await?;
        if job["active"] == false {
            return Ok(job);
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    anyhow::bail!("mocked audiobook job did not finish")
}

async fn book_archive(client: &reqwest::Client, app: &str, book: &str) -> Result<Vec<String>> {
    let path = format!("/api/books/{book}");
    let export = json_request(client, app, "POST", &format!("{path}/export"), json!({})).await?;
    let id = export["id"].as_str().context("missing archive ID")?;
    let response = client
        .get(format!("{app}{path}/exports/{id}"))
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/zip");
    assert!(
        response.headers()[header::CONTENT_DISPOSITION]
            .to_str()?
            .starts_with("attachment; filename*=")
    );
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(response.bytes().await?))?;
    assert_eq!(export["chapters"], zip.len());
    let mut entries = Vec::new();
    for index in 0..zip.len() {
        let mut track = zip.by_index(index)?;
        entries.push(track.name().to_owned());
        let mut bytes = Vec::new();
        track.read_to_end(&mut bytes)?;
        assert_eq!(audio::format(&bytes)?, "mp3");
    }
    Ok(entries)
}

#[tokio::test]
async fn chapter_structure_rejects_stale_renames_and_reordering() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, server) = run_app(dir.path()).await?;
    let client = crate::wire::client()?;
    let original = json_request(
        &client,
        &app,
        "POST",
        "/api/books",
        json!({
            "title": "Two chapters", "text": "第一章 晨光\n正文一。\n第二章 暮色\n正文二。"
        }),
    )
    .await?;
    let path = format!("/api/books/{}", original["id"].as_str().unwrap());
    let chapter_path = format!("{path}/chapters");
    let other_tab = json_request(&client, &app, "GET", &path, Value::Null).await?;
    let entries = |book: &Value| {
        book["chapters"].as_array().unwrap().iter().map(|chapter|
            json!({"id":chapter["id"], "revision":chapter["revision"], "title":chapter["title"]})
        ).collect::<Vec<_>>()
    };
    let mut renamed = entries(&original);
    renamed[0]["title"] = json!("雨后");
    let updated = json_request(
        &client,
        &app,
        "PUT",
        &chapter_path,
        json!({
            "structure_version": original["structure_version"], "chapters": renamed
        }),
    )
    .await?;
    assert_ne!(updated["structure_version"], other_tab["structure_version"]);
    assert_eq!(entries(&updated), renamed);
    let mut reordered = entries(&other_tab);
    reordered.reverse();
    let response = client
        .put(format!("{app}{chapter_path}"))
        .json(&json!({
            "structure_version": other_tab["structure_version"], "chapters": reordered
        }))
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        response.json::<Value>().await?["error"],
        "分章或正文已修改，请刷新后再编辑"
    );
    assert_eq!(
        json_request(&client, &app, "GET", &path, Value::Null).await?,
        updated
    );

    let mut reordered = entries(&updated);
    reordered.reverse();
    let reordered_book = json_request(
        &client,
        &app,
        "PUT",
        &chapter_path,
        json!({
            "structure_version": updated["structure_version"], "chapters": reordered
        }),
    )
    .await?;
    assert_eq!(entries(&reordered_book), reordered);
    assert_ne!(
        reordered_book["structure_version"],
        updated["structure_version"]
    );
    server.abort();
    Ok(())
}

#[derive(Clone)]
struct Vendor {
    requests: Arc<Mutex<Vec<Value>>>,
    uri: String,
    text_available: Arc<AtomicBool>,
}

async fn speech(
    State(vendor): State<Vendor>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if !headers
        .get(header::AUTHORIZATION)
        .is_some_and(|value| value == &format!("Bearer {TTS_TOKEN}"))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let text = input["input"].as_str().unwrap_or_default();
    let rate = if text.contains("海风") {
        16_000
    } else {
        24_000
    };
    vendor.requests.lock().unwrap().push(input);
    ([(header::CONTENT_TYPE, "audio/wav")], wave(rate)).into_response()
}

async fn compiler(
    State(vendor): State<Vendor>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if !vendor.text_available.load(Ordering::Relaxed) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !headers
        .get(header::AUTHORIZATION)
        .is_some_and(|value| value == &format!("Bearer {TEXT_TOKEN}"))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let text = input["messages"][1]["content"].as_str().unwrap_or_default();
    if text.contains("Reply with this JSON") {
        return Json(
            json!({"choices":[{"message":{"content":"{\"ok\":true}"},"finish_reason":"stop"}]}),
        )
        .into_response();
    }
    assert!(text.contains("输出十六进制"));
    assert!(
        input["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("labels in French")
    );
    assert!(!text.contains("never-forward-this-secret"));
    assert!(!text.contains("书稿里面的私密句子"));
    let definition = json!({
        "schema_version":1, "name":"音调引擎", "transport":"http",
        "auth":{"kind":"bearer","credential_ref":"api_key"},
        "input_limit":{"unit":"utf8_bytes","max_exclusive":10000},
        "options":{"pitch":{"type":"integer", "label":"音调", "min":-12, "max":12, "default":0}},
        "request":{"method":"POST","url":format!("{}/tts/hex",vendor.uri),
            "body":{"kind":"json","value":{"text":{"$input":"segment_text"},
                "voice_setting":{"voice_id":"fixed", "speed":1.0, "pitch":{"$option":"pitch"}}}}},
        "response":{"success":{"pointer":"/base_resp/status_code","equals":0},
            "audio":{"decode":"hex","pointer":"/data/audio","format":"wav"}}
    });
    let output = json!({"status":"ready","provider":definition});
    Json(json!({"choices":[{"message":{"content":output.to_string()},"finish_reason":"stop"}]}))
        .into_response()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn audiobook_and_generator_through_http() -> Result<()> {
    let root = tempfile::tempdir()?;
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let vendor = Vendor {
        requests: Arc::default(),
        uri: format!("http://{}", upstream.local_addr()?),
        text_available: Arc::new(AtomicBool::new(true)),
    };
    let stub = Router::new().route("/gateway/v1/audio/speech", post(speech))
        .route("/text/v1/chat/completions", post(compiler))
        .route("/tts/hex", post(|Json(body): Json<Value>| async move {
            assert_eq!(body["voice_setting"]["voice_id"], "fixed");
            assert_eq!(body["voice_setting"]["pitch"], 4);
            Json(json!({"base_resp":{"status_code":0},"data":{"audio":hex::encode(wave(16_000))}}))
        })).with_state(vendor.clone());
    let vendor_task = tokio::spawn(async move {
        let _ = axum::serve(upstream, stub).await;
    });
    let studio = Studio::open(root.path().into())?;
    studio.update_settings(|settings| settings.segmentation.short_chars = 5)?;
    let (app, server) = run_studio(studio).await?;
    let client = crate::wire::client()?;
    let shell = client.get(&app).send().await?;
    assert_eq!(shell.status(), StatusCode::OK);
    assert!(
        shell
            .text()
            .await?
            .contains("<title>Audiobook Studio</title>")
    );
    assert_eq!(
        client
            .get(format!("{app}/api/settings"))
            .header(header::HOST, "other.example")
            .send()
            .await?
            .status(),
        403
    );

    let engine = json_request(&client, &app, "POST", "/api/engines", json!({
        "config":{"name":"普通语音","base_url":format!("{}/gateway/v1",vendor.uri),"model":"voice-model",
            "voice":"reader","speed":true,"response_format":true},
        "tokens":tts_tokens()
    })).await?;
    let engine_id = engine["id"].as_str().context("missing engine")?;
    let preview = json_request(
        &client,
        &app,
        "POST",
        &format!("/api/engines/{engine_id}/preview"),
        json!({"text":"海风中有声音。", "options":{"speed":1.05}}),
    )
    .await?;
    assert!(
        preview["duration_ms"]
            .as_u64()
            .is_some_and(|duration| duration > 0)
    );

    let original =
        "第一章 入夜\r\n海风吹拂。\r\n\r\n书稿里面的私密句子。\r\n第二章 晨光\r\n日光照耀。";
    let book = json_request(
        &client,
        &app,
        "POST",
        "/api/books",
        json!({"title":"潮汐来信","text":original}),
    )
    .await?;
    let id = book["id"].as_str().context("missing book")?;
    assert_eq!(
        std::fs::read_to_string(root.path().join(format!("books/{id}/source.txt")))?,
        original
    );
    assert_eq!(book["chapters"].as_array().unwrap().len(), 2);
    let first = book["chapters"][0]["id"]
        .as_str()
        .context("missing chapter")?;
    let chapter = format!("/api/chapters/{first}");
    let view = json_request(&client, &app, "GET", &chapter, Value::Null).await?;
    let parts = view["spans"].as_array().unwrap();
    assert_eq!(parts.len(), 2);
    let empty_archive = client
        .post(format!("{app}/api/books/{id}/export"))
        .send()
        .await?;
    assert_eq!(empty_archive.status(), StatusCode::BAD_REQUEST);
    let initial = vendor.requests.lock().unwrap().len();
    let job = json_request(
        &client,
        &app,
        "POST",
        &format!("{chapter}/generate"),
        json!({"revision":view["chapter"]["revision"]}),
    )
    .await?;
    let job = completed(&client, &app, job["id"].as_str().unwrap()).await?;
    assert_eq!(job["done"], 2, "{job}");
    assert_eq!(vendor.requests.lock().unwrap().len(), initial + 2);
    let partial = book_archive(&client, &app, id).await?;
    assert_eq!(partial.len(), 1);
    assert!(partial[0].starts_with("0001-") && partial[0].ends_with(".mp3"));
    let previous_export = json_request(
        &client,
        &app,
        "POST",
        &format!("{chapter}/export"),
        Value::Null,
    )
    .await?;
    let previous_path = root.path().join(previous_export["path"].as_str().unwrap());
    let previous_bytes = std::fs::read(&previous_path)?;

    let change = view["text"]
        .as_str()
        .unwrap()
        .replace("海风吹拂", "海风又吹起来");
    let edited = json_request(
        &client,
        &app,
        "PUT",
        &chapter,
        json!({"revision":view["chapter"]["revision"],"text":change}),
    )
    .await?;
    let job = json_request(
        &client,
        &app,
        "POST",
        &format!("{chapter}/generate"),
        json!({"revision":edited["revision"]}),
    )
    .await?;
    assert_eq!(
        completed(&client, &app, job["id"].as_str().unwrap()).await?["done"],
        2
    );
    assert_eq!(vendor.requests.lock().unwrap().len(), initial + 3);

    for item in book["chapters"].as_array().unwrap() {
        let chapter = format!("/api/chapters/{}", item["id"].as_str().unwrap());
        let view = json_request(&client, &app, "GET", &chapter, Value::Null).await?;
        let job = json_request(
            &client,
            &app,
            "POST",
            &format!("{chapter}/generate"),
            json!({"revision":view["chapter"]["revision"]}),
        )
        .await?;
        let completed = completed(&client, &app, job["id"].as_str().unwrap()).await?;
        assert_eq!(completed["done"], completed["total"]);
        let exported = json_request(
            &client,
            &app,
            "POST",
            &format!("{chapter}/export"),
            Value::Null,
        )
        .await?;
        let path = exported["path"].as_str().unwrap();
        assert!(path.ends_with(".mp3") && root.path().join(path).is_file());
        let media = client
            .get(format!(
                "{app}/api/audio/{}",
                exported["id"].as_str().unwrap()
            ))
            .header(header::RANGE, "bytes=0-15")
            .send()
            .await?;
        assert_eq!(media.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(media.bytes().await?.len(), 16);
        if item["id"] == first {
            assert_ne!(previous_path, root.path().join(path));
            assert_eq!(std::fs::read(&previous_path)?, previous_bytes);
        }
    }
    let ui = json_request(&client, &app, "GET", "/api/settings", Value::Null).await?;
    let mut prefs = ui["preferences"].clone();
    let mut split = prefs.clone();
    split["segmentation"]["max_chars"] = json!(3);
    json_request(&client, &app, "PUT", "/api/settings", split).await?;
    let patched = json_request(
        &client,
        &app,
        "PATCH",
        "/api/settings",
        json!({"theme":"dark"}),
    )
    .await?;
    assert_eq!(patched["theme"], "dark");
    assert_eq!(patched["segmentation"]["max_chars"], 3);
    assert_eq!(patched["default_engine"], engine_id);
    let resegmented = json_request(&client, &app, "GET", &chapter, Value::Null).await?;
    assert!(resegmented["spans"].as_array().unwrap().len() > parts.len());
    let before_export = vendor.requests.lock().unwrap().len();
    let all = book_archive(&client, &app, id).await?;
    assert_eq!(all.len(), 2);
    assert!(all[0].starts_with("0001-") && all[1].starts_with("0002-"));
    json_request(
        &client,
        &app,
        "POST",
        &format!("{chapter}/export"),
        Value::Null,
    )
    .await?;
    assert_eq!(vendor.requests.lock().unwrap().len(), before_export);
    json_request(&client, &app, "PUT", "/api/settings", prefs.clone()).await?;
    prefs["advanced"] = json!(true);
    let denied = client
        .put(format!("{app}/api/settings"))
        .json(&prefs)
        .send()
        .await?;
    assert_eq!(denied.status(), StatusCode::BAD_REQUEST);

    let text = json!({"settings":{"name":"生成器文本","preset":"openai-compatible","base_url":format!("{}/text/v1",vendor.uri),
        "model":"text-only"},"tokens":{"api_key":TEXT_TOKEN}});
    assert_eq!(
        json_request(&client, &app, "POST", "/api/text/test", text.clone()).await?["ok"],
        true
    );
    assert_eq!(
        json_request(&client, &app, "GET", "/api/text/profiles", Value::Null).await?,
        json!([])
    );
    let mut invalid = text.clone();
    invalid["tokens"]["api_key"] = json!("invalid-token");
    let rejected = json_request(&client, &app, "POST", "/api/text/profiles", invalid).await?;
    assert_eq!(rejected["verified"], false);
    let denied = client
        .put(format!("{app}/api/settings"))
        .json(&prefs)
        .send()
        .await?;
    assert_eq!(denied.status(), StatusCode::BAD_REQUEST);

    let saved = json_request(&client, &app, "POST", "/api/text/profiles", text).await?;
    assert_eq!(saved["verified"], true);
    assert!(!saved.to_string().contains(TEXT_TOKEN));
    prefs["text_profile"] = saved["id"].clone();
    json_request(&client, &app, "PUT", "/api/settings", prefs).await?;
    let draft = json_request(&client, &app, "POST", "/api/text/generate",
        json!({"documentation":"api_key: never-forward-this-secret\n输出十六进制", "requirements":"只开放音调", "language":"fr"})).await?;
    let id = draft["draft"]["id"].as_str().unwrap();
    assert_eq!(
        draft["draft"]["provider"]["options"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
    let tested = json_request(
        &client,
        &app,
        "POST",
        &format!("/api/drafts/{id}/preview"),
        json!({"revision":draft["draft"]["revision"],"tokens":tts_tokens(),
               "preview":{"text":"海风又吹起来。","options":{"pitch":4}}}),
    )
    .await?;
    let preview_id = tested["preview"]["id"].as_str().unwrap();
    assert_eq!(
        client
            .get(format!("{app}/api/audio/{preview_id}"))
            .send()
            .await?
            .status(),
        StatusCode::OK
    );
    let enabled = json_request(
        &client,
        &app,
        "POST",
        &format!("/api/drafts/{id}/enable"),
        tested["revision"].clone(),
    )
    .await?;
    assert_eq!(enabled["provider"]["options"]["pitch"]["default"], 0);
    let exported = json_request(
        &client,
        &app,
        "GET",
        &format!("/api/engines/{id}/provider"),
        Value::Null,
    )
    .await?;
    assert!(!exported.to_string().contains(TTS_TOKEN));
    json_request(
        &client,
        &app,
        "DELETE",
        &format!("/api/engines/{id}"),
        Value::Null,
    )
    .await?;
    let drafts = json_request(&client, &app, "GET", "/api/drafts", Value::Null).await?;
    assert_eq!(drafts[0]["preview"], tested["preview"]);
    let reenabling = json_request(
        &client,
        &app,
        "POST",
        &format!("/api/drafts/{id}/enable"),
        tested["revision"].clone(),
    )
    .await?;
    assert_eq!(reenabling["id"], enabled["id"]);

    let mut required = exported;
    required["options"]["pitch"]["default"] = Value::Null;
    required["options"]["pitch"]["required"] = json!(true);
    let draft = json_request(
        &client,
        &app,
        "POST",
        "/api/drafts",
        json!({"provider": required}),
    )
    .await?;
    let draft_id = draft["id"].as_str().unwrap();
    let tested = json_request(
        &client,
        &app,
        "POST",
        &format!("/api/drafts/{draft_id}/preview"),
        json!({"revision": draft["revision"], "tokens": tts_tokens(),
            "preview": {"text": "试听。", "options": {"pitch": 4}}}),
    )
    .await?;
    json_request(
        &client,
        &app,
        "POST",
        &format!("/api/drafts/{draft_id}/enable"),
        tested["revision"].clone(),
    )
    .await?;
    let view_url = format!("{chapter}/view");
    let incomplete = json_request(
        &client,
        &app,
        "POST",
        &view_url,
        json!({"engine": draft_id}),
    )
    .await?;
    assert_eq!(incomplete["engine"], draft_id);
    assert!(incomplete["plan_error"].as_str().unwrap().contains("pitch"));
    assert_eq!(incomplete["spans"], json!([]));
    let complete = json_request(
        &client,
        &app,
        "POST",
        &view_url,
        json!({"engine": draft_id, "options": {"pitch": 4}}),
    )
    .await?;
    assert!(complete["plan_error"].is_null());
    assert!(!complete["spans"].as_array().unwrap().is_empty());

    let draft_path = format!("/api/drafts/{id}");
    let revision = &drafts[0]["revision"];
    for _ in 0..2 {
        json_request(&client, &app, "DELETE", &draft_path, revision.clone()).await?;
    }
    let remaining = json_request(&client, &app, "GET", "/api/drafts", Value::Null).await?;
    assert_eq!(remaining.as_array().unwrap().len(), 1);
    assert_eq!(remaining[0]["id"], draft_id);
    json_request(
        &client,
        &app,
        "POST",
        &format!("/api/engines/{id}/preview"),
        json!({"text":"删除草稿后继续试听。","options":{"pitch":4}}),
    )
    .await?;
    let reopened = json_request(
        &client,
        &app,
        "POST",
        &format!("/api/engines/{id}/draft"),
        Value::Null,
    )
    .await?;
    assert_eq!(reopened["id"], id);
    assert_eq!(reopened["provider"], reenabling["provider"]);
    assert_ne!(&reopened["revision"], revision);
    let stale = client
        .delete(format!("{app}{draft_path}"))
        .json(revision)
        .send()
        .await?;
    assert_eq!(stale.status(), StatusCode::BAD_REQUEST);

    json_request(
        &client,
        &app,
        "DELETE",
        &format!("/api/engines/{draft_id}"),
        Value::Null,
    )
    .await?;
    json_request(
        &client,
        &app,
        "DELETE",
        &format!("/api/drafts/{draft_id}"),
        tested["revision"].clone(),
    )
    .await?;
    let db = rusqlite::Connection::open(root.path().join("studio.sqlite3"))?;
    let retained: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM versions WHERE id = ?1)
            OR EXISTS (SELECT 1 FROM tokens WHERE id = ?2)",
        [
            tested["tested"]["version"].as_str().unwrap(),
            tested["tested"]["credentials"]["api_key"]["id"]
                .as_str()
                .unwrap(),
        ],
        |row| row.get(0),
    )?;
    assert!(!retained);
    assert!(
        std::fs::read(root.path().join("studio.sqlite3-wal"))?
            .windows(b"never-forward-this-secret".len())
            .all(|window| window != b"never-forward-this-secret")
    );

    vendor.text_available.store(false, Ordering::Relaxed);
    let retest = client
        .post(format!("{app}/api/text/test"))
        .json(&json!({"id":saved["id"],"settings":saved["settings"]}))
        .send()
        .await?;
    assert_eq!(retest.status(), StatusCode::BAD_REQUEST);
    let profiles = json_request(&client, &app, "GET", "/api/text/profiles", Value::Null).await?;
    assert_eq!(profiles[1]["id"], saved["id"]);
    assert_eq!(profiles[1]["verified"], false);
    let current = json_request(&client, &app, "GET", "/api/settings", Value::Null).await?;
    assert_eq!(current["preferences"]["advanced"], false);
    assert_eq!(current["preferences"]["text_profile"], Value::Null);

    server.abort();
    vendor_task.abort();
    Ok(())
}

#[tokio::test]
async fn deleting_a_draft_discards_its_in_flight_preview() -> Result<()> {
    let root = tempfile::tempdir()?;
    let studio = Studio::open(root.path().to_owned())?;
    studio.update_settings(|settings| settings.advanced = true)?;
    let preview_started = Arc::new(tokio::sync::Notify::new());
    let finish_preview = Arc::new(tokio::sync::Notify::new());
    let (url, vendor) = serve(Router::new().route(
        "/speech",
        post({
            let preview_started = preview_started.clone();
            let finish_preview = finish_preview.clone();
            move |headers: HeaderMap| {
                let preview_started = preview_started.clone();
                let finish_preview = finish_preview.clone();
                async move {
                    assert_eq!(
                        headers[header::AUTHORIZATION],
                        format!("Bearer {TTS_TOKEN}")
                    );
                    preview_started.notify_one();
                    finish_preview.notified().await;
                    ([(header::CONTENT_TYPE, "audio/wav")], wave(16_000))
                }
            }
        }),
    ))
    .await?;
    let (app, server) = run_studio(studio.clone()).await?;
    let client = crate::wire::client()?;
    let draft = json_request(
        &client,
        &app,
        "POST",
        "/api/drafts",
        json!({"provider": {
            "schema_version":1, "name":"Preview fixture", "transport":"http",
            "auth":{"kind":"bearer","credential_ref":"api_key"},
            "request":{"method":"POST","url":format!("{url}/speech"),
                "body":{"kind":"json","value":{"input":{"$input":"segment_text"}}}},
            "response":{"audio":{"decode":"raw"}}
        }}),
    )
    .await?;
    let id = draft["id"].as_str().unwrap();
    let path = format!("/api/drafts/{id}");
    let preview = tokio::spawn(
        client
            .post(format!("{app}{path}/preview"))
            .json(&json!({"revision":draft["revision"],"tokens":tts_tokens()}))
            .send(),
    );
    tokio::time::timeout(Duration::from_secs(5), preview_started.notified()).await?;
    json_request(&client, &app, "DELETE", &path, draft["revision"].clone()).await?;
    finish_preview.notify_one();
    let response = tokio::time::timeout(Duration::from_secs(5), preview).await???;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(studio.drafts()?.is_empty());
    let retained: bool = studio.db.lock().unwrap().query_row(
        "SELECT EXISTS (SELECT 1 FROM audio) OR EXISTS (SELECT 1 FROM tokens)",
        [],
        |row| row.get(0),
    )?;
    assert!(!retained);
    let preview_dir = root.path().join("previews").join(id);
    assert!(!preview_dir.exists() || preview_dir.read_dir()?.next().is_none());
    server.abort();
    vendor.abort();
    Ok(())
}

#[tokio::test]
async fn deleting_book_removes_archived_chapters_exports_and_in_flight_results() -> Result<()> {
    let root = tempfile::tempdir()?;
    let client = crate::wire::client()?;
    let arrived = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let next_arrived = Arc::new(tokio::sync::Notify::new());
    let (url, vendor) = serve(Router::new().route(
        "/v1/audio/speech",
        post({
            let arrived = arrived.clone();
            let release = release.clone();
            let next_arrived = next_arrived.clone();
            move |Json(input): Json<Value>| {
                let arrived = arrived.clone();
                let release = release.clone();
                let next_arrived = next_arrived.clone();
                async move {
                    let text = input["input"].as_str().unwrap_or_default();
                    if text.contains("第二章 夜晚") {
                        arrived.notify_one();
                        release.notified().await;
                    }
                    if text == "保留书稿。" {
                        next_arrived.notify_one();
                    }
                    ([(header::CONTENT_TYPE, "audio/wav")], wave(16_000))
                }
            }
        }),
    ))
    .await?;
    let studio = Studio::open(root.path().to_owned())?;
    let engine = engine(json!({
        "schema_version":1, "name":"Test TTS", "transport":"http", "concurrency":1,
        "request":{"method":"POST","url":format!("{url}/v1/audio/speech"),
            "body":{"kind":"json","value":{"input":{"$input":"segment_text"}}}},
        "response":{"audio":{"decode":"raw"}}
    }))?;
    studio.save_engine(&engine, &Default::default())?;
    studio.update_settings(|settings| {
        settings.advanced = true;
        settings.default_engine = Some(engine.id);
        settings.network.concurrency = 2;
    })?;
    let (app, server) = run_studio(studio).await?;
    let manuscript =
        json!({"title":"同名书稿","text":"第一章 早晨\n\n原文。\n\n第二章 夜晚\n\n后续原文。"});
    let book = json_request(&client, &app, "POST", "/api/books", manuscript).await?;
    let other = json_request(
        &client,
        &app,
        "POST",
        "/api/books",
        json!({"title":"同名书稿","text":"保留书稿。"}),
    )
    .await?;
    let id = book["id"].as_str().unwrap();
    let book_path = format!("/api/books/{id}");
    let chapter_path =
        |chapter: &Value| format!("/api/chapters/{}", chapter["id"].as_str().unwrap());
    let first = &book["chapters"][0];
    let second = &book["chapters"][1];
    let first_job = json_request(
        &client,
        &app,
        "POST",
        &format!("{}/generate", chapter_path(first)),
        json!({"revision":first["revision"]}),
    )
    .await?;
    let finished = completed(&client, &app, first_job["id"].as_str().unwrap()).await?;
    let audio = finished["segments"][0]["audio"].as_str().unwrap();
    let mp3 = json_request(
        &client,
        &app,
        "POST",
        &format!("{}/export", chapter_path(first)),
        Value::Null,
    )
    .await?;
    let zip = json_request(
        &client,
        &app,
        "POST",
        &format!("{book_path}/export"),
        json!({}),
    )
    .await?;
    json_request(
        &client,
        &app,
        "PUT",
        &format!("{book_path}/chapters"),
        json!({
            "structure_version":book["structure_version"],
            "chapters":[{"id":second["id"],"revision":second["revision"],"title":second["title"]}]
        }),
    )
    .await?;
    let running = json_request(
        &client,
        &app,
        "POST",
        &format!("{}/generate", chapter_path(second)),
        json!({"revision":second["revision"]}),
    )
    .await?;
    tokio::time::timeout(Duration::from_secs(5), arrived.notified()).await?;

    for _ in 0..2 {
        assert_eq!(
            client
                .delete(format!("{app}{book_path}"))
                .send()
                .await?
                .status(),
            StatusCode::NO_CONTENT
        );
    }
    let books = json_request(&client, &app, "GET", "/api/books", Value::Null).await?;
    assert_eq!(books.as_array().unwrap().len(), 1);
    assert_eq!(books[0]["id"], other["id"]);
    for path in [
        format!("{book_path}/source"),
        format!("{book_path}/exports/{}", zip["id"].as_str().unwrap()),
        chapter_path(second),
        format!("/api/jobs/{}", first_job["id"].as_str().unwrap()),
        format!("/api/jobs/{}", running["id"].as_str().unwrap()),
        format!("/api/audio/{audio}"),
        format!("/api/audio/{}", mp3["id"].as_str().unwrap()),
    ] {
        assert_eq!(
            client.get(format!("{app}{path}")).send().await?.status(),
            StatusCode::BAD_REQUEST,
            "{path}"
        );
    }
    assert!(!root.path().join(format!("books/.deleted-{id}")).exists());

    let remaining = &other["chapters"][0];
    let remaining_job = json_request(
        &client,
        &app,
        "POST",
        &format!("{}/generate", chapter_path(remaining)),
        json!({"revision":remaining["revision"]}),
    )
    .await?;
    assert!(
        tokio::time::timeout(Duration::from_millis(400), next_arrived.notified())
            .await
            .is_err(),
        "a second request used the engine before the deleted book's worker exited"
    );
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), next_arrived.notified()).await?;
    let finished = completed(&client, &app, remaining_job["id"].as_str().unwrap()).await?;
    assert!(finished["segments"][0]["audio"].is_string());
    assert!(!root.path().join(format!("books/{id}")).exists());
    server.abort();
    vendor.abort();
    Ok(())
}

#[tokio::test]
async fn book_delete_reports_incomplete_file_cleanup_and_supports_retry() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (app, server) = run_app(root.path()).await?;
    let client = crate::wire::client()?;
    let id = Uuid::new_v4();
    let books = root.path().join("books");
    let staged = books.join(format!(".deleted-{id}"));
    std::fs::create_dir(&books)?;
    std::fs::write(&staged, b"File obstructing cleanup of the staged directory")?;

    let endpoint = format!("{app}/api/books/{id}");
    let response = client.delete(&endpoint).send().await?;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let error: Value = response.json().await?;
    assert_eq!(error["code"], "book_cleanup_failed");
    assert!(staged.exists());

    std::fs::rename(&staged, root.path().join("cleanup-obstruction"))?;
    std::fs::create_dir(&staged)?;
    std::fs::write(staged.join("source.txt"), b"Staged manuscript")?;
    let response = client.delete(&endpoint).send().await?;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(!staged.exists());
    server.abort();
    Ok(())
}

#[tokio::test]
async fn batch_generation_queues_pending_revisions_with_saved_narration() -> Result<()> {
    let root = tempfile::tempdir()?;
    let studio = Studio::open(root.path().into())?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let app = format!("http://{}", listener.local_addr()?);
    let app_studio = studio.clone();
    // Serve the API without starting dispatch so the existing queued states stay deterministic.
    let server = tokio::spawn(async move {
        let _ = api::serve(listener, app_studio).await;
    });
    let client = crate::wire::client()?;
    let engine_config = |name| {
        json!({
            "config":{"name":name,"base_url":format!("{app}/v1"),"model":"model","voice":"reader","speed":true},
            "tokens":tts_tokens()
        })
    };
    let default = json_request(
        &client,
        &app,
        "POST",
        "/api/engines",
        engine_config("Default"),
    )
    .await?;
    let alternate = json_request(
        &client,
        &app,
        "POST",
        "/api/engines",
        engine_config("Alternate"),
    )
    .await?;
    let original = (1..=10)
        .map(|index| format!("第{index}章 测试{index}\n这是第{index}章的正文。"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let book = json_request(
        &client,
        &app,
        "POST",
        "/api/books",
        json!({ "title":"批量测试", "text":original }),
    )
    .await?;
    let book_path = format!("/api/books/{}", book["id"].as_str().unwrap());
    let chapters = book["chapters"].as_array().unwrap();
    assert_eq!(chapters.len(), 10);
    let chapter_path =
        |index: usize| format!("/api/chapters/{}", chapters[index]["id"].as_str().unwrap());
    json_request(
        &client,
        &app,
        "PUT",
        &format!("{book_path}/voice"),
        json!({"engine":default["id"], "options":{"speed":1.2}}),
    )
    .await?;
    json_request(
        &client,
        &app,
        "PUT",
        &format!("{}/voice", chapter_path(3)),
        json!({"engine":alternate["id"], "options":{"speed":0.9}}),
    )
    .await?;

    let mut existing = std::collections::BTreeMap::new();
    for index in [0, 1, 4, 5, 6, 7, 9] {
        let job = json_request(
            &client,
            &app,
            "POST",
            &format!("{}/generate", chapter_path(index)),
            json!({"revision":chapters[index]["revision"]}),
        )
        .await?;
        existing.insert(index, job["id"].as_str().unwrap().to_owned());
    }
    for index in [4, 7] {
        json_request(
            &client,
            &app,
            "POST",
            &format!("/api/jobs/{}/stop", existing[&index]),
            Value::Null,
        )
        .await?;
    }
    let last_existing = {
        let db = studio.db.lock().unwrap();
        db.execute(
            "UPDATE segments SET state = 'done' WHERE job IN (?1, ?2)",
            [&existing[&0], &existing[&6]],
        )?;
        db.execute(
            "UPDATE segments SET state = 'unknown' WHERE job = ?1",
            [&existing[&5]],
        )?;
        let checkpoint = r#"{"task_id":"vendor-job"}"#;
        db.execute(
            "UPDATE segments SET checkpoint = ?1 WHERE job = ?2",
            [checkpoint, &existing[&7]],
        )?;
        db.execute(
            "UPDATE segments SET state = 'failed', error = 'poll failed', checkpoint = ?1 WHERE job = ?2",
            [checkpoint, &existing[&9]],
        )?;
        db.query_row("SELECT MAX(rowid) FROM jobs", [], |row| {
            row.get::<_, i64>(0)
        })?
    };
    let mut revised = Value::Null;
    for index in [5, 6, 7, 9] {
        let edit = json_request(
            &client,
            &app,
            "PUT",
            &chapter_path(index),
            json!({"revision":chapters[index]["revision"], "text":"这里有新的正文。"}),
        )
        .await?;
        if index == 6 {
            revised = edit["revision"].clone();
        }
    }
    // Simulate a stored value that is invalid for the engine's current option schema.
    studio.set_voice(
        chapters[8]["id"].as_str().unwrap().parse()?,
        true,
        Some(&crate::books::Voice {
            engine: Some(default["id"].as_str().unwrap().parse()?),
            options: Options::from([("speed".to_owned(), json!(10))]),
        }),
    )?;

    let batch = format!("{book_path}/generate");
    let queue = || json_request(&client, &app, "POST", &batch, Value::Null);
    let (first, second) = tokio::try_join!(queue(), queue())?;
    assert_eq!(
        first["submitted"].as_u64().unwrap() + second["submitted"].as_u64().unwrap(),
        3,
        "{first} {second}"
    );
    for result in [first, second] {
        assert_eq!(result["complete"], 1);
        assert_eq!(
            result["submitted"].as_u64().unwrap() + result["active"].as_u64().unwrap(),
            4
        );
        let issues = result["issues"].as_array().unwrap();
        assert_eq!(issues.len(), 5, "{issues:?}");
        for (issue, index) in issues.iter().zip([4, 5, 7, 8, 9]) {
            assert_eq!(issue["chapter"], chapters[index]["id"]);
            assert!(!issue["error"].as_str().unwrap().is_empty());
        }
    }

    let rows = {
        let db = studio.db.lock().unwrap();
        let mut statement = db.prepare(
            "SELECT chapter, revision, engine, json_extract(options, '$.speed'), whole
            FROM jobs WHERE rowid > ?1 ORDER BY rowid",
        )?;
        statement
            .query_map([last_existing], |row| {
                Ok(json!([
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, f64>(3)?,
                    row.get::<_, bool>(4)?
                ]))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    assert_eq!(
        rows,
        [
            json!([
                chapters[2]["id"],
                chapters[2]["revision"],
                default["id"],
                1.2,
                true
            ]),
            json!([
                chapters[3]["id"],
                chapters[3]["revision"],
                alternate["id"],
                0.9,
                true
            ]),
            json!([chapters[6]["id"], revised, default["id"], 1.2, true]),
        ]
    );
    for index in [4, 5, 7, 9] {
        let current_job = json_request(
            &client,
            &app,
            "GET",
            &format!("{}/job", chapter_path(index)),
            Value::Null,
        )
        .await?;
        assert_eq!(current_job["id"], existing[&index]);
    }
    server.abort();
    Ok(())
}

#[tokio::test]
async fn batch_audio_is_available_through_browser_voice_options() -> Result<()> {
    let requests = Arc::new(AtomicUsize::new(0));
    let waiting = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let (vendor, upstream) = serve(Router::new().route(
        "/audio/speech",
        post({
            let (requests, waiting, release) = (requests.clone(), waiting.clone(), release.clone());
            move |Json(body): Json<Value>| {
                let (waiting, release) = (waiting.clone(), release.clone());
                requests.fetch_add(1, Ordering::Relaxed);
                async move {
                    if body["input"].as_str().unwrap().contains("等待最后一段") {
                        waiting.notify_one();
                        release.notified().await;
                    }
                    wave(16_000)
                }
            }
        }),
    ))
    .await?;
    let dir = tempfile::tempdir()?;
    let studio = Studio::open(dir.path().into())?;
    studio.update_settings(|settings| settings.segmentation.short_chars = 5)?;
    let (app, server) = run_studio(studio).await?;
    let client = crate::wire::client()?;
    let engine = json_request(&client, &app, "POST", "/api/engines", json!({
        "config": {"name":"Fixture","base_url":vendor,"model":"fixture","voice":"reader","speed":true},
        "tokens": tts_tokens()
    })).await?;
    json_request(
        &client,
        &app,
        "PATCH",
        "/api/settings",
        json!({
            "network": {"concurrency_enabled": false}
        }),
    )
    .await?;
    let book = json_request(&client, &app, "POST", "/api/books", json!({
        "title": "Batch audio", "text": "第一章 晨光\n清晨的开头。\n\n清晨的结尾。\n第二章 夜色\n夜晚的开头。\n\n等待最后一段。"
    })).await?;
    let book_id = book["id"].as_str().unwrap();
    let chapter_path = |index: usize| {
        format!(
            "/api/chapters/{}",
            book["chapters"][index]["id"].as_str().unwrap()
        )
    };
    let first = chapter_path(0);
    let second = chapter_path(1);
    let batch = json_request(
        &client,
        &app,
        "POST",
        &format!("/api/books/{book_id}/generate"),
        Value::Null,
    )
    .await?;
    assert_eq!(batch["submitted"], 2);
    tokio::time::timeout(Duration::from_secs(5), waiting.notified()).await?;

    let first_view = json_request(&client, &app, "GET", &first, Value::Null).await?;
    let second_view = json_request(&client, &app, "GET", &second, Value::Null).await?;
    assert_eq!(first_view["options"]["speed"], json!(1.0));
    assert_eq!(first_view["job"]["done"], 2);
    assert_eq!(second_view["job"]["done"], 1);
    assert_eq!(second_view["job"]["active"], true);

    // JSON.stringify sends an integral browser number as 1, including for a default of 1.0.
    let voice = json!({"engine":engine["id"], "options":{"voice":"reader", "speed":1}});
    let preview = json_request(
        &client,
        &app,
        "POST",
        &format!("{second}/view"),
        voice.clone(),
    )
    .await?;
    let export = client
        .post(format!("{app}{first}/export"))
        .json(&voice)
        .send()
        .await?;
    assert!(
        preview["spans"][0]["audio"].is_string() && export.status().is_success(),
        "batch preview has audio {}, chapter export returned {}",
        preview["spans"][0]["audio"],
        export.status(),
    );
    assert_eq!(
        preview["spans"][0]["audio"],
        second_view["job"]["segments"][0]["audio"]
    );
    assert!(preview["spans"][1]["audio"].is_null());
    let segment = preview["spans"][0]["audio"].as_str().unwrap();
    let playback = client
        .get(format!("{app}/api/audio/{segment}"))
        .header(header::RANGE, "bytes=0-15")
        .send()
        .await?;
    assert_eq!(playback.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(&playback.bytes().await?[..4], b"RIFF");

    let mp3 = export.json::<Value>().await?;
    let chapter_audio = format!("{app}/api/audio/{}", mp3["id"].as_str().unwrap());
    let playback = client
        .get(&chapter_audio)
        .header(header::RANGE, "bytes=0-15")
        .send()
        .await?;
    assert_eq!(playback.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(playback.headers()[header::CONTENT_TYPE], "audio/mpeg");
    let download = client
        .get(format!("{chapter_audio}/download"))
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(download.headers()[header::CONTENT_TYPE], "audio/mpeg");
    assert_eq!(audio::format(&download.bytes().await?)?, "mp3");
    assert_eq!(book_archive(&client, &app, book_id).await?.len(), 1);

    release.notify_one();
    let done = completed(&client, &app, second_view["job"]["id"].as_str().unwrap()).await?;
    assert_eq!(done["done"], 2);
    assert_eq!(book_archive(&client, &app, book_id).await?.len(), 2);
    assert_eq!(requests.load(Ordering::Relaxed), 4);

    // A newer, manually regenerated segment should be found using the saved default as well.
    let regenerated = json_request(
        &client, &app, "POST", &format!("{first}/generate"),
        json!({"revision": first_view["chapter"]["revision"], "voice": voice, "index": 0, "force": true}),
    ).await?;
    let regenerated = completed(&client, &app, regenerated["id"].as_str().unwrap()).await?;
    let updated = json_request(&client, &app, "GET", &first, Value::Null).await?;
    assert_ne!(
        updated["spans"][0]["audio"],
        first_view["spans"][0]["audio"]
    );
    assert_eq!(
        updated["spans"][0]["audio"],
        regenerated["segments"][0]["audio"]
    );
    assert_eq!(requests.load(Ordering::Relaxed), 5);

    upstream.abort();
    server.abort();
    Ok(())
}

#[tokio::test]
async fn deleting_engines_updates_inheritance_and_preserves_queued_jobs() -> Result<()> {
    let root = tempfile::tempdir()?;
    let studio = Studio::open(root.path().into())?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let app = format!("http://{}", listener.local_addr()?);
    let app_studio = studio.clone();
    let server = tokio::spawn(async move {
        let _ = api::serve(listener, app_studio).await;
    });
    // Leave the job queued until after its engine has been removed from settings.
    let (url, vendor) = serve(Router::new().route(
        "/v1/audio/speech",
        post(|headers: HeaderMap| async move {
            assert_eq!(
                headers[header::AUTHORIZATION],
                format!("Bearer {TTS_TOKEN}")
            );
            ([(header::CONTENT_TYPE, "audio/wav")], wave(16_000))
        }),
    ))
    .await?;
    let client = crate::wire::client()?;
    let engine = |name: &str, token: &str| {
        json!({
            "config":{"name":name,"base_url":format!("{url}/v1"),"model":"model","voice":"reader"},
            "tokens":{"api_key":token}
        })
    };
    let first = json_request(
        &client,
        &app,
        "POST",
        "/api/engines",
        engine("同名引擎", TTS_TOKEN),
    )
    .await?;
    let second = json_request(
        &client,
        &app,
        "POST",
        "/api/engines",
        engine("同名引擎", "unused-token"),
    )
    .await?;
    let first_path = format!("/api/engines/{}", first["id"].as_str().unwrap());
    let second_path = format!("/api/engines/{}", second["id"].as_str().unwrap());
    let book = json_request(
        &client,
        &app,
        "POST",
        "/api/books",
        json!({
            "title":"保留书稿","text":"第一章 早晨\n\n原文。\n\n第二章 夜晚\n\n后续原文。"
        }),
    )
    .await?;
    let book_path = format!("/api/books/{}", book["id"].as_str().unwrap());
    let first_chapter = format!(
        "/api/chapters/{}",
        book["chapters"][0]["id"].as_str().unwrap()
    );
    let second_chapter = format!(
        "/api/chapters/{}",
        book["chapters"][1]["id"].as_str().unwrap()
    );
    for (path, id) in [
        (&book_path, &first["id"]),
        (&first_chapter, &first["id"]),
        (&second_chapter, &second["id"]),
    ] {
        json_request(
            &client,
            &app,
            "PUT",
            &format!("{path}/voice"),
            json!({"engine":id,"options":{"voice":"chapter-voice"}}),
        )
        .await?;
    }
    let job = json_request(
        &client,
        &app,
        "POST",
        &format!("{first_chapter}/generate"),
        json!({"revision":book["chapters"][0]["revision"]}),
    )
    .await?;
    assert_eq!(job["active"], true);
    let prefs = json_request(&client, &app, "DELETE", &first_path, Value::Null).await?;
    assert_eq!(prefs["default_engine"], second["id"]);
    assert_eq!(
        json_request(&client, &app, "DELETE", &first_path, Value::Null).await?,
        prefs
    );
    let updated = json_request(&client, &app, "GET", &book_path, Value::Null).await?;
    assert_eq!(updated["voice"], json!({"engine":null,"options":{}}));
    assert_eq!(updated["chapters"][0]["voice"], Value::Null);
    assert_eq!(updated["chapters"][1]["voice"]["engine"], second["id"]);
    let view = json_request(&client, &app, "GET", &first_chapter, Value::Null).await?;
    assert_eq!(view["engine"], second["id"]);
    assert_eq!(view["options"]["voice"], "reader");

    let mut stale = engine("旧表单", "stale-token");
    stale["id"] = first["id"].clone();
    let response = client
        .post(format!("{app}/api/engines"))
        .json(&stale)
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_request(&client, &app, "GET", "/api/engines", Value::Null).await?,
        json!([second])
    );
    let prefs = json_request(&client, &app, "DELETE", &second_path, Value::Null).await?;
    assert_eq!(prefs["default_engine"], Value::Null);
    let view = json_request(&client, &app, "GET", &second_chapter, Value::Null).await?;
    assert_eq!(view["chapter"]["voice"], Value::Null);
    assert_eq!(view["engine"], Value::Null);
    let tokens: Vec<String> = studio
        .db
        .lock()
        .unwrap()
        .prepare("SELECT value FROM tokens")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    assert_eq!(tokens, [TTS_TOKEN]);

    jobs::start(studio).await?;
    let finished = completed(&client, &app, job["id"].as_str().unwrap()).await?;
    assert_eq!(finished["engine"], first["id"]);
    assert_eq!(finished["total"], finished["done"]);
    assert!(finished["segments"][0]["audio"].is_string());
    vendor.abort();
    server.abort();
    Ok(())
}

#[tokio::test]
async fn deleting_text_connections_updates_selection_and_removes_tokens() -> Result<()> {
    use tokio::sync::Notify;

    let root = tempfile::tempdir()?;
    let testing_replacement = Arc::new(Notify::new());
    let resume_test = Arc::new(Notify::new());
    let upstream = Router::new().route("/v1/chat/completions", post({
        let testing_replacement = testing_replacement.clone();
        let resume_test = resume_test.clone();
        move |headers: HeaderMap| {
            let testing_replacement = testing_replacement.clone();
            let resume_test = resume_test.clone();
            async move {
                match headers.get(header::AUTHORIZATION).and_then(|value| value.to_str().ok()) {
                    Some("Bearer first-text-token" | "Bearer second-text-token" | "Bearer rotated-text-token") => (),
                    Some("Bearer delayed-text-token") => {
                        testing_replacement.notify_one();
                        resume_test.notified().await;
                    }
                    _ => return StatusCode::UNAUTHORIZED.into_response(),
                }
                Json(json!({"choices":[{"message":{"content":"{\"ok\":true}"},"finish_reason":"stop"}]}))
                    .into_response()
            }
        }
    }));
    let (url, vendor) = serve(upstream).await?;
    let (app, server) = run_app(root.path()).await?;
    let client = crate::wire::client()?;
    let connection = |name: &str, token: &str| {
        json!({"settings":{"name":name,"preset":"openai-compatible","base_url":url,"model":"text-model"},
            "tokens":{"api_key":token}})
    };
    let tts = json_request(&client, &app, "POST", "/api/engines", json!({
        "config":{"name":"普通语音","base_url":format!("{url}/v1"),"model":"voice-model","voice":"reader"},
        "tokens":tts_tokens()
    })).await?;
    let first = json_request(
        &client,
        &app,
        "POST",
        "/api/text/profiles",
        connection("文本 A", "first-text-token"),
    )
    .await?;
    let second = json_request(
        &client,
        &app,
        "POST",
        "/api/text/profiles",
        connection("文本 B", "second-text-token"),
    )
    .await?;
    let second_id = second["id"].as_str().context("missing second profile")?;
    let second_path = format!("/api/text/profiles/{second_id}");
    let mut rotated = connection("文本 B", "rotated-text-token");
    rotated["id"] = second["id"].clone();
    let updated = json_request(&client, &app, "POST", "/api/text/profiles", rotated).await?;
    assert!(updated["verified"] == true && updated["credentials"] != second["credentials"]);
    let unverified = json_request(
        &client,
        &app,
        "POST",
        "/api/text/profiles",
        connection("未验证", "rejected-text-token"),
    )
    .await?;
    assert_eq!(unverified["verified"], false);
    let mut prefs =
        json_request(&client, &app, "GET", "/api/settings", Value::Null).await?["preferences"]
            .clone();
    prefs["advanced"] = json!(true);
    json_request(&client, &app, "PUT", "/api/settings", prefs).await?;

    let mut delayed = connection("文本 B", "delayed-text-token");
    delayed["id"] = second["id"].clone();
    let in_flight = tokio::spawn(
        client
            .post(format!("{app}/api/text/profiles"))
            .json(&delayed)
            .send(),
    );
    tokio::time::timeout(Duration::from_secs(5), testing_replacement.notified()).await?;
    let remaining = json_request(&client, &app, "DELETE", &second_path, Value::Null).await?;
    resume_test.notify_one();
    assert_eq!(in_flight.await??.status(), StatusCode::BAD_REQUEST);
    assert_eq!(remaining["text_profile"], first["id"]);
    assert_eq!(remaining["advanced"], true);
    assert_eq!(
        json_request(&client, &app, "DELETE", &second_path, Value::Null).await?,
        remaining
    );

    let first_path = format!("/api/text/profiles/{}", first["id"].as_str().unwrap());
    let final_settings = json_request(&client, &app, "DELETE", &first_path, Value::Null).await?;
    assert_eq!(final_settings["text_profile"], Value::Null);
    assert_eq!(final_settings["advanced"], false);
    assert_eq!(final_settings["default_engine"], tts["id"]);
    let remaining_profiles =
        json_request(&client, &app, "GET", "/api/text/profiles", Value::Null).await?;
    assert_eq!(remaining_profiles.as_array().unwrap().len(), 1);
    assert_eq!(remaining_profiles[0]["id"], unverified["id"]);
    let db = rusqlite::Connection::open(root.path().join("studio.sqlite3"))?;
    let tokens: Vec<String> = db
        .prepare("SELECT value FROM tokens ORDER BY value")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    assert_eq!(tokens, ["rejected-text-token", TTS_TOKEN]);
    server.abort();
    vendor.abort();
    Ok(())
}

fn engine(definition: Value) -> Result<Engine> {
    Ok(Engine {
        id: Uuid::new_v4(),
        version: Uuid::new_v4(),
        provider: provider::parse(definition)?,
        credentials: Default::default(),
        openai: None,
    })
}

#[tokio::test]
async fn generated_subdomains_follow_editable_options_through_preview_and_enable() -> Result<()> {
    let root = tempfile::tempdir()?;
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let address = upstream.local_addr()?;
    let suffix = format!("http://speech.fixture.test:{}", address.port());
    let binding = json!({"$option":"workspace_id"});
    let definition = json!({
        "schema_version":1,"name":"多业务空间语音","transport":"http",
        "auth":{"kind":"bearer","credential_ref":"api_key"},
        "options":{"workspace_id":{"label":"业务空间 ID","type":"text","required":true}},
        "prepare":[{"request":{"method":"GET","url":format!("{suffix}/metadata")},"output":{}}],
        "request":{"method":"POST","url":format!("{suffix}/tts?mode=audio"),"subdomain":binding,
            "path":["synthesis"],"body":{"kind":"json","value":{"text":{"$input":"segment_text"}}}},
        "response":{"audio":{"decode":"raw","format":"wav"}}
    });
    let provider = provider::parse(definition.clone())?;
    for invalid in ["", "-a", "a-", "a.b", "a/b", "a:b", "汉字"] {
        let options = Options::from([("workspace_id".to_owned(), json!(invalid))]);
        assert!(provider.options(&options).is_err(), "accepted {invalid:?}");
    }
    let mut fixed = definition.clone();
    fixed["request"]
        .as_object_mut()
        .unwrap()
        .remove("subdomain");
    assert_ne!(
        provider.binding_destinations(),
        provider::parse(fixed)?.binding_destinations()
    );

    let received = Arc::new(Mutex::new(Vec::new()));
    let stub = Router::new()
        .route("/v1/chat/completions", post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let definition = definition.clone();
            async move {
                assert_eq!(headers[header::AUTHORIZATION], &format!("Bearer {TEXT_TOKEN}"));
                let prompt = body["messages"][1]["content"].as_str().unwrap();
                let output = if prompt.contains("Reply with this JSON") {
                    json!({"ok":true})
                } else {
                    let rules = body["messages"][0]["content"].as_str().unwrap();
                    assert!(rules.contains("request.subdomain") && rules.contains("omit input_limit"));
                    json!({"status":"ready","provider":definition})
                };
                Json(json!({"choices":[{"message":{"content":output.to_string()},"finish_reason":"stop"}]}))
            }
        }))
        .route("/metadata", get(|headers: HeaderMap| async move {
            assert!(!headers.contains_key(header::AUTHORIZATION));
            Json(json!({}))
        }))
        .route("/tts/synthesis", post({
            let received = received.clone();
            move |uri: axum::http::Uri, headers: HeaderMap, Json(body): Json<Value>| {
                let received = received.clone();
                async move {
                    assert_eq!(uri.query(), Some("mode=audio"));
                    assert_eq!(headers[header::AUTHORIZATION], &format!("Bearer {TTS_TOKEN}"));
                    let host = headers[header::HOST].to_str().unwrap().to_owned();
                    let length = body["text"].as_str().unwrap().chars().count();
                    received.lock().unwrap().push((host, length));
                    ([(header::CONTENT_TYPE, "audio/wav")], wave(16_000))
                }
            }
        }));
    let vendor = tokio::spawn(async move {
        let _ = axum::serve(upstream, stub).await;
    });
    let studio = Studio::open(root.path().into())?;
    studio.set_test_http_client(
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve("speech.fixture.test", address)
            .resolve("first.speech.fixture.test", address)
            .resolve("second.speech.fixture.test", address)
            .build()?,
    );
    let app_listener = TcpListener::bind("127.0.0.1:0").await?;
    let app = format!("http://{}", app_listener.local_addr()?);
    let server = tokio::spawn(api::serve(app_listener, studio));
    let client = crate::wire::client()?;
    json_request(&client, &app, "POST", "/api/text/profiles", json!({
        "settings":{"name":"文本连接","preset":"openai-compatible","base_url":format!("http://{address}"),"model":"fixture"},
        "tokens":{"api_key":TEXT_TOKEN}
    })).await?;
    let mut prefs =
        json_request(&client, &app, "GET", "/api/settings", Value::Null).await?["preferences"]
            .clone();
    prefs["advanced"] = json!(true);
    json_request(&client, &app, "PUT", "/api/settings", prefs).await?;
    let generated = json_request(&client, &app, "POST", "/api/text/generate", json!({
        "documentation":"POST https://{WorkspaceId}.region.example.com/tts", "requirements":"开放业务空间 ID"
    })).await?;
    let draft = &generated["draft"];
    assert_eq!(
        draft["provider"]["input_limit"],
        json!({"unit":"character","measure":"segment_text","max_exclusive":501})
    );
    let path = format!(
        "/api/drafts/{}",
        draft["id"].as_str().context("缺少草稿 ID")?
    );
    let preview = |text: String| {
        json!({"revision":draft["revision"], "tokens":tts_tokens(),
        "preview":{"text":text,"options":{"workspace_id":"First"}}})
    };
    let too_long = client
        .post(format!("{app}{path}/preview"))
        .json(&preview("海".repeat(501)))
        .send()
        .await?;
    assert_eq!(too_long.status(), StatusCode::BAD_REQUEST);
    assert!(received.lock().unwrap().is_empty());

    let tested = json_request(
        &client,
        &app,
        "POST",
        &format!("{path}/preview"),
        preview("海".repeat(500)),
    )
    .await?;
    assert!(tested["provider"]["options"]["workspace_id"]["default"].is_null());
    let engine = json_request(
        &client,
        &app,
        "POST",
        &format!("{path}/enable"),
        tested["revision"].clone(),
    )
    .await?;
    assert_eq!(
        engine["provider"]["options"]["workspace_id"]["default"],
        "First"
    );
    let engine_preview = format!("/api/engines/{}/preview", engine["id"].as_str().unwrap());
    json_request(
        &client,
        &app,
        "POST",
        &engine_preview,
        json!({"text":"默认空间"}),
    )
    .await?;
    json_request(
        &client,
        &app,
        "POST",
        &engine_preview,
        json!({"text":"另一个空间","options":{"workspace_id":"second"}}),
    )
    .await?;
    let first = format!("first.speech.fixture.test:{}", address.port());
    let second = format!("second.speech.fixture.test:{}", address.port());
    assert_eq!(
        *received.lock().unwrap(),
        [(first.clone(), 500), (first, 4), (second, 5)]
    );
    server.abort();
    vendor.abort();
    Ok(())
}

#[tokio::test]
async fn request_encodings_and_streams() -> Result<()> {
    let stub = Router::new()
        .route("/form/{voice}", post(|Path(voice): Path<String>, headers: HeaderMap, body: String| async move {
            assert_eq!(voice, "女声 & narrator");
            assert_eq!(headers[header::CONTENT_TYPE], "application/x-www-form-urlencoded");
            let form: Vec<_> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
            assert!(form.iter().any(|(key, value)| key == "tex" && value == "甲 & <乙>"));
            assert!(form.iter().any(|(key, value)| key == "tok" && !value.is_empty()));
            ([(header::CONTENT_TYPE,"audio/wav")], wave(16_000))
        }))
        .route("/ssml", post(|headers: HeaderMap, body: String| async move {
            assert_eq!(headers[header::CONTENT_TYPE], "application/ssml+xml");
            assert_eq!(body, "<speak>甲 &amp; &lt;乙&gt;</speak>");
            ([(header::CONTENT_TYPE,"audio/wav")], wave(16_000))
        }))
        .route("/events", post(|| async {
            let audio = STANDARD.encode(wave(16_000));
            let body = format!("event: chunk\r\ndata: {{\"audio\":\"{audio}\"}}\r\n\r\nevent: done\r\ndata: {{}}\r\n\r\n");
            let chunks = body.as_bytes().chunks(229).map(|chunk| Ok::<_, std::io::Error>(chunk.to_vec())).collect::<Vec<_>>();
            ([(header::CONTENT_TYPE,"text/event-stream")], Body::from_stream(futures_util::stream::iter(chunks)))
        }))
        .route("/json", post(|| async {
            let audio = STANDARD.encode(wave(16_000));
            ([(header::CONTENT_TYPE,"application/json")], format!("{{\"audio\":\"{audio}\"}}{{\"end\":true}}"))
        }));
    let (url, vendor) = serve(stub).await?;
    let executor = Executor::new()?;
    for (transport, path, auth, request, response) in [
        (
            "http",
            "/form",
            json!({"kind":"form","name":"tok","credential_ref":"api_key"}),
            json!({"path":["女声 & narrator"],"body":{"kind":"form","fields":{"tex":{"$input":"segment_text"}}}}),
            json!({"audio":{"decode":"raw"}}),
        ),
        (
            "http",
            "/ssml",
            json!({"kind":"none"}),
            json!({"body":{"kind":"ssml","template":"<speak>{{segment_text}}</speak>"}}),
            json!({"audio":{"decode":"raw"}}),
        ),
        (
            "sse",
            "/events",
            json!({"kind":"none"}),
            json!({}),
            json!({"audio":{"decode":"base64","pointer":"/audio"},"complete":{"pointer":"/_event","equals":"done"}}),
        ),
        (
            "json_stream",
            "/json",
            json!({"kind":"none"}),
            json!({}),
            json!({"audio":{"decode":"base64","pointer":"/audio"},"complete":{"pointer":"/end","equals":true}}),
        ),
    ] {
        let mut request = request;
        request["method"] = json!("POST");
        request["url"] = json!(format!("{url}{path}"));
        let engine = engine(
            json!({"schema_version":1,"name":"fixture", "transport":transport,"auth":auth,
            "input_limit":{"unit":"character","max_exclusive":50},"request":request,"response":response}),
        )?;
        let result = executor
            .synthesize(
                &engine,
                RequestContext {
                    text: "甲 & <乙>",
                    options: &Options::new(),
                    tokens: &tts_tokens(),
                    id: "request-1",
                    resume: None,
                },
                |_| Ok(()),
            )
            .await?;
        assert_eq!(result, wave(16_000));
    }
    vendor.abort();
    Ok(())
}

#[tokio::test]
async fn plans_a_rendered_body_before_preparing_the_request_path() -> Result<()> {
    let (url, vendor) = serve(
        Router::new()
            .route(
                "/voice-config",
                get(|| async { Json(json!({"name": "narrator"})) }),
            )
            .route(
                "/synthesize/narrator",
                post(|Json(body): Json<Value>| async move {
                    assert_eq!(body["text"], "Sample text.");
                    wave(16_000)
                }),
            ),
    )
    .await?;
    let engine = engine(json!({
        "schema_version": 1, "name": "Voice configuration", "transport": "http",
        "input_limit": {"unit": "utf8_bytes", "measure": "rendered_body", "max_exclusive": 80},
        "prepare": [{"request": {"method": "GET", "url": format!("{url}/voice-config")},
            "output": {"captures": {"voice": {"pointer": "/name"}}}}],
        "request": {"method": "POST", "url": format!("{url}/synthesize"),
            "path": [{"$capture": "voice"}], "body": {"kind": "json", "value": {"text": {"$input": "segment_text"}}}},
        "response": {"audio": {"decode": "raw"}}
    }))?;
    assert!(engine.provider.fits("Sample text.", &Options::new())?);
    let audio = Executor::new()?
        .synthesize(
            &engine,
            RequestContext {
                text: "Sample text.",
                options: &Options::new(),
                tokens: &tts_tokens(),
                id: "sample",
                resume: None,
            },
            |_| Ok(()),
        )
        .await?;
    assert_eq!(audio, wave(16_000));
    vendor.abort();
    Ok(())
}

#[test]
fn credential_inheritance_preserves_transport_security() -> Result<()> {
    let engine = engine(json!({
        "schema_version": 1, "name": "Transport policy", "transport": "http",
        "auth": {"kind": "bearer", "credential_ref": "api_key"},
        "request": {"method": "POST", "url": "https://tts.example.test:8443/speech"},
        "prepare": [{"request": {"method": "GET", "url": "http://tts.example.test:8443/voices"},
            "output": {}}],
        "response": {"audio": {"decode": "raw"}}
    }))?;
    let destinations = engine.provider.binding_destinations();
    assert_eq!(
        destinations["api_key"],
        ["https://tts.example.test:8443".to_owned()].into()
    );
    assert!(
        !crate::wire::diagnostic("Provider log: Bearer example-credential", 27).contains("example")
    );
    Ok(())
}

#[tokio::test]
async fn chapter_reuses_audio_for_identical_segments_in_the_same_job() -> Result<()> {
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = requests.clone();
    let (vendor, upstream) = serve(Router::new().route(
        "/audio/speech",
        post(move || {
            counter.fetch_add(1, Ordering::Relaxed);
            async { wave(16_000) }
        }),
    ))
    .await?;
    let dir = tempfile::tempdir()?;
    let studio = Studio::open(dir.path().into())?;
    studio.update_settings(|settings| settings.segmentation.short_chars = 5)?;
    let (app, server) = run_studio(studio).await?;
    let client = crate::wire::client()?;
    json_request(&client, &app, "POST", "/api/engines", json!({
        "config": {"name": "Fixture", "base_url": vendor, "model": "fixture", "voice": "reader"},
        "tokens": tts_tokens()
    })).await?;
    let book = json_request(
        &client,
        &app,
        "POST",
        "/api/books",
        json!({
            "title": "Sample", "text": "Repeated text.\n\nRepeated text.\n\nDifferent text."
        }),
    )
    .await?;
    let chapter = &book["chapters"][0];
    let job = json_request(
        &client,
        &app,
        "POST",
        &format!("/api/chapters/{}/generate", chapter["id"].as_str().unwrap()),
        json!({"revision": chapter["revision"]}),
    )
    .await?;
    let job = completed(&client, &app, job["id"].as_str().unwrap()).await?;
    assert_eq!(job["done"], 3, "{job}");
    assert_eq!(job["segments"][0]["audio"], job["segments"][1]["audio"]);
    assert_eq!(requests.load(Ordering::Relaxed), 2);
    upstream.abort();
    server.abort();
    Ok(())
}

#[tokio::test]
async fn chapter_export_falls_back_to_completed_audio_when_segmentation_exceeds_the_limit()
-> Result<()> {
    let (vendor, upstream) =
        serve(Router::new().route("/audio/speech", post(|| async { wave(16_000) }))).await?;
    let dir = tempfile::tempdir()?;
    let (app, server) = run_app(dir.path()).await?;
    let client = crate::wire::client()?;
    let engine = json_request(&client, &app, "POST", "/api/engines", json!({
        "config": {"name": "Fixture", "base_url": vendor, "model": "fixture", "voice": "reader", "speed": true},
        "tokens": tts_tokens()
    })).await?;
    let book = json_request(
        &client,
        &app,
        "POST",
        "/api/books",
        json!({
            "title": "Long chapter", "text": "甲".repeat(20_001)
        }),
    )
    .await?;
    let chapter = &book["chapters"][0];
    let path = format!("/api/chapters/{}", chapter["id"].as_str().unwrap());
    let job = json_request(
        &client,
        &app,
        "POST",
        &format!("{path}/generate"),
        json!({
            "revision": chapter["revision"]
        }),
    )
    .await?;
    let done = completed(&client, &app, job["id"].as_str().unwrap()).await?;
    assert_eq!(done["done"], done["total"]);
    json_request(&client, &app, "PATCH", "/api/settings", json!({
        "segmentation": {"max_enabled": true, "max_chars": 1, "merge_enabled": false, "short_chars": 5}
    })).await?;
    let view = json_request(&client, &app, "GET", &path, Value::Null).await?;
    let limit = view["plan_error"]
        .as_str()
        .context("expected a segmentation error")?;
    let export = format!("{path}/export");
    let artifact = json_request(
        &client,
        &app,
        "POST",
        &export,
        json!({"engine": engine["id"], "options": {"speed": 1}}),
    )
    .await?;
    assert!(
        artifact["duration_ms"]
            .as_u64()
            .is_some_and(|duration| duration > 0)
    );
    let unmatched = client
        .post(format!("{app}{export}"))
        .json(&json!({
            "engine": engine["id"], "options": {"speed": 1.25}
        }))
        .send()
        .await?;
    assert_eq!(unmatched.status(), StatusCode::BAD_REQUEST);
    assert_eq!(unmatched.json::<Value>().await?["error"], limit);
    upstream.abort();
    server.abort();
    Ok(())
}

#[tokio::test]
async fn duplicate_segments_wait_for_confirmation_when_a_result_is_unknown() -> Result<()> {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let (vendor, upstream) = serve(Router::new().route(
        "/audio/speech",
        post(move || {
            let call = counter.fetch_add(1, Ordering::Relaxed);
            async move {
                if call == 0 {
                    StatusCode::BAD_GATEWAY.into_response()
                } else {
                    wave(16_000).into_response()
                }
            }
        }),
    ))
    .await?;
    let dir = tempfile::tempdir()?;
    let studio = Studio::open(dir.path().into())?;
    studio.update_settings(|settings| settings.segmentation.short_chars = 5)?;
    let (app, server) = run_studio(studio).await?;
    let client = crate::wire::client()?;
    json_request(&client, &app, "POST", "/api/engines", json!({
        "config": {"name": "Fixture", "base_url": vendor, "model": "fixture", "voice": "reader"},
        "tokens": tts_tokens()
    })).await?;
    let book = json_request(
        &client,
        &app,
        "POST",
        "/api/books",
        json!({
            "title": "Sample", "text": "Repeated text.\n\nRepeated text.\n\n"
        }),
    )
    .await?;
    let chapter = &book["chapters"][0];
    let job = json_request(
        &client,
        &app,
        "POST",
        &format!("/api/chapters/{}/generate", chapter["id"].as_str().unwrap()),
        json!({"revision": chapter["revision"]}),
    )
    .await?;
    let id = job["id"].as_str().unwrap();
    let uncertain = completed(&client, &app, id).await?;
    assert_eq!(uncertain["segments"][0]["state"], "unknown");
    assert_eq!(uncertain["segments"][1]["state"], "blocked");
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    let retry = format!("/api/jobs/{id}/retry");
    let unchanged = json_request(&client, &app, "POST", &retry, json!({})).await?;
    assert_eq!(unchanged["active"], false);
    json_request(
        &client,
        &app,
        "POST",
        &retry,
        json!({"confirm_unknown": true}),
    )
    .await?;
    let done = completed(&client, &app, id).await?;
    assert_eq!(done["done"], 2, "{done}");
    assert_eq!(done["segments"][0]["audio"], done["segments"][1]["audio"]);
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    upstream.abort();
    server.abort();
    Ok(())
}

#[tokio::test]
async fn stopped_job_cannot_replay_another_jobs_unknown_segment() -> Result<()> {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let (vendor, upstream) = serve(Router::new().route(
        "/synthesize",
        post(move |headers: HeaderMap| {
            recorded
                .lock()
                .unwrap()
                .push(headers["x-request-id"].clone());
            async { ([(header::CONTENT_TYPE, "audio/wav")], wave(16_000)) }
        }),
    ))
    .await?;
    let root = tempfile::tempdir()?;
    let studio = Studio::open(root.path().into())?;
    let engine = engine(json!({
        "schema_version": 1, "name": "Fixture", "transport": "http",
        "request": {"method": "POST", "url": format!("{vendor}/synthesize"),
            "idempotency_header": "X-Request-Id"},
        "response": {"audio": {"decode": "raw"}}
    }))?;
    studio.save_engine(&engine, &Default::default())?;
    studio.update_settings(|settings| {
        settings.advanced = true;
        settings.default_engine = Some(engine.id);
    })?;
    let book = studio.import("Sample", "One paragraph.", Default::default())?;
    let chapter = &book.chapters[0];
    let enqueue = || -> Result<Uuid> {
        let job = jobs::enqueue(
            &studio,
            chapter.id,
            chapter.revision,
            None,
            None,
            false,
            None,
        )?;
        Ok(serde_json::from_value(
            serde_json::to_value(job)?["id"].clone(),
        )?)
    };
    let stopped = enqueue()?;
    jobs::stop(&studio, stopped)?;
    let original = enqueue()?;
    let original_attempt = Uuid::new_v4().to_string();
    studio.db.lock().unwrap().execute(
        "UPDATE segments SET state = 'unknown', attempt = ?1 WHERE job = ?2",
        [&original_attempt, &original.to_string()],
    )?;
    for confirmed in [false, true] {
        let error = jobs::retry(&studio, stopped, confirmed)
            .err()
            .context("retry accepted")?;
        assert!(error.to_string().contains("厂商结果未知"));
    }
    let paused = serde_json::to_value(jobs::load(&studio, stopped)?)?;
    assert_eq!(paused["stopped"], true);

    // Reopen a queue saved by an earlier version after accepting the conflicting retry.
    studio.db.lock().unwrap().execute(
        "UPDATE jobs SET stopped = 0 WHERE id = ?1",
        [stopped.to_string()],
    )?;
    drop(studio);
    let (app, server) = run_app(root.path()).await?;
    let client = crate::wire::client()?;
    let current = json_request(
        &client,
        &app,
        "GET",
        &format!("/api/chapters/{}/job", chapter.id),
        Value::Null,
    )
    .await?;
    assert_eq!(current["id"], original.to_string());
    assert_eq!(current["segments"][0]["state"], "unknown");
    let paused = json_request(
        &client,
        &app,
        "GET",
        &format!("/api/jobs/{stopped}"),
        Value::Null,
    )
    .await?;
    assert_eq!(paused["stopped"], true);
    assert!(calls.lock().unwrap().is_empty());

    json_request(
        &client,
        &app,
        "POST",
        &format!("/api/jobs/{original}/retry"),
        json!({"confirm_unknown": true}),
    )
    .await?;
    let done = completed(&client, &app, &original.to_string()).await?;
    assert_eq!(done["segments"][0]["state"], "done");
    assert_eq!(*calls.lock().unwrap(), [original_attempt.as_str()]);
    upstream.abort();
    server.abort();
    Ok(())
}

#[tokio::test]
async fn synchronous_download_retries_without_resubmitting_synthesis() -> Result<()> {
    let downloads = Arc::new(AtomicUsize::new(0));
    let submits = Arc::new(AtomicUsize::new(0));
    let always_limited = Arc::new(AtomicBool::new(false));
    let long_backoff = Arc::new(AtomicBool::new(false));
    let (files, file_task) = serve(Router::new().route(
        "/audio",
        get({
            let downloads = downloads.clone();
            let always_limited = always_limited.clone();
            let long_backoff = long_backoff.clone();
            move || {
                let count = downloads.fetch_add(1, Ordering::Relaxed);
                let limited = always_limited.load(Ordering::Relaxed);
                let delayed = long_backoff.load(Ordering::Relaxed);
                async move {
                    if delayed {
                        return (StatusCode::TOO_MANY_REQUESTS, [(header::RETRY_AFTER, "30")])
                            .into_response();
                    }
                    if count == 0 || limited {
                        return StatusCode::TOO_MANY_REQUESTS.into_response();
                    }
                    wave(16_000).into_response()
                }
            }
        }),
    ))
    .await?;
    let (api, vendor) = serve(Router::new().route(
        "/synthesize",
        post({
            let submits = submits.clone();
            move || {
                submits.fetch_add(1, Ordering::Relaxed);
                let url = format!("{files}/audio");
                async move { Json(json!({"audio_url": url})) }
            }
        }),
    ))
    .await?;
    let mut engine = engine(json!({
        "schema_version": 1, "name": "Audio link", "transport": "http",
        "request": {"method": "POST", "url": format!("{api}/synthesize")},
        "response": {"audio": {"decode": "url", "pointer": "/audio_url"}}
    }))?;
    let executor = Executor::configured(crate::wire::NetworkSettings {
        retry_enabled: true,
        max_retries: 1,
        retry_delay_seconds: 0.001,
        ..Default::default()
    })?;
    let request = RequestContext {
        text: "Synthesize once.",
        options: &Options::new(),
        tokens: &Default::default(),
        id: "preview-1",
        resume: None,
    };
    assert_eq!(
        executor.preview(&engine, request.clone()).await?,
        wave(16_000)
    );
    assert_eq!(submits.load(Ordering::Relaxed), 1);
    assert_eq!(downloads.load(Ordering::Relaxed), 2);

    always_limited.store(true, Ordering::Relaxed);
    let error = executor
        .preview(&engine, request.clone())
        .await
        .unwrap_err();
    assert!(
        error.is::<crate::wire::AudioRetrievalFailure>(),
        "{error:#}"
    );
    assert!(crate::wire::is_uncertain(&error));
    assert_eq!(submits.load(Ordering::Relaxed), 2);
    assert_eq!(downloads.load(Ordering::Relaxed), 4);

    long_backoff.store(true, Ordering::Relaxed);
    engine.provider.timeout_seconds = 5;
    engine.provider.request.idempotency_header = Some("X-Request-Id".into());
    let error = executor.preview(&engine, request).await.unwrap_err();
    assert!(
        error.is::<crate::wire::AudioRetrievalFailure>(),
        "{error:#}"
    );
    assert_eq!(submits.load(Ordering::Relaxed), 3);
    assert_eq!(downloads.load(Ordering::Relaxed), 5);
    vendor.abort();
    file_task.abort();
    Ok(())
}

#[tokio::test]
async fn accepted_async_submissions_require_confirmation_if_the_task_id_is_unusable() -> Result<()>
{
    let (api, vendor) = serve(Router::new().route(
        "/submit",
        post(|Json(body): Json<Value>| async move {
            let reply = match body["input"].as_str().unwrap() {
                "bad JSON" => return (StatusCode::ACCEPTED, "invalid JSON").into_response(),
                "missing ID" => json!({"accepted": true}),
                "invalid ID" => json!({"accepted": true, "id": " "}),
                "missing status" => json!({"id": "test-task"}),
                "rejected" => json!({"accepted": false, "message": "Input was rejected"}),
                _ => panic!("unexpected fixture input"),
            };
            (StatusCode::ACCEPTED, Json(reply)).into_response()
        }),
    ))
    .await?;
    let engine = engine(json!({
        "schema_version": 1, "name": "Provider task", "transport": "async",
        "request": {"method": "POST", "url": format!("{api}/submit"),
            "body": {"kind": "json", "value": {"input": {"$input": "segment_text"}}}},
        "submit": {"success": {"pointer": "/accepted", "equals": true},
            "error_message": {"pointer": "/message"}, "captures": {"task": {"pointer": "/id"}}},
        "poll": {"request": {"method": "GET", "url": format!("{api}/poll"), "path": [{"$capture": "task"}]},
            "task_id": "task", "done": {"pointer": "/finished", "equals": true}},
        "response": {"audio": {"decode": "base64", "pointer": "/audio"}}
    }))?;
    let executor = Executor::new()?;
    for (text, uncertain) in [
        ("bad JSON", true),
        ("missing ID", true),
        ("invalid ID", true),
        ("missing status", true),
        ("rejected", false),
    ] {
        let error = executor
            .synthesize(
                &engine,
                RequestContext {
                    text,
                    options: &Options::new(),
                    tokens: &Default::default(),
                    id: "fixture",
                    resume: None,
                },
                |_| panic!("no confirmed task ID"),
            )
            .await
            .unwrap_err();
        assert_eq!(
            crate::wire::is_uncertain(&error),
            uncertain,
            "{text}: {error:#}"
        );
        let network = crate::wire::NetworkSettings {
            retry_enabled: true,
            ..Default::default()
        };
        assert_eq!(network.retry_wait(0, &error, false), None);
        assert_eq!(network.retry_wait(0, &error, true).is_some(), uncertain);
    }
    vendor.abort();
    Ok(())
}

#[tokio::test]
async fn async_result_checkpoint_and_credential_free_zip_download() -> Result<()> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("001.wav", zip::write::SimpleFileOptions::default())?;
    zip.write_all(&wave(16_000))?;
    zip.start_file("summary.json", zip::write::SimpleFileOptions::default())?;
    zip.write_all(b"{}")?;
    let archive = zip.finish()?.into_inner();
    let (files, file_task) = serve(Router::new().route(
        "/output",
        get(move |request: Request| {
            let archive = archive.clone();
            async move {
                assert!(!request.headers().contains_key(header::AUTHORIZATION));
                ([(header::CONTENT_TYPE, "application/zip")], archive)
            }
        }),
    ))
    .await?;
    let (api, vendor) = serve(
        Router::new()
            .route(
                "/upload",
                post(|request: Request| async move {
                    assert!(
                        request.headers()[header::CONTENT_TYPE]
                            .to_str()
                            .unwrap()
                            .contains("multipart/form-data; boundary=")
                    );
                    let bytes = axum::body::to_bytes(request.into_body(), 100_000)
                        .await
                        .unwrap();
                    assert!(String::from_utf8_lossy(&bytes).contains("甲 & <乙>"));
                    Json(json!({"file": "source-1"}))
                }),
            )
            .route(
                "/submit",
                post(|Json(value): Json<Value>| async move {
                    assert_eq!(value["file"], "source-1");
                    Json(json!({"id": "1234"}))
                }),
            )
            .route(
                "/poll/{id}",
                get(|Path(id): Path<String>| async move {
                    assert_eq!(id, "1234");
                    Json(json!({"status": "finished", "file_id": 17}))
                }),
            )
            .route(
                "/file",
                get(move || {
                    let files = files.clone();
                    async move { Json(json!({"path": format!("{files}/output")})) }
                }),
            )
            .route(
                "/raw-file",
                get(|| async { ([(header::CONTENT_TYPE, "audio/wav")], wave(16_000)) }),
            ),
    )
    .await?;
    let engine = engine(json!({
        "schema_version":1, "name":"async", "transport":"async", "auth":{"kind":"bearer","credential_ref":"api_key"},
        "input_limit":{"unit":"utf8_bytes","max_exclusive":1000},
        "prepare":[{"request":{"method":"POST","url":format!("{api}/upload"),"body":{
            "kind":"multipart","files":[{"field":"file","filename":"chapter.txt","mime":"text/plain","value":{"$input":"segment_text"}}]}},
            "output":{"captures":{"input_file":{"pointer":"/file"}}}}],
        "request":{"method":"POST","url":format!("{api}/submit"),"body":{"kind":"json","value":{"file":{"$capture":"input_file"}}}},
        "submit":{"captures":{"task":{"pointer":"/id"}}},
        "poll":{"request":{"method":"GET","url":format!("{api}/poll"),"path":[{"$capture":"task"}]},
            "task_id":"task","done":{"pointer":"/status","equals":"finished"},"interval_seconds":1,
            "captures":{"file":{"pointer":"/file_id"}},
            "result_request":{"method":"GET","url":format!("{api}/file"),"query":{"id":{"$capture":"file"}}}},
        "response":{"audio":{"decode":"zip_url","pointer":"/path","archive_entry":"001.wav"}}
    }))?;
    let executor = Executor::new()?;
    let checkpoint = Mutex::new(None);
    let request = RequestContext {
        text: "甲 & <乙>",
        options: &Options::new(),
        tokens: &tts_tokens(),
        id: "charge-1",
        resume: None,
    };
    let result = executor
        .synthesize(&engine, request, |saved| {
            *checkpoint.lock().unwrap() = Some(saved);
            Ok(())
        })
        .await?;
    assert_eq!(result, wave(16_000));
    let saved = checkpoint
        .into_inner()
        .unwrap()
        .context("did not save the service task ID")?;
    let result = executor
        .synthesize(
            &engine,
            RequestContext {
                text: "甲 & <乙>",
                options: &Options::new(),
                tokens: &tts_tokens(),
                id: "charge-1",
                resume: Some(saved.clone()),
            },
            |_| panic!("already submitted"),
        )
        .await?;
    assert_eq!(result, wave(16_000));

    let mut raw = serde_json::to_value(&engine.provider)?;
    raw["response"]["audio"] = json!({"decode": "raw"});
    raw["poll"]["result_request"]["url"] = json!(format!("{api}/raw-file"));
    let mut missing_result = raw.clone();
    missing_result["poll"]["result_request"] = Value::Null;
    assert!(provider::parse(missing_result).is_err());
    let raw_engine = Engine {
        provider: provider::parse(raw)?,
        ..engine
    };
    let result = executor
        .synthesize(
            &raw_engine,
            RequestContext {
                text: "甲 & <乙>",
                options: &Options::new(),
                tokens: &tts_tokens(),
                id: "charge-1",
                resume: Some(saved),
            },
            |_| panic!("already submitted"),
        )
        .await?;
    assert_eq!(result, wave(16_000));
    vendor.abort();
    file_task.abort();
    Ok(())
}

#[tokio::test]
async fn websocket_control_binary_and_terminal_events() -> Result<()> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{accept_async, tungstenite::Message};
    let socket = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("ws://{}/speech", socket.local_addr()?);
    let vendor = tokio::spawn(async move {
        let (stream, _) = socket.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        assert!(
            ws.next()
                .await
                .unwrap()
                .unwrap()
                .to_text()
                .unwrap()
                .contains("start")
        );
        ws.send(Message::Text(r#"{"event":"ready"}"#.into()))
            .await
            .unwrap();
        assert!(
            ws.next()
                .await
                .unwrap()
                .unwrap()
                .to_text()
                .unwrap()
                .contains("中文")
        );
        ws.send(Message::Text(r#"{"event":"timestamp","at":0}"#.into()))
            .await
            .unwrap();
        ws.send(Message::Binary(wave(16_000).into())).await.unwrap();
        assert!(
            ws.next()
                .await
                .unwrap()
                .unwrap()
                .to_text()
                .unwrap()
                .contains("finish")
        );
        ws.send(Message::Text(r#"{"event":"complete"}"#.into()))
            .await
            .unwrap();
    });
    let engine = engine(json!({
        "schema_version":1,"name":"ws","transport":"websocket",
        "input_limit":{"unit":"character","max_exclusive":1000},"request":{"method":"GET","url":url},
        "session":{"start":[{"event":"start"}],"ready":{"pointer":"/event","equals":"ready"},
            "input":[{"text":{"$input":"segment_text"}}],"finish":[{"event":"finish"}],"binary_audio":true},
        "response":{"audio":{"decode":"raw","format":"wav"},"complete":{"pointer":"/event","equals":"complete"}}
    }))?;
    let executor = Executor::configured(crate::wire::NetworkSettings {
        request_interval_ms: 1_500,
        timeout_seconds: 1,
        ..Default::default()
    })?;
    // Queue the handshake longer than its execution timeout without consuming that timeout.
    executor.request_pacer.wait().await;
    let result = executor
        .synthesize(
            &engine,
            RequestContext {
                text: "中文",
                options: &Options::new(),
                tokens: &tts_tokens(),
                id: "session-id",
                resume: None,
            },
            |_| Ok(()),
        )
        .await?;
    assert_eq!(result, wave(16_000));
    vendor.await?;
    Ok(())
}

#[test]
fn utf8_and_sentence_splits_reconstruct_text() -> Result<()> {
    let input = "第一章\r\n“海风！”他说。\r\n\r\n一个很长很长很长很长而且没有标点的句子。";
    let spans = crate::books::segments(input, 24, Default::default(), |text| Ok(text.len() <= 24))?;
    assert!(spans.len() > 3);
    let rebuilt: String = spans.iter().map(|span| &input[span.clone()]).collect();
    assert_eq!(rebuilt, input);
    assert!(spans.iter().all(|span| span.len() <= 24));
    assert_eq!(audio::format(&wave(16_000))?, "wav");
    Ok(())
}

#[test]
fn segmentation_joins_short_runs_and_prefers_sentence_boundaries() -> Result<()> {
    use crate::books::{Segmentation, segments};
    let parts = |input: &'static str, settings, bytes: usize| -> Result<Vec<&'static str>> {
        Ok(
            segments(input, bytes, settings, |text| Ok(text.len() <= bytes))?
                .into_iter()
                .map(|span| &input[span])
                .collect(),
        )
    };
    let input = "甲乙丙\n\n一二三四\n\n东西\n\n刚好有五字\n\n又很短\n\n段落";
    let defaults = Segmentation::default();
    assert_eq!(parts(input, defaults, 1000)?, [input]);
    let short = Segmentation {
        short_chars: 5,
        ..defaults
    };
    assert_eq!(
        parts(input, short, 1000)?,
        [
            "甲乙丙\n\n一二三四\n\n东西\n\n",
            "刚好有五字\n\n",
            "又很短\n\n段落"
        ]
    );
    let input = "甲。乙丙，丁戊己庚辛";
    let split = Segmentation {
        max_chars: 6,
        merge_enabled: false,
        ..defaults
    };
    assert_eq!(parts(input, split, 100)?, ["甲。", "乙丙，", "丁戊己庚辛"]);
    let fallback = Segmentation {
        max_chars: 2,
        ..split
    };
    assert_eq!(parts("甲😀乙丙丁", fallback, 100)?, ["甲😀", "乙丙", "丁"]);
    let local_off = Segmentation {
        max_enabled: false,
        ..fallback
    };
    assert_eq!(parts("甲😀乙丙丁", local_off, 100)?, ["甲😀乙丙丁"]);
    assert_eq!(parts("甲😀乙丙丁", local_off, 7)?, ["甲😀", "乙丙", "丁"]);
    let short = "甲甲\n\n乙乙\n\n丙丙";
    let cap = Segmentation {
        max_chars: 8,
        ..defaults
    };
    assert_eq!(parts(short, cap, 100)?, ["甲甲\n\n乙乙\n\n", "丙丙"]);
    assert_eq!(
        parts(short, defaults, 10)?,
        ["甲甲\n\n", "乙乙\n\n", "丙丙"]
    );
    let ranges = crate::books::segments("甲乙丙丁戊己庚辛", 3, split, |_| Ok(true))?;
    assert_eq!(ranges, [0..18, 18..24]);
    Ok(())
}

#[tokio::test]
async fn advanced_provider_uses_network_concurrency_after_upgrade() -> Result<()> {
    let root = tempfile::tempdir()?;
    let in_flight = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let (url, vendor) = serve(Router::new().route(
        "/speech",
        post({
            let (in_flight, gate) = (in_flight.clone(), gate.clone());
            move |Json(_): Json<Value>| {
                let (in_flight, gate) = (in_flight.clone(), gate.clone());
                async move {
                    in_flight.fetch_add(1, Ordering::SeqCst);
                    gate.acquire().await.unwrap().forget();
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                    ([(header::CONTENT_TYPE, "audio/wav")], wave(16_000))
                }
            }
        }),
    ))
    .await?;
    let new_engine = |name, cap| {
        let mut definition = json!({
            "schema_version":1, "name":name, "transport":"http",
            "request":{"method":"POST", "url":format!("{url}/speech"),
                "body":{"kind":"json", "value":{"input":{"$input":"segment_text"}}}},
            "response":{"audio":{"decode":"raw"}}
        });
        if let Some(cap) = cap {
            definition["concurrency"] = json!(cap);
        }
        engine(definition)
    };
    let legacy = new_engine("Legacy provider", Some(1))?;
    let capped = new_engine("Provider with explicit limit", Some(2))?;
    let inherited = new_engine("Provider with no limit", None)?;
    assert!(
        !serde_json::to_value(&inherited.provider)?
            .as_object()
            .unwrap()
            .contains_key("concurrency")
    );
    assert!(new_engine("Zero limit", Some(0)).is_err());
    assert!(new_engine("Explicit limit of 10", Some(10)).is_ok());

    let enqueue = |studio: &Studio, engine: &Engine| -> Result<Value> {
        let manuscript = (0..11)
            .map(|index| format!("独立的合成片段 {index}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        let book = studio.import("并发验收", &manuscript, Default::default())?;
        let chapter = &book.chapters[0];
        let voice = crate::books::Voice {
            engine: Some(engine.id),
            options: Options::new(),
        };
        Ok(serde_json::to_value(jobs::enqueue(
            studio,
            chapter.id,
            chapter.revision,
            Some(&voice),
            None,
            false,
            None,
        )?)?)
    };
    let studio = Studio::open(root.path().to_owned())?;
    studio.update_settings(|settings| {
        settings.advanced = true;
        settings.segmentation.short_chars = 5;
        settings.network.request_interval_ms = 0;
    })?;
    for engine in [&legacy, &capped] {
        studio.save_engine(engine, &Default::default())?;
    }
    let draft = crate::store::Draft {
        id: legacy.id,
        revision: Uuid::new_v4(),
        provider: legacy.provider.clone(),
        materials: Default::default(),
        tested: Some(legacy.clone()),
        preview: None,
    };
    studio.save_draft(&draft, None, None)?;
    let legacy_job = enqueue(&studio, &legacy)?;
    let capped_job = enqueue(&studio, &capped)?;
    let capped_job_id = capped_job["id"].as_str().unwrap().parse()?;
    jobs::stop(&studio, capped_job_id)?;
    studio
        .db
        .lock()
        .unwrap()
        .pragma_update(None, "user_version", 3)?;
    drop(studio);

    let studio = Studio::open(root.path().to_owned())?;
    let migrated = studio.engine(legacy.id)?.unwrap();
    assert_eq!(migrated.version, legacy.version);
    assert_eq!(migrated.provider.concurrency, None);
    assert_eq!(
        studio.engine(capped.id)?.unwrap().provider.concurrency,
        Some(2)
    );
    let migrated_draft = studio.draft(legacy.id)?.unwrap();
    assert_eq!(migrated_draft.provider.concurrency, None);
    assert_eq!(
        migrated_draft.tested.as_ref().unwrap().provider.concurrency,
        None
    );
    assert_ne!(migrated_draft.revision, draft.revision);
    assert!(
        studio
            .save_draft(&draft, Some(draft.revision), None)
            .is_err()
    );
    studio.save_draft(&migrated_draft, Some(migrated_draft.revision), None)?;
    // The test installs voice engines directly, without a text profile to restore advanced mode.
    studio.update_settings(|settings| settings.advanced = true)?;
    let (app, server) = run_studio(studio.clone()).await?;
    let client = crate::wire::client()?;
    let verify_limit = async |job: Value, limit| -> Result<()> {
        assert_eq!(job["total"], 11);
        tokio::time::timeout(Duration::from_secs(3), async {
            while in_flight.load(Ordering::SeqCst) < limit {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .with_context(|| {
            format!(
                "Expected {limit} simultaneous requests, saw {}",
                in_flight.load(Ordering::SeqCst)
            )
        })?;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(in_flight.load(Ordering::SeqCst), limit);
        gate.add_permits(11);
        assert_eq!(
            completed(&client, &app, job["id"].as_str().unwrap()).await?["done"],
            11
        );
        Ok(())
    };
    verify_limit(legacy_job, 10).await?;
    jobs::retry(&studio, capped_job_id, false)?;
    verify_limit(capped_job, 2).await?;
    studio.save_engine(&inherited, &Default::default())?;
    verify_limit(enqueue(&studio, &inherited)?, 10).await?;
    server.abort();
    vendor.abort();
    Ok(())
}

#[tokio::test]
async fn synthesis_queue_wait_does_not_consume_workflow_timeout() -> Result<()> {
    let arrivals = Arc::new(Mutex::new(Vec::<Instant>::new()));
    let (vendor, fixture) = serve(Router::new().route(
        "/speech",
        post({
            let arrivals = arrivals.clone();
            move || {
                arrivals.lock().unwrap().push(Instant::now());
                async { wave(16_000) }
            }
        }),
    ))
    .await?;
    let engine = engine(json!({
        "schema_version": 1, "name": "Queued synthesis", "transport": "http",
        "timeout_seconds": 5,
        "request": {"method": "POST", "url": format!("{vendor}/speech")},
        "response": {"audio": {"decode": "raw"}}
    }))?;
    let executor = Executor::configured(crate::wire::NetworkSettings {
        request_interval_ms: 3_000,
        ..Default::default()
    })?;
    let options = Options::new();
    let tokens = Default::default();
    let started = Instant::now();
    let requests = (0..3).map(|_| {
        executor.synthesize(
            &engine,
            RequestContext {
                text: "Queued synthesis.",
                options: &options,
                tokens: &tokens,
                id: "queued-synthesis",
                resume: None,
            },
            |_| Ok(()),
        )
    });
    let results = tokio::time::timeout(
        Duration::from_secs(12),
        futures_util::future::try_join_all(requests),
    )
    .await??;
    assert!(results.iter().all(|bytes| *bytes == wave(16_000)));
    let times = arrivals.lock().unwrap();
    assert_eq!(times.len(), 3);
    assert!(times[2] - started >= Duration::from_secs(6));
    fixture.abort();
    Ok(())
}

#[tokio::test]
async fn authentication_and_preparation_pacing_preserve_workflow_timeout() -> Result<()> {
    let requests = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let (vendor, fixture) = serve(
        Router::new()
            .route(
                "/token",
                post({
                    let requests = requests.clone();
                    move || {
                        requests.lock().unwrap().push("token");
                        async {
                            Json(
                                json!({"access_token": "fixture-access-token", "expires_in": 3600}),
                            )
                        }
                    }
                }),
            )
            .route(
                "/prepare",
                get({
                    let requests = requests.clone();
                    move |headers: HeaderMap| {
                        assert_eq!(
                            headers[header::AUTHORIZATION],
                            "Bearer fixture-access-token"
                        );
                        requests.lock().unwrap().push("prepare");
                        async { Json(json!({})) }
                    }
                }),
            )
            .route(
                "/speech",
                post({
                    let requests = requests.clone();
                    move |headers: HeaderMap| {
                        assert_eq!(
                            headers[header::AUTHORIZATION],
                            "Bearer fixture-access-token"
                        );
                        requests.lock().unwrap().push("speech");
                        async { wave(16_000) }
                    }
                }),
            ),
    )
    .await?;
    let engine = engine(json!({
        "schema_version": 1, "name": "Prepared synthesis", "transport": "http",
        "timeout_seconds": 5,
        "auth": {"kind": "o_auth_client", "token_url": format!("{vendor}/token"),
            "client_id": "fixture", "credential_ref": "api_key"},
        "prepare": [{"request": {"method": "GET", "url": format!("{vendor}/prepare")}, "output": {}}],
        "request": {"method": "POST", "url": format!("{vendor}/speech")},
        "response": {"audio": {"decode": "raw"}}
    }))?;
    let executor = Executor::configured(crate::wire::NetworkSettings {
        request_interval_ms: 3_000,
        ..Default::default()
    })?;
    let result = tokio::time::timeout(
        Duration::from_secs(12),
        executor.synthesize(
            &engine,
            RequestContext {
                text: "Prepared synthesis.",
                options: &Options::new(),
                tokens: &tts_tokens(),
                id: "prepared-synthesis",
                resume: None,
            },
            |_| Ok(()),
        ),
    )
    .await??;
    assert_eq!(result, wave(16_000));
    assert_eq!(*requests.lock().unwrap(), ["token", "prepare", "speech"]);
    fixture.abort();
    Ok(())
}

#[tokio::test]
async fn global_request_interval_spaces_starts_and_updates_waiting_requests() -> Result<()> {
    let root = tempfile::tempdir()?;
    // Old network settings acquire the new default without losing saved preferences.
    std::fs::write(
        root.path().join("settings.json"),
        br#"{"network":{"http2":false}}"#,
    )?;
    let studio = Studio::open(root.path().into())?;
    assert_eq!(studio.settings().network.request_interval_ms, 300);
    assert!(!studio.settings().network.http2);
    let arrivals = Arc::new(Mutex::new(Vec::<Instant>::new()));
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let (vendor, fixture) = serve(Router::new().route(
        "/request",
        get({
            let (arrivals, gate) = (arrivals.clone(), gate.clone());
            move || {
                let (arrivals, gate) = (arrivals.clone(), gate.clone());
                async move {
                    arrivals.lock().unwrap().push(Instant::now());
                    gate.acquire().await.unwrap().forget();
                    "ok"
                }
            }
        }),
    ))
    .await?;
    let send = |executor: Executor| {
        let url = format!("{vendor}/request");
        tokio::spawn(async move { executor.send(executor.client.get(url), false).await })
    };
    let old = studio.executor();
    let mut requests = (0..3).map(|_| send(studio.executor())).collect::<Vec<_>>();
    let wait_for = async |count| {
        tokio::time::timeout(Duration::from_secs(3), async {
            while arrivals.lock().unwrap().len() < count {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
    };
    wait_for(3).await?;
    // All three reached the vendor before any completed, but their starts were paced.
    let times = arrivals.lock().unwrap().clone();
    for pair in times.windows(2) {
        assert!(pair[1] - pair[0] >= Duration::from_millis(280), "{times:?}");
    }

    studio.update_settings(|settings| settings.network.request_interval_ms = 60_000)?;
    requests.push(send(old.clone()));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(arrivals.lock().unwrap().len(), 3);
    studio.update_settings(|settings| {
        settings.network.http2 = true;
        settings.network.request_interval_ms = 0;
    })?;
    requests.push(send(studio.executor()));
    // Changing clients must preserve the shared gate and wake old waiters immediately.
    tokio::time::timeout(Duration::from_millis(500), wait_for(5)).await??;
    gate.add_permits(5);
    for request in requests {
        assert!(request.await??.status().is_success());
    }
    let saved: Value = serde_json::from_slice(&std::fs::read(root.path().join("settings.json"))?)?;
    assert_eq!(saved["network"]["request_interval_ms"], 0);
    fixture.abort();
    Ok(())
}

#[tokio::test]
async fn network_settings_control_dispatch_retry_and_timeout() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("settings.json"), br#"{"theme":"light"}"#)?;
    let in_flight = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let retry_times = Arc::new(Mutex::new(Vec::<Instant>::new()));
    let (vendor, fixture) = serve(Router::new().route(
        "/audio/speech",
        post({
            let (in_flight, gate, retry_times) =
                (in_flight.clone(), gate.clone(), retry_times.clone());
            move |Json(input): Json<Value>| {
                let (in_flight, gate, retry_times) =
                    (in_flight.clone(), gate.clone(), retry_times.clone());
                async move {
                    let text = input["input"].as_str().unwrap_or_default();
                    if text.starts_with("限流") {
                        retry_times.lock().unwrap().push(Instant::now());
                        return StatusCode::TOO_MANY_REQUESTS.into_response();
                    }
                    if text == "长时间等待" {
                        tokio::time::sleep(Duration::from_millis(1_500)).await;
                    } else {
                        in_flight.fetch_add(1, Ordering::SeqCst);
                        gate.acquire().await.unwrap().forget();
                        in_flight.fetch_sub(1, Ordering::SeqCst);
                    }
                    ([(header::CONTENT_TYPE, "audio/wav")], wave(16_000)).into_response()
                }
            }
        }),
    ))
    .await?;
    let (app, server) = run_app(root.path()).await?;
    let client = crate::wire::client()?;
    let mut prefs =
        json_request(&client, &app, "GET", "/api/settings", Value::Null).await?["preferences"]
            .clone();
    assert_eq!(
        prefs["segmentation"],
        json!({"max_enabled":true,"max_chars":1000,"merge_enabled":true,"short_chars":100})
    );
    assert_eq!(
        prefs["network"],
        json!({"concurrency_enabled":true,"concurrency":10,"request_interval_ms":300,"http2":true,"ssl_verify":true,
        "timeout_enabled":true,"timeout_seconds":120,"retry_enabled":false,"max_retries":3,"retry_delay_seconds":0.5})
    );
    json_request(&client, &app, "POST", "/api/engines", json!({
        "config":{"name":"网络测试","base_url":vendor,"model":"voice","voice":"reader"}, "tokens":tts_tokens()
    })).await?;
    prefs = json_request(&client, &app, "GET", "/api/settings", Value::Null).await?["preferences"]
        .clone();
    prefs["segmentation"]["merge_enabled"] = json!(false);
    prefs["network"]["request_interval_ms"] = json!(0);
    json_request(&client, &app, "PUT", "/api/settings", prefs.clone()).await?;
    let generate = async |text: String| {
        let book = json_request(
            &client,
            &app,
            "POST",
            "/api/books",
            json!({"title":"网络测试", "text":text}),
        )
        .await?;
        let chapter = &book["chapters"][0];
        let id = chapter["id"].as_str().unwrap();
        json_request(
            &client,
            &app,
            "POST",
            &format!("/api/chapters/{id}/generate"),
            json!({"revision":chapter["revision"]}),
        )
        .await
    };
    let wait_for = async |count| {
        tokio::time::timeout(Duration::from_secs(3), async {
            while in_flight.load(Ordering::SeqCst) < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
    };
    let input = (0..11)
        .map(|n| format!("默认并发片段 {n}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let job = generate(input).await?;
    assert_eq!(job["total"], 11);
    wait_for(10).await?;
    assert_eq!(in_flight.load(Ordering::SeqCst), 10);
    let mut narrower = prefs.clone();
    narrower["segmentation"]["max_chars"] = json!(4);
    json_request(&client, &app, "PUT", "/api/settings", narrower).await?;
    gate.add_permits(11);
    assert_eq!(
        completed(&client, &app, job["id"].as_str().unwrap()).await?["done"],
        11
    );

    prefs["network"]["concurrency_enabled"] = json!(false);
    prefs["network"]["timeout_seconds"] = json!(1);
    json_request(&client, &app, "PUT", "/api/settings", prefs.clone()).await?;
    let job = generate("关闭并发片段甲\n\n关闭并发片段乙".into()).await?;
    wait_for(1).await?;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(in_flight.load(Ordering::SeqCst), 1);
    gate.add_permits(2);
    assert_eq!(
        completed(&client, &app, job["id"].as_str().unwrap()).await?["done"],
        2
    );
    let job = generate("长时间等待".into()).await?;
    assert_eq!(
        completed(&client, &app, job["id"].as_str().unwrap()).await?["segments"][0]["state"],
        "unknown"
    );

    let job = generate("限流测试（关闭）".into()).await?;
    assert_eq!(
        completed(&client, &app, job["id"].as_str().unwrap()).await?["segments"][0]["state"],
        "failed"
    );
    assert_eq!(retry_times.lock().unwrap().len(), 1);
    retry_times.lock().unwrap().clear();
    prefs["network"]["retry_enabled"] = json!(true);
    prefs["network"]["max_retries"] = json!(2);
    json_request(&client, &app, "PUT", "/api/settings", prefs.clone()).await?;
    let job = generate("限流测试（开启）".into()).await?;
    assert_eq!(
        completed(&client, &app, job["id"].as_str().unwrap()).await?["segments"][0]["state"],
        "failed"
    );
    let times = retry_times.lock().unwrap().clone();
    assert_eq!(times.len(), 3);
    assert!(times[1] - times[0] >= Duration::from_millis(450));
    assert!(times[2] - times[1] >= Duration::from_millis(950));
    let saved: Value = serde_json::from_slice(&std::fs::read(root.path().join("settings.json"))?)?;
    assert_eq!(saved["network"], prefs["network"]);

    prefs["network"]["retry_delay_seconds"] = json!(90);
    json_request(&client, &app, "PUT", "/api/settings", prefs).await?;
    let job = generate("限流后修改正文".into()).await?;
    let job_path = format!("/api/jobs/{}", job["id"].as_str().unwrap());
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let progress = json_request(&client, &app, "GET", &job_path, Value::Null).await?;
            let segment = &progress["segments"][0];
            if segment["state"] == "queued" && !segment["error"].is_null() {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await??;
    let chapter_path = format!("/api/chapters/{}", job["chapter"].as_str().unwrap());
    let chapter = json_request(
        &client,
        &app,
        "PUT",
        &chapter_path,
        json!({
            "revision": job["revision"], "text": "改过的这一章。"
        }),
    )
    .await?;
    let reloaded = json_request(&client, &app, "GET", &chapter_path, Value::Null).await?;
    assert_eq!(reloaded["chapter"]["revision"], chapter["revision"]);
    assert_eq!(reloaded["job"]["id"], job["id"]);
    assert_eq!(reloaded["job"]["active"], true);
    let stopped = json_request(
        &client,
        &app,
        "POST",
        &format!("{job_path}/stop"),
        json!({}),
    )
    .await?;
    assert_eq!(stopped["active"], false);
    assert_eq!(
        json_request(&client, &app, "GET", &chapter_path, Value::Null).await?["job"],
        Value::Null
    );
    fixture.abort();
    server.abort();
    Ok(())
}

#[tokio::test]
async fn all_text_presets_build_requests_and_extract_visible_json() -> Result<()> {
    use crate::text_api::{self, Protocol};
    let (vendor, server) = serve(Router::new().route("/{*path}", post(|uri: axum::http::Uri, headers: HeaderMap, Json(body): Json<Value>| async move {
        let id = headers["x-fixture-preset"].to_str().unwrap();
        let preset = text_api::PRESETS.iter().find(|preset| preset.id == id).unwrap();
        let path = preset.path.replace("{model}", "m1").replace("{project}", "p1").replace("{location}", "us-central1");
        assert_eq!(uri.path(), format!("/gateway{path}"));
        if preset.auth == "bearer" { assert_eq!(headers[header::AUTHORIZATION], "Bearer text-fixture"); }
        else { assert_eq!(headers[preset.auth], "text-fixture"); }
        let json_text = r#"{"ready":true}"#;
        match preset.protocol {
            Protocol::Chat | Protocol::MiniMax => {
                assert_eq!(body["model"], "m1");
                assert_eq!(body["messages"][0]["content"], "system text");
                let content = if preset.protocol == Protocol::MiniMax {
                    format!("<think>hidden</think>{json_text}")
                } else { json_text.to_owned() };
                Json(json!({"choices":[{"message":{"reasoning_content":"hidden","content":content},"finish_reason":"stop"}]})).into_response()
            }
            Protocol::Responses => {
                assert_eq!(body["model"], "m1");
                assert_eq!(body["instructions"], "system text");
                Json(json!({"status":"completed","output":[{"type":"reasoning","content":[]},
                    {"type":"message","content":[{"type":"output_text","text":json_text}]}]})).into_response()
            }
            Protocol::Messages => {
                assert_eq!(headers["anthropic-version"], "2023-06-01");
                assert_eq!(body["system"], "system text");
                Json(json!({"stop_reason":"end_turn","content":[{"type":"thinking","thinking":"hidden"},
                    {"type":"text","text":json_text}]})).into_response()
            }
            Protocol::Gemini => {
                assert!(body["model"].is_null());
                assert_eq!(body["systemInstruction"]["parts"][0]["text"], "system text");
                Json(json!({"candidates":[{"finishReason":"STOP","content":{"parts":[{"thought":true,"text":"hidden"},{"text":json_text}]}}]})).into_response()
            }
            Protocol::DashText | Protocol::DashMultimodal => {
                assert_eq!(headers["x-dashscope-sse"], "enable");
                assert_eq!(body["parameters"]["incremental_output"], true);
                match preset.protocol {
                    Protocol::DashText => assert_eq!(body["input"]["messages"][1]["content"], "user text"),
                    _ => assert_eq!(body["input"]["messages"][1]["content"][0]["text"], "user text"),
                }
                let (left, right) = json_text.split_at(5);
                let event = |text: &str, finish: Value| json!({"output":{"choices":[{
                    "message":{"content": if preset.protocol == Protocol::DashText { json!(text) }
                        else {json!([{"text":text}])}},"finish_reason":finish}]}}).to_string();
                ([(header::CONTENT_TYPE,"Text/Event-Stream; charset=utf-8")],
                    format!("data: {}\n\ndata: {}\n\n", event(left, Value::Null), event(right, json!("stop")))).into_response()
            }
        }
    }))).await?;
    assert_eq!(text_api::PRESETS.len(), 25);
    for preset in text_api::PRESETS {
        let settings: text_api::Settings = serde_json::from_value(json!({
            "name":preset.label,"preset":preset.id,"base_url":format!("{vendor}/gateway"),
            "model":"m1","project":"p1","location":"us-central1","headers":{"X-Fixture-Preset":preset.id}
        }))?;
        let secrets = std::collections::BTreeMap::from([("api_key".into(), "text-fixture".into())]);
        let client = Executor::new()?;
        let returned = settings
            .call(&client, &secrets, "system text", "user text")
            .await
            .with_context(|| format!("preset {}", preset.id))?;
        assert_eq!(returned, r#"{"ready":true}"#, "{}", preset.id);
    }
    let gemini: text_api::Settings = serde_json::from_value(json!({
        "name": "Stream",
        "preset": "gemini",
        "model": "m1",
        "endpoint": "https://example.test/prefix/models/m1:streamGenerateContent?version=1"
    }))?;
    assert_eq!(
        gemini.url()?.as_str(),
        "https://example.test/prefix/models/m1:streamGenerateContent?version=1&alt=sse"
    );
    server.abort();
    Ok(())
}

#[test]
fn retry_reuses_uncertain_attempt_ids() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let studio = Studio::open(dir.path().into())?;
    let config = provider::OpenAi {
        name: "Fixture".into(),
        base_url: "https://voice.example.test/v1".into(),
        model: "model".into(),
        voice: "voice".into(),
        instructions: false,
        response_format: false,
        speed: false,
    };
    let engine = Engine {
        id: Uuid::new_v4(),
        version: Uuid::new_v4(),
        provider: config.provider()?,
        credentials: Default::default(),
        openai: Some(config),
    };
    studio.save_engine(&engine, &Default::default())?;
    studio.update_settings(|settings| {
        settings.default_engine = Some(engine.id);
        settings.segmentation.short_chars = 5;
    })?;
    let book = studio.import(
        "Sample",
        "First paragraph.\n\nSecond paragraph.",
        Default::default(),
    )?;
    let chapter = &book.chapters[0];
    let job = serde_json::to_value(jobs::enqueue(
        &studio,
        chapter.id,
        chapter.revision,
        None,
        None,
        false,
        None,
    )?)?;
    let id: Uuid = job["id"].as_str().unwrap().parse()?;
    {
        let db = studio.db.lock().unwrap();
        for (index, state) in ["unknown", "failed"].into_iter().enumerate() {
            db.execute(
                "UPDATE segments SET state = ?1, attempt = ?2 WHERE job = ?3 AND idx = ?4",
                (state, Uuid::nil().to_string(), id.to_string(), index),
            )?;
        }
    }
    jobs::retry(&studio, id, true)?;
    let db = studio.db.lock().unwrap();
    let mut statement =
        db.prepare("SELECT state, attempt FROM segments WHERE job = ?1 ORDER BY idx")?;
    let attempts: Vec<(String, String)> = statement
        .query_map([id.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    assert_eq!(attempts[0], ("queued".into(), Uuid::nil().to_string()));
    assert_eq!(attempts[1].0, "queued");
    assert_ne!(attempts[1].1.parse::<Uuid>()?, Uuid::nil());
    Ok(())
}

#[tokio::test]
async fn restart_recovers_published_audio_and_keeps_unknown_charge_pending() -> Result<()> {
    use crate::provider::OpenAi;
    let data = tempfile::tempdir()?;
    let studio = Studio::open(data.path().into())?;
    let config = OpenAi {
        name: "恢复测试".into(),
        base_url: "https://voice.example.org/v1".into(),
        model: "model".into(),
        voice: "voice".into(),
        instructions: false,
        response_format: false,
        speed: false,
    };
    let engine = Engine {
        id: Uuid::new_v4(),
        version: Uuid::new_v4(),
        provider: config.provider()?,
        credentials: Default::default(),
        openai: Some(config),
    };
    studio.save_engine(&engine, &Default::default())?;
    studio.update_settings(|settings| {
        settings.default_engine = Some(engine.id);
        settings.segmentation.short_chars = 5;
    })?;
    let book = studio.import(
        "恢复任务",
        "第一章 暮色\n\n书页响了。\n\n闹钟响了。",
        Default::default(),
    )?;
    let chapter = &book.chapters[0];
    let job = serde_json::to_value(jobs::enqueue(
        &studio,
        chapter.id,
        chapter.revision,
        None,
        None,
        false,
        None,
    )?)?;
    let id: Uuid = job["id"].as_str().unwrap().parse()?;
    let (segment, attempt): (String, String) = {
        let db = studio.db.lock().unwrap();
        db.execute(
            "UPDATE segments SET state = 'running' WHERE job = ?1 AND idx < 2",
            [id.to_string()],
        )?;
        db.execute(
            "UPDATE jobs SET stopped = 1 WHERE id = ?1",
            [id.to_string()],
        )?;
        db.query_row(
            "SELECT segment, attempt FROM segments WHERE job = ?1 AND idx = 0",
            [id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?
    };
    // The published file exists, but the job transaction has not recorded it.
    audio::save(
        data.path(),
        &format!("books/{}/audio/{segment}/{attempt}", book.id),
        attempt.parse()?,
        wave(24_000),
    )
    .await?;
    drop(studio);
    let reopened = Studio::open(data.path().into())?;
    jobs::start(reopened.clone()).await?;
    let job = serde_json::to_value(jobs::load(&reopened, id)?)?;
    assert_eq!(job["segments"][0]["state"], "done");
    assert_eq!(job["segments"][1]["state"], "unknown");
    assert_eq!(job["segments"][2]["state"], "queued");
    assert_eq!(job["active"], false);
    assert_eq!(
        reopened.text(chapter.revision)?,
        "第一章 暮色\n\n书页响了。\n\n闹钟响了。"
    );
    Ok(())
}

#[test]
fn token_storage_migrates_version_one_and_persists_across_restarts() -> Result<()> {
    use crate::credentials::CredentialRef;

    let root = tempfile::tempdir()?;
    let db = rusqlite::Connection::open(root.path().join("studio.sqlite3"))?;
    db.execute_batch(include_str!("schema.sql"))?;
    let id = Uuid::new_v4();
    let legacy = json!({
        "id":id,
        "settings":{"name":"既有文本 API","preset":"openai-compatible","base_url":"http://127.0.0.1:7777/v1","model":"test"},
        "credentials":{"api_key":{"source":"env","name":"TEXT_TOKEN"}}
    });
    db.execute(
        "INSERT INTO text_profiles (id, doc) VALUES (?1, ?2)",
        [id.to_string(), legacy.to_string()],
    )?;
    drop(db);
    std::fs::write(
        root.path().join("settings.json"),
        json!({"advanced":true, "text_profile":id}).to_string(),
    )?;

    let studio = Studio::open(root.path().into())?;
    assert!(!studio.settings().advanced);
    let mut profile = studio.text_profile(id)?.context("旧连接未保留")?;
    assert!(Studio::open(root.path().into()).is_err());
    let previous = profile.clone();
    assert!(matches!(
        profile.credentials["api_key"],
        CredentialRef::Legacy
    ));
    let aliases = profile.settings.credentials()?;
    let binding = studio.bind_tokens(
        &profile.credentials,
        crate::credentials::Tokens::from([("api_key".into(), TEXT_TOKEN.into())]),
        &aliases,
    )?;
    profile.credentials = binding.refs.clone();
    profile.verified = true;
    studio.save_text_profile(&profile, &binding, Some(&previous))?;
    studio.reconcile_text_selection(Some(id))?;
    drop(studio);

    let restarted = Studio::open(root.path().into())?;
    assert_eq!(restarted.settings().text_profile, Some(id));
    let restored = restarted.text_profile(id)?.context("连接未保留")?;
    assert_eq!(
        restarted.tokens(&restored.credentials, &aliases)?["api_key"],
        TEXT_TOKEN
    );
    assert!(!serde_json::to_string(&restored)?.contains(TEXT_TOKEN));
    Ok(())
}
