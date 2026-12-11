use crate::{
    audio::{self, Audio},
    books::{self, BookCleanupFailed, ChapterInput, ChapterTitles, Voice},
    credentials::{Binding, Tokens},
    jobs,
    provider::{self, Engine, OpenAi, Options, RequestContext},
    store::{App, Draft, Settings},
    text_api::{self, Materials, Outcome, Profile},
    wire,
};
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Request, State, connect_info::Connected},
    http::{HeaderValue, StatusCode, header, uri::Authority},
    middleware::{self, Next},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{delete, get, post, put},
    serve::IncomingStream,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    convert::Infallible,
    net::{IpAddr, SocketAddr},
};
use tempfile::TempPath;
use tokio::net::TcpListener;
use tower::ServiceExt;
use tower_http::services::ServeFile;
use uuid::Uuid;

macro_rules! ensure {
    ($condition:expr, $message:literal) => {
        if !$condition {
            return Err(anyhow::anyhow!($message).into());
        }
    };
}

const SAMPLE: &str = "海风吹过旧书的扉页，一段故事就此开始。";

#[derive(Clone, Copy, Default, Deserialize)]
enum InterfaceLanguage {
    #[default]
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "fr")]
    French,
    #[serde(rename = "de")]
    German,
    #[serde(rename = "it")]
    Italian,
    #[serde(rename = "ja")]
    Japanese,
}

impl InterfaceLanguage {
    fn name(self) -> &'static str {
        match self {
            Self::Chinese => "Simplified Chinese",
            Self::English => "English",
            Self::French => "French",
            Self::German => "German",
            Self::Italian => "Italian",
            Self::Japanese => "Japanese",
        }
    }

    fn chapter_titles(self) -> ChapterTitles {
        let (preface, body) = match self {
            Self::Chinese => return ChapterTitles::default(),
            Self::English => ("Preface", "Main text"),
            Self::French => ("Préface", "Texte principal"),
            Self::German => ("Vorwort", "Haupttext"),
            Self::Italian => ("Prefazione", "Testo principale"),
            Self::Japanese => ("まえがき", "本文"),
        };
        ChapterTitles { preface, body }
    }
}

struct Failure(anyhow::Error);

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Self(error)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let detail = wire::redact(&format!("{:#}", self.0));
        (StatusCode::BAD_REQUEST, Json(json!({"error": detail}))).into_response()
    }
}

type Api<T> = std::result::Result<T, Failure>;

#[derive(Clone, Copy)]
struct LocalAddress(Option<SocketAddr>);

impl Connected<IncomingStream<'_, TcpListener>> for LocalAddress {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Self {
        Self(stream.io().local_addr().ok())
    }
}

pub async fn serve(listener: TcpListener, studio: App) -> std::io::Result<()> {
    axum::serve(
        listener,
        router(studio).into_make_service_with_connect_info::<LocalAddress>(),
    )
    .await
}

fn router(studio: App) -> Router {
    // JSON escaping can expand each manuscript byte to six bytes, plus request metadata.
    let manuscript_limit = DefaultBodyLimit::max(books::MAX_TEXT_BYTES * 6 + 1024 * 1024);
    Router::new()
        .route(
            "/",
            get(|| async {
                static_file(
                    "text/html; charset=utf-8",
                    include_bytes!("../web/index.html"),
                )
            }),
        )
        .route(
            "/style.css",
            get(|| async {
                static_file(
                    "text/css; charset=utf-8",
                    include_bytes!("../web/style.css"),
                )
            }),
        )
        .route(
            "/app.js",
            get(|| async {
                static_file(
                    "text/javascript; charset=utf-8",
                    include_bytes!("../web/app.js"),
                )
            }),
        )
        .route(
            "/i18n.js",
            get(|| async {
                static_file(
                    "text/javascript; charset=utf-8",
                    include_bytes!("../web/i18n.js"),
                )
            }),
        )
        .route(
            "/favicon.svg",
            get(|| async { static_file("image/svg+xml", include_bytes!("../web/favicon.svg")) }),
        )
        .route(
            "/book-covers.svg",
            get(|| async {
                static_file("image/svg+xml", include_bytes!("../web/book-covers.svg"))
            }),
        )
        .route(
            "/api/settings",
            get(settings).put(save_settings).patch(patch_settings),
        )
        .route(
            "/api/books",
            get(library).post(import).layer(manuscript_limit),
        )
        .route("/api/books/{id}", get(book).delete(delete_book))
        .route("/api/books/{id}/source", get(source))
        .route("/api/books/{id}/generate", post(generate_book))
        .route("/api/books/{id}/export", post(export_book))
        .route("/api/books/{id}/exports/{archive}", get(download_book))
        .route(
            "/api/books/{id}/chapters",
            put(structure).layer(manuscript_limit),
        )
        .route("/api/books/{id}/voice", put(book_voice))
        .route(
            "/api/chapters/{id}",
            get(chapter).put(edit).layer(manuscript_limit),
        )
        .route("/api/chapters/{id}/view", post(chapter_voice_view))
        .route("/api/chapters/{id}/job", get(chapter_job))
        .route("/api/chapters/{id}/voice", put(chapter_voice))
        .route("/api/chapters/{id}/generate", post(generate_chapter))
        .route("/api/chapters/{id}/export", post(export))
        .route("/api/jobs/{id}", get(job))
        .route("/api/jobs/{id}/stop", post(stop))
        .route("/api/jobs/{id}/retry", post(retry))
        .route("/api/events", get(events))
        .route("/api/audio/{id}", get(audio_file))
        .route("/api/audio/{id}/download", get(download))
        .route("/api/engines", get(engines).post(save_openai))
        .route("/api/engines/{id}", delete(delete_engine))
        .route("/api/engines/{id}/preview", post(preview_engine))
        .route("/api/engines/{id}/draft", post(draft_for_engine))
        .route("/api/engines/{id}/provider", get(provider_definition))
        .route(
            "/api/provider/capabilities",
            get(|| async { Json(provider::capabilities()) }),
        )
        .route("/api/drafts", get(drafts).post(save_draft))
        .route("/api/drafts/{id}", delete(delete_draft))
        .route("/api/drafts/{id}/preview", post(preview_draft))
        .route("/api/drafts/{id}/enable", post(enable_draft))
        .route(
            "/api/text/presets",
            get(|| async { Json(text_api::PRESETS) }),
        )
        .route("/api/text/profiles", get(text_profiles).post(save_text))
        .route("/api/text/profiles/{id}", delete(delete_text))
        .route("/api/text/endpoint", post(text_endpoint))
        .route("/api/text/test", post(test_text))
        .route("/api/text/generate", post(generate_draft))
        .layer(DefaultBodyLimit::max(40 * 1024 * 1024))
        .layer(middleware::from_fn(check_origin))
        .with_state(studio)
}

fn static_file(mime: &'static str, bytes: &'static [u8]) -> Response {
    ([(header::CONTENT_TYPE, mime)], bytes).into_response()
}

fn host_matches(authority: &Authority, destination: SocketAddr) -> bool {
    let host = authority.host();
    let port = if authority.as_str() == host {
        Some(80)
    } else {
        authority.port_u16()
    };
    if port != Some(destination.port()) || authority.as_str().contains('@') {
        return false;
    }

    let ip = destination.ip().to_canonical();
    if host.eq_ignore_ascii_case("localhost") {
        return ip.is_loopback();
    }
    host.trim_matches(['[', ']'])
        .parse::<IpAddr>()
        .is_ok_and(|host_ip| host_ip.to_canonical() == ip)
}

#[cfg(test)]
mod tests {
    use super::host_matches;

    #[test]
    fn accepts_the_destination_of_each_connection() {
        for (host, destination, expected) in [
            ("192.0.2.17:5555", "192.0.2.17:5555", true),
            ("192.0.2.18:5555", "192.0.2.17:5555", false),
            ("example.com:5555", "192.0.2.17:5555", false),
            ("192.0.2.17:5556", "192.0.2.17:5555", false),
            ("[2001:db8::17]", "[2001:db8::17]:80", true),
            ("127.0.0.1:5555", "[::ffff:127.0.0.1]:5555", true),
            ("localhost:5555", "[::1]:5555", true),
            ("localhost:5555", "192.0.2.17:5555", false),
        ] {
            assert_eq!(
                host_matches(&host.parse().unwrap(), destination.parse().unwrap()),
                expected,
                "{host} → {destination}"
            );
        }
    }
}

async fn check_origin(
    ConnectInfo(LocalAddress(destination)): ConnectInfo<LocalAddress>,
    request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let Some(destination) = destination else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Some(authority) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(|host| host.parse::<Authority>().ok())
        .filter(|authority| host_matches(authority, destination))
    else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let origin_host = if destination.port() == 80 {
        authority.host()
    } else {
        authority.as_str()
    };
    let same_origin = headers.get(header::ORIGIN).is_none_or(|origin| {
        origin
            .as_bytes()
            .eq_ignore_ascii_case(format!("http://{origin_host}").as_bytes())
    });
    let browser_context = headers
        .get("sec-fetch-site")
        .is_none_or(|site| matches!(site.to_str(), Ok("same-origin" | "none")));
    if !same_origin || (request.uri().path().starts_with("/api/") && !browser_context) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut result = next.run(request).await;
    let headers = result.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert("content-security-policy", HeaderValue::from_static(
        "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; media-src 'self'; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"
    ));
    result
}

async fn settings(State(studio): State<App>) -> Json<Value> {
    Json(json!({"preferences": studio.settings(), "data_dir": studio.root}))
}

async fn save_settings(
    State(studio): State<App>,
    Json(config): Json<Settings>,
) -> Api<Json<Settings>> {
    let _update = studio.configuration_update.lock().unwrap();
    apply_settings(&studio, config)
}

async fn patch_settings(
    State(studio): State<App>,
    Json(patch): Json<Map<String, Value>>,
) -> Api<Json<Settings>> {
    let _update = studio.configuration_update.lock().unwrap();
    let mut merged =
        serde_json::to_value(studio.settings()).context("Could not encode settings")?;
    merged
        .as_object_mut()
        .context("Application settings must be an object")?
        .extend(patch);
    apply_settings(
        &studio,
        serde_json::from_value(merged).context("Could not parse settings")?,
    )
}

fn apply_settings(studio: &App, mut config: Settings) -> Api<Json<Settings>> {
    if let Some(engine) = config.default_engine {
        let engine = studio.engine(engine)?.context("默认语音引擎不存在")?;
        if !config.advanced && engine.openai.is_none() {
            config.default_engine = studio
                .engines()?
                .into_iter()
                .find(|engine| engine.openai.is_some())
                .map(|engine| engine.id);
        }
    }
    if let Some(profile) = config.text_profile {
        ensure!(
            studio.text_profile(profile)?.is_some(),
            "文本 API 连接不存在"
        );
    }
    if config.advanced {
        config.text_profile = Some(
            studio
                .usable_text_profile(config.text_profile)?
                .context("请先配置并测试可用的文本 API")?,
        );
    }
    Ok(Json(studio.update_settings(|settings| *settings = config)?))
}

async fn library(State(studio): State<App>) -> Api<Json<Vec<crate::books::LibraryBook>>> {
    Ok(Json(studio.library()?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    title: String,
    text: String,
    #[serde(default)]
    language: InterfaceLanguage,
}

async fn import(
    State(studio): State<App>,
    Json(input): Json<Import>,
) -> Api<Json<crate::books::Book>> {
    Ok(Json(studio.import(
        &input.title,
        &input.text,
        input.language.chapter_titles(),
    )?))
}

async fn book(State(studio): State<App>, Path(id): Path<Uuid>) -> Api<Json<crate::books::Book>> {
    Ok(Json(studio.book(id)?))
}

async fn delete_book(State(studio): State<App>, Path(id): Path<Uuid>) -> Api<Response> {
    match studio.delete_book(id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(error) if error.is::<BookCleanupFailed>() => {
            let detail = wire::redact(&format!("{error:#}"));
            Ok((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": detail, "code": "book_cleanup_failed"})),
            )
                .into_response())
        }
        Err(error) => Err(error.into()),
    }
}

async fn source(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    request: Request,
) -> Api<Response> {
    let book = studio.book(id)?;
    let response = ServeFile::new(studio.root.join(format!("books/{id}/source.txt")))
        .oneshot(request)
        .await;
    let mut response = response.expect("ServeFile is infallible").into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    disposition(&mut response, &format!("{}.txt", book.title))?;
    Ok(response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Structure {
    structure_version: String,
    chapters: Vec<ChapterInput>,
}

async fn structure(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    Json(input): Json<Structure>,
) -> Api<Json<crate::books::Book>> {
    Ok(Json(studio.structure(
        id,
        &input.structure_version,
        input.chapters,
    )?))
}

async fn chapter(State(studio): State<App>, Path(id): Path<Uuid>) -> Api<Json<jobs::ChapterView>> {
    Ok(Json(jobs::chapter_view(&studio, id, None)?))
}

async fn chapter_voice_view(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    Json(voice): Json<Voice>,
) -> Api<Json<jobs::ChapterView>> {
    Ok(Json(jobs::chapter_view(&studio, id, Some(&voice))?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    revision: Uuid,
    text: String,
}

async fn edit(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    Json(input): Json<Edit>,
) -> Api<Json<crate::books::Chapter>> {
    Ok(Json(studio.edit(id, input.revision, &input.text)?))
}

fn check_voice(studio: &App, voice: Option<&Voice>) -> Result<()> {
    if let Some(voice) = voice {
        let id = voice.engine.context("请指定要保存的语音引擎")?;
        let engine = studio.engine(id)?.context("语音引擎不存在")?;
        ensure!(
            studio.settings().advanced || engine.openai.is_some(),
            "请先开启高级模式"
        );
        engine.provider.options(&voice.options)?;
    }
    Ok(())
}

async fn book_voice(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    Json(voice): Json<Option<Voice>>,
) -> Api<StatusCode> {
    let _update = studio.configuration_update.lock().unwrap();
    check_voice(&studio, voice.as_ref())?;
    studio.set_voice(id, false, voice.as_ref())?;
    Ok(StatusCode::NO_CONTENT)
}

async fn chapter_voice(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    Json(voice): Json<Option<Voice>>,
) -> Api<StatusCode> {
    let _update = studio.configuration_update.lock().unwrap();
    check_voice(&studio, voice.as_ref())?;
    studio.set_voice(id, true, voice.as_ref())?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Generate {
    revision: Uuid,
    voice: Option<Voice>,
    index: Option<usize>,
    range: Option<[usize; 2]>,
    #[serde(default)]
    force: bool,
}

async fn generate_chapter(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    Json(input): Json<Generate>,
) -> Api<Json<jobs::Job>> {
    Ok(Json(jobs::enqueue(
        &studio,
        id,
        input.revision,
        input.voice.as_ref(),
        input.index,
        input.force,
        input.range,
    )?))
}

async fn generate_book(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
) -> Api<Json<jobs::BatchResult>> {
    let result = tokio::task::spawn_blocking(move || jobs::enqueue_book(&studio, id))
        .await
        .context("Could not submit the book synthesis jobs")??;
    Ok(Json(result))
}

async fn export(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    Json(voice): Json<Option<Voice>>,
) -> Api<Json<Audio>> {
    // Let the writer hold the export lock until it finishes, even if the client disconnects.
    let audio = tokio::spawn(async move { jobs::export(&studio, id, voice.as_ref()).await })
        .await
        .context("Could not complete the chapter export")??;
    Ok(Json(audio))
}

async fn export_book(State(studio): State<App>, Path(id): Path<Uuid>) -> Api<Json<jobs::Archive>> {
    let archive = tokio::spawn(async move { jobs::export_book(&studio, id).await })
        .await
        .context("Could not complete the book export")??;
    Ok(Json(archive))
}

async fn download_book(
    State(studio): State<App>,
    Path((book, archive)): Path<(Uuid, Uuid)>,
    request: Request,
) -> Api<Response> {
    let title = studio.book(book)?.title;
    let path = studio.root.join(audio::bundle_path(book, archive));
    let response = ServeFile::new(path).oneshot(request).await;
    let mut response = response.expect("ServeFile is infallible").into_response();
    if response.status().is_success() {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/zip"),
        );
        disposition(&mut response, &audio::bundle_filename(&title))?;
    }
    Ok(response)
}

async fn job(State(studio): State<App>, Path(id): Path<Uuid>) -> Api<Json<jobs::Job>> {
    Ok(Json(jobs::load(&studio, id)?))
}

async fn chapter_job(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
) -> Api<Json<Option<jobs::Job>>> {
    Ok(Json(jobs::chapter_job(&studio, &studio.chapter(id)?)?))
}

async fn stop(State(studio): State<App>, Path(id): Path<Uuid>) -> Api<Json<jobs::Job>> {
    Ok(Json(jobs::stop(&studio, id)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Retry {
    #[serde(default)]
    confirm_unknown: bool,
}

async fn retry(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    Json(input): Json<Retry>,
) -> Api<Json<jobs::Job>> {
    Ok(Json(jobs::retry(&studio, id, input.confirm_unknown)?))
}

async fn events(State(studio): State<App>) -> impl IntoResponse {
    let mut signal = studio.signal.subscribe();
    let updates = async_stream::stream! {
        loop {
            let version = *signal.borrow_and_update();
            yield Ok::<_, Infallible>(Event::default().event("jobs").id(version.to_string()).data(version.to_string()));
            if signal.changed().await.is_err() { break; }
        }
    };
    Sse::new(updates).keep_alive(KeepAlive::default())
}

async fn audio_file(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    request: Request,
) -> Api<Response> {
    serve_audio(&studio, id, request, false).await
}

async fn download(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    request: Request,
) -> Api<Response> {
    serve_audio(&studio, id, request, true).await
}

async fn serve_audio(studio: &App, id: Uuid, request: Request, attachment: bool) -> Api<Response> {
    let file = studio.artifact(id)?.context("音频不存在")?;
    let path = studio.root.join(file.path);
    let response = ServeFile::new(&path).oneshot(request).await;
    let mut response = response.expect("ServeFile is infallible").into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(audio::mime(&path)),
    );
    if attachment {
        disposition(
            &mut response,
            path.file_name()
                .and_then(|item| item.to_str())
                .unwrap_or("audio.mp3"),
        )?;
    }
    Ok(response)
}

fn disposition(response: &mut Response<Body>, filename: &str) -> Result<()> {
    let name = percent_encoding::utf8_percent_encode(filename, percent_encoding::NON_ALPHANUMERIC);
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename*=UTF-8''{name}"))?,
    );
    Ok(())
}

async fn engines(State(studio): State<App>) -> Api<Json<Vec<Engine>>> {
    let advanced = studio.settings().advanced;
    Ok(Json(
        studio
            .engines()?
            .into_iter()
            .filter(|engine| advanced || engine.openai.is_some())
            .collect(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenAiInput {
    id: Option<Uuid>,
    config: OpenAi,
    #[serde(default)]
    tokens: Tokens,
    #[serde(default)]
    make_default: bool,
}

async fn save_openai(
    State(studio): State<App>,
    Json(input): Json<OpenAiInput>,
) -> Api<Json<Engine>> {
    let provider = input.config.provider()?;
    let _update = studio.configuration_update.lock().unwrap();
    let stored = input
        .id
        .map(|id| {
            studio
                .engine(id)?
                .context("语音引擎已删除，请重新打开设置页")
        })
        .transpose()?;
    if let Some(stored) = &stored {
        ensure!(stored.openai.is_some(), "高级 Provider 请在草稿页编辑");
    }
    let existing = stored
        .as_ref()
        .filter(|engine| provider.binding_destinations() == engine.provider.binding_destinations())
        .map(|engine| engine.credentials.clone())
        .unwrap_or_default();
    let binding = studio.bind_tokens(&existing, input.tokens, &provider.required_credentials())?;
    let mut engine = Engine {
        id: input.id.unwrap_or_else(Uuid::new_v4),
        version: Uuid::new_v4(),
        provider,
        credentials: binding.refs.clone(),
        openai: Some(input.config),
    };
    if let Some(stored) = stored
        && crate::store::encode(&stored.provider)? == crate::store::encode(&engine.provider)?
        && stored.credentials == engine.credentials
    {
        engine.version = stored.version;
    }
    studio.save_engine(&engine, &binding)?;
    if input.make_default || studio.settings().default_engine.is_none() {
        studio.update_settings(|settings| settings.default_engine = Some(engine.id))?;
    }
    Ok(Json(engine))
}

async fn delete_engine(State(studio): State<App>, Path(id): Path<Uuid>) -> Api<Json<Settings>> {
    let _update = studio.configuration_update.lock().unwrap();
    Ok(Json(studio.delete_engine(id)?))
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Preview {
    text: String,
    options: Options,
}

impl Default for Preview {
    fn default() -> Self {
        Self {
            text: SAMPLE.into(),
            options: Options::new(),
        }
    }
}

async fn preview(
    studio: &App,
    engine: &Engine,
    tokens: &Tokens,
    input: Preview,
) -> Result<(Audio, TempPath)> {
    let id = Uuid::new_v4();
    let key = id.to_string();
    let result = studio
        .executor()
        .preview(
            engine,
            RequestContext {
                text: &input.text,
                options: &input.options,
                tokens,
                id: &key,
                resume: None,
            },
        )
        .await?;
    audio::save_preview(
        &studio.root,
        &format!("previews/{}/{id}", engine.id),
        id,
        result,
    )
    .await
}

async fn preview_engine(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    Json(input): Json<Preview>,
) -> Api<Json<Audio>> {
    let engine = studio.engine(id)?.context("语音引擎不存在")?;
    ensure!(
        studio.settings().advanced || engine.openai.is_some(),
        "请先开启高级模式"
    );
    let tokens = studio.tokens(&engine.credentials, &engine.provider.required_credentials())?;
    let (audio, mut file) = preview(&studio, &engine, &tokens, input).await?;
    studio.save_artifact(&audio)?;
    file.disable_cleanup(true);
    Ok(Json(audio))
}

async fn provider_definition(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
) -> Api<Json<provider::Provider>> {
    let engine = studio.engine(id)?.context("语音引擎不存在")?;
    ensure!(
        studio.settings().advanced || engine.openai.is_some(),
        "请先开启高级模式"
    );
    Ok(Json(engine.provider))
}

fn advanced(studio: &App) -> Result<()> {
    ensure!(
        studio.settings().advanced,
        "请先在高级语音引擎页开启高级模式"
    );
    Ok(())
}

async fn drafts(State(studio): State<App>) -> Api<Json<Vec<Draft>>> {
    advanced(&studio)?;
    Ok(Json(studio.drafts()?))
}

async fn draft_for_engine(State(studio): State<App>, Path(id): Path<Uuid>) -> Api<Json<Draft>> {
    let _update = studio.configuration_update.lock().unwrap();
    advanced(&studio)?;
    let engine = studio.engine(id)?.context("语音引擎不存在")?;
    ensure!(engine.openai.is_none(), "请在语音引擎页编辑内置兼容引擎");
    if let Some(draft) = studio.draft(id)? {
        return Ok(Json(draft));
    }
    let draft = Draft {
        id,
        revision: Uuid::new_v4(),
        provider: engine.provider,
        materials: Materials::default(),
        tested: None,
        preview: None,
    };
    studio.save_draft(&draft, None, None)?;
    Ok(Json(draft))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftInput {
    id: Option<Uuid>,
    revision: Option<Uuid>,
    provider: Value,
    materials: Option<Materials>,
}

async fn save_draft(State(studio): State<App>, Json(input): Json<DraftInput>) -> Api<Json<Draft>> {
    advanced(&studio)?;
    let raw = input.provider;
    let definition = provider::parse(raw)?;
    let existing = input.id.map(|id| studio.draft(id)).transpose()?.flatten();
    ensure!(input.id.is_none() || existing.is_some(), "草稿不存在");
    ensure!(
        input.id.is_none() || input.revision.is_some(),
        "草稿已修改，请重新加载"
    );
    let materials = match input.materials {
        Some(materials)
            if !materials.documentation.trim().is_empty()
                || !materials.requirements.trim().is_empty() =>
        {
            materials.sanitized()?
        }
        Some(_) => Materials::default(),
        None => existing
            .as_ref()
            .map(|draft| draft.materials.clone())
            .unwrap_or_default(),
    };
    let draft = Draft {
        id: input.id.unwrap_or_else(Uuid::new_v4),
        revision: Uuid::new_v4(),
        provider: definition,
        materials,
        tested: None,
        preview: None,
    };
    studio.save_draft(&draft, input.revision, None)?;
    Ok(Json(draft))
}

async fn delete_draft(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    Json(revision): Json<Uuid>,
) -> Api<StatusCode> {
    let _update = studio.configuration_update.lock().unwrap();
    advanced(&studio)?;
    studio.delete_draft(id, revision)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftPreview {
    revision: Uuid,
    #[serde(default)]
    tokens: Tokens,
    #[serde(default)]
    preview: Preview,
}

async fn preview_draft(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    Json(input): Json<DraftPreview>,
) -> Api<Json<Draft>> {
    advanced(&studio)?;
    let mut draft = studio.draft(id)?.context("草稿不存在")?;
    ensure!(draft.revision == input.revision, "草稿已修改，请重新加载");
    let provider = draft
        .provider
        .with_subdomain_defaults(&input.preview.options)?;
    let old = match &draft.tested {
        Some(engine) => Some(engine.clone()),
        None => studio.engine(id)?,
    };
    let old = old
        .filter(|engine| provider.binding_destinations() == engine.provider.binding_destinations())
        .map(|engine| engine.credentials)
        .unwrap_or_default();
    let binding = studio.bind_tokens(&old, input.tokens, &draft.provider.required_credentials())?;
    let engine = Engine {
        id,
        version: Uuid::new_v4(),
        provider,
        credentials: binding.refs.clone(),
        openai: None,
    };
    let (audio, mut file) = preview(&studio, &engine, &binding.tokens, input.preview).await?;
    draft.revision = Uuid::new_v4();
    draft.tested = Some(engine);
    draft.preview = Some(audio);
    studio.save_draft(&draft, Some(input.revision), Some(&binding))?;
    file.disable_cleanup(true);
    Ok(Json(draft))
}

async fn enable_draft(
    State(studio): State<App>,
    Path(id): Path<Uuid>,
    Json(revision): Json<Uuid>,
) -> Api<Json<Engine>> {
    let _update = studio.configuration_update.lock().unwrap();
    advanced(&studio)?;
    let draft = studio.draft(id)?.context("草稿不存在")?;
    ensure!(draft.revision == revision, "草稿已修改，请重新试听");
    Ok(Json(studio.enable_draft(&draft)?))
}

async fn text_profiles(State(studio): State<App>) -> Api<Json<Vec<Profile>>> {
    Ok(Json(studio.text_profiles()?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextInput {
    id: Option<Uuid>,
    settings: text_api::Settings,
    #[serde(default)]
    tokens: Tokens,
}

fn bind_text(
    studio: &App,
    id: Option<Uuid>,
    settings: &text_api::Settings,
    tokens: Tokens,
) -> Result<(Option<Profile>, Binding)> {
    let previous = id
        .map(|id| {
            studio
                .text_profile(id)?
                .context("文本 API 连接已删除，请重新打开配置页")
        })
        .transpose()?;
    let destination = settings.url()?.origin();
    let existing = previous
        .as_ref()
        .filter(|profile| {
            profile
                .settings
                .url()
                .is_ok_and(|url| url.origin() == destination)
        })
        .map(|profile| profile.credentials.clone())
        .unwrap_or_default();
    let binding = studio.bind_tokens(&existing, tokens, &settings.credentials()?)?;
    Ok((previous, binding))
}

#[derive(Serialize)]
struct SavedText {
    #[serde(flatten)]
    profile: Profile,
    connection_error: Option<String>,
}

fn text_check_key(
    settings: &text_api::Settings,
    tokens: &Tokens,
    network: wire::NetworkSettings,
) -> Result<String> {
    Ok(audio::hash(&serde_json::to_vec(&(
        settings, tokens, network,
    ))?))
}

async fn save_text(
    State(studio): State<App>,
    Json(input): Json<TextInput>,
) -> Api<Json<SavedText>> {
    input.settings.validate()?;
    let (previous, binding) = bind_text(&studio, input.id, &input.settings, input.tokens)?;
    let executor = studio.executor();
    let key = text_check_key(&input.settings, &binding.tokens, executor.network)?;
    let already_checked = studio
        .text_check
        .lock()
        .unwrap()
        .take_if(|checked| checked == &key)
        .is_some();
    let connection_error = if already_checked {
        None
    } else {
        input
            .settings
            .test(&executor, &binding.tokens)
            .await
            .err()
            .map(|error| wire::redact(&format!("{error:#}")))
    };
    let profile = Profile {
        id: input.id.unwrap_or_else(Uuid::new_v4),
        settings: input.settings,
        credentials: binding.refs.clone(),
        verified: connection_error.is_none(),
    };
    let _update = studio.configuration_update.lock().unwrap();
    studio.save_text_profile(&profile, &binding, previous.as_ref())?;
    let preferred = if profile.verified {
        Some(profile.id)
    } else {
        studio.settings().text_profile
    };
    studio.reconcile_text_selection(preferred)?;
    Ok(Json(SavedText {
        profile,
        connection_error,
    }))
}

async fn test_text(State(studio): State<App>, Json(input): Json<TextInput>) -> Api<Json<Value>> {
    let (previous, binding) = bind_text(&studio, input.id, &input.settings, input.tokens)?;
    let executor = studio.executor();
    let key = text_check_key(&input.settings, &binding.tokens, executor.network)?;
    {
        let mut last = studio.text_check.lock().unwrap();
        if last.as_ref() == Some(&key) {
            *last = None;
        }
    }
    let result = input.settings.test(&executor, &binding.tokens).await;
    let _update = studio.configuration_update.lock().unwrap();
    if let Some(profile) = previous
        .filter(|profile| profile.settings == input.settings && profile.credentials == binding.refs)
        && studio.update_text_verification(&profile, result.is_ok())?
    {
        studio.reconcile_text_selection(studio.settings().text_profile)?;
    }
    result?;
    *studio.text_check.lock().unwrap() = Some(key);
    Ok(Json(
        json!({"ok": true, "endpoint": input.settings.url()?.as_str()}),
    ))
}

async fn delete_text(State(studio): State<App>, Path(id): Path<Uuid>) -> Api<Json<Settings>> {
    let _update = studio.configuration_update.lock().unwrap();
    studio.delete_text_profile(id)?;
    *studio.text_check.lock().unwrap() = None;
    Ok(Json(studio.reconcile_text_selection(
        studio.settings().text_profile,
    )?))
}

async fn text_endpoint(Json(settings): Json<text_api::Settings>) -> Api<Json<Value>> {
    Ok(Json(
        json!({"url": settings.url()?.as_str(), "credentials": settings.credentials()?}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GenerateDraft {
    documentation: String,
    requirements: String,
    #[serde(default)]
    language: InterfaceLanguage,
}

async fn generate_draft(
    State(studio): State<App>,
    Json(input): Json<GenerateDraft>,
) -> Api<Json<Value>> {
    advanced(&studio)?;
    let id = studio
        .settings()
        .text_profile
        .context("请先配置并选用文本 API")?;
    let profile = studio
        .text_profile(id)?
        .filter(|profile| profile.verified)
        .context("请选用测试通过的文本 API")?;
    let tokens = studio.tokens(&profile.credentials, &profile.settings.credentials()?)?;
    let materials = Materials {
        documentation: input.documentation,
        requirements: input.requirements,
    }
    .sanitized()?;
    let outcome = text_api::generate(
        &profile.settings,
        &studio.executor(),
        &tokens,
        &materials,
        input.language.name(),
    )
    .await?;
    match outcome {
        Outcome::Ready { provider: raw } => {
            let provider = provider::parse(raw)?;
            let draft = Draft {
                id: Uuid::new_v4(),
                revision: Uuid::new_v4(),
                provider,
                materials,
                tested: None,
                preview: None,
            };
            studio.save_draft(&draft, None, None)?;
            Ok(Json(json!({"status": "ready", "draft": draft})))
        }
        other => Ok(Json(
            serde_json::to_value(other).context("无法输出生成器状态")?,
        )),
    }
}
