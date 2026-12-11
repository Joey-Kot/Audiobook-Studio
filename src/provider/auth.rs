use super::{
    execute::{Executor, Prepared, Synthesis},
    schema::Auth,
};
use crate::{audio, credentials, wire};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue};
use serde_json::{Value, json};
use sha2::Sha256;
use std::time::{Duration, Instant};
use time::{OffsetDateTime, macros::format_description};
use url::Url;

pub struct CachedToken {
    value: String,
    until: Instant,
}

impl Executor {
    pub(super) async fn authorize(
        &self,
        request: &mut Prepared,
        auth: &Auth,
        synthesis: &Synthesis<'_>,
    ) -> Result<()> {
        let resolve = |alias: &str| credentials::value(synthesis.tokens, alias);
        match auth {
            Auth::None => (),
            Auth::Bearer { credential_ref } => request.secret_header(
                AUTHORIZATION,
                &format!("Bearer {}", resolve(credential_ref)?),
            )?,
            Auth::Header {
                name,
                credential_ref,
            } => request.secret_header(HeaderName::try_from(name)?, resolve(credential_ref)?)?,
            Auth::Query {
                name,
                credential_ref,
            } => request.query_secret(name, resolve(credential_ref)?)?,
            Auth::Form {
                name,
                credential_ref,
            } => request.form_secret(name, resolve(credential_ref)?)?,
            Auth::Basic {
                username,
                credential_ref,
            } => {
                let encoded = STANDARD.encode(format!("{username}:{}", resolve(credential_ref)?));
                request.secret_header(AUTHORIZATION, &format!("Basic {encoded}"))?;
            }
            Auth::OAuthClient {
                token_url,
                client_id,
                credential_ref,
                scope,
            } => {
                let secret = resolve(credential_ref)?;
                let endpoint = wire::validate_url(token_url, false)?;
                let cache_key = audio::hash(&serde_json::to_vec(&(
                    endpoint.as_str(),
                    client_id,
                    &secret,
                    scope,
                ))?);
                let mut form = vec![
                    ("grant_type", "client_credentials"),
                    ("client_id", client_id),
                    ("client_secret", secret),
                ];
                if let Some(scope) = scope {
                    form.push(("scope", scope));
                }
                let token = self
                    .token(synthesis, cache_key, self.client.post(endpoint).form(&form))
                    .await?;
                request.secret_header(AUTHORIZATION, &format!("Bearer {token}"))?;
            }
            Auth::GoogleServiceAccount {
                credential_ref,
                scope,
            } => {
                let secret = resolve(credential_ref)?;
                let account: Value =
                    serde_json::from_str(secret).context("Google 服务账号凭据需要 JSON")?;
                let email = account["client_email"]
                    .as_str()
                    .context("服务账号缺少 client_email")?;
                let private_key = account["private_key"]
                    .as_str()
                    .context("服务账号缺少 private_key")?;
                let url = "https://oauth2.googleapis.com/token";
                let scope = scope
                    .as_deref()
                    .unwrap_or("https://www.googleapis.com/auth/cloud-platform");
                let cache_key = audio::hash(&serde_json::to_vec(&(email, private_key, scope))?);
                let key = jsonwebtoken::EncodingKey::from_rsa_pem(private_key.as_bytes())
                    .context("服务账号私钥无效")?;
                let now = OffsetDateTime::now_utc().unix_timestamp();
                let assertion = jsonwebtoken::encode(
                    &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256),
                    &json!({"iss": email, "scope": scope, "aud": url, "iat": now, "exp": now + 3600}),
                    &key,
                )?;
                let form = [
                    ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                    ("assertion", &assertion),
                ];
                let token = self
                    .token(synthesis, cache_key, self.client.post(url).form(&form))
                    .await?;
                request.secret_header(AUTHORIZATION, &format!("Bearer {token}"))?;
            }
            Auth::SigV4 {
                region,
                service,
                access_key_ref,
                credential_ref,
                token_ref,
            } => {
                let id = resolve(access_key_ref)?;
                let secret = resolve(credential_ref)?;
                if let Some(alias) = token_ref {
                    request.secret_header(
                        HeaderName::from_static("x-amz-security-token"),
                        resolve(alias)?,
                    )?;
                }
                sig_v4(
                    request,
                    region,
                    service,
                    id,
                    secret,
                    OffsetDateTime::now_utc(),
                )?;
            }
            Auth::Tc3 {
                service,
                secret_id_ref,
                credential_ref,
                token_ref,
            } => {
                let id = resolve(secret_id_ref)?;
                let secret = resolve(credential_ref)?;
                if let Some(alias) = token_ref {
                    request
                        .secret_header(HeaderName::from_static("x-tc-token"), resolve(alias)?)?;
                }
                tc3(request, service, id, secret, OffsetDateTime::now_utc())?;
            }
            Auth::Xfyun {
                api_key_ref,
                credential_ref,
            } => {
                xfyun(
                    request,
                    resolve(api_key_ref)?,
                    resolve(credential_ref)?,
                    std::time::SystemTime::now(),
                )?;
            }
        }
        Ok(())
    }

    async fn token(
        &self,
        synthesis: &Synthesis<'_>,
        key: String,
        request: reqwest::RequestBuilder,
    ) -> Result<String> {
        if let Some(item) = self.tokens.lock().unwrap().get(&key)
            && item.until > Instant::now()
        {
            return Ok(item.value.clone());
        }
        let timeout = self.network.limit_timeout(Duration::from_secs(20));
        let response = synthesis
            .send(self, request.timeout(timeout), false)
            .await?;
        wire::check_status(&response)?;
        let body = wire::bytes(response, 128 * 1024).await?;
        let value: Value = serde_json::from_slice(&body).context("令牌服务响应无效")?;
        let token = value["access_token"]
            .as_str()
            .filter(|value| !value.is_empty())
            .context("令牌服务没有返回 access_token")?
            .to_owned();
        let expires = value["expires_in"]
            .as_u64()
            .or_else(|| value["expires_in"].as_str()?.parse().ok())
            .unwrap_or(300);
        let seconds = expires.min(86_400).saturating_sub(30);
        let mut cache = self.tokens.lock().unwrap();
        cache.retain(|_, item| item.until > Instant::now());
        cache.insert(
            key,
            CachedToken {
                value: token.clone(),
                until: Instant::now() + Duration::from_secs(seconds),
            },
        );
        Ok(token)
    }
}

fn hmac(key: &[u8], contents: impl AsRef<[u8]>) -> Vec<u8> {
    let mut hash = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts keys of any size");
    hash.update(contents.as_ref());
    hash.finalize().into_bytes().to_vec()
}

fn authority(url: &Url) -> &str {
    &url[url::Position::BeforeHost..url::Position::AfterPort]
}

fn rfc3986(text: &str, slash: bool) -> String {
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
    const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    const PATH: &AsciiSet = &COMPONENT.remove(b'/');
    utf8_percent_encode(text, if slash { PATH } else { COMPONENT }).to_string()
}

fn aws_query(url: &Url) -> String {
    let mut parts: Vec<_> = url
        .query_pairs()
        .map(|(key, value)| (rfc3986(&key, false), rfc3986(&value, false)))
        .collect();
    parts.sort_unstable();
    parts
        .into_iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&")
}

pub(super) fn sig_v4(
    request: &mut Prepared,
    region: &str,
    service: &str,
    id: &str,
    secret: &str,
    now: OffsetDateTime,
) -> Result<()> {
    let timestamp = now.format(format_description!(
        "[year][month][day]T[hour][minute][second]Z"
    ))?;
    let date = &timestamp[..8];
    request.secret_header(HeaderName::from_static("x-amz-date"), &timestamp)?;
    let query = aws_query(&request.url);
    request
        .url
        .set_query((!query.is_empty()).then_some(query.as_str()));
    let mut signed =
        std::collections::BTreeMap::from([("host", authority(&request.url).to_owned())]);
    for name in request.headers.keys() {
        if name == CONTENT_TYPE || name.as_str().starts_with("x-amz-") {
            signed.insert(
                name.as_str(),
                request.headers[name]
                    .to_str()?
                    .split_ascii_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
    }
    let headers = signed
        .iter()
        .map(|(name, val)| format!("{name}:{val}\n"))
        .collect::<String>();
    let names = signed.keys().copied().collect::<Vec<_>>().join(";");
    let path = rfc3986(request.url.path(), true);
    let payload = audio::hash(&request.raw_body);
    let canonical = format!(
        "{}\n{path}\n{query}\n{headers}\n{names}\n{payload}",
        request.method
    );
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let sign = format!(
        "AWS4-HMAC-SHA256\n{timestamp}\n{scope}\n{}",
        audio::hash(canonical.as_bytes())
    );
    let key = hmac(format!("AWS4{secret}").as_bytes(), date);
    let key = hmac(&key, region);
    let key = hmac(&key, service);
    let key = hmac(&key, "aws4_request");
    let signature = hex::encode(hmac(&key, sign));
    request.secret_header(
        AUTHORIZATION,
        &format!(
            "AWS4-HMAC-SHA256 Credential={id}/{scope}, SignedHeaders={names}, Signature={signature}"
        ),
    )
}

pub(super) fn tc3(
    request: &mut Prepared,
    service: &str,
    id: &str,
    secret: &str,
    now: OffsetDateTime,
) -> Result<()> {
    let seconds = now.unix_timestamp();
    let date = now.format(format_description!("[year]-[month]-[day]"))?;
    let action = request
        .headers
        .get("x-tc-action")
        .context("TC3 需要 X-TC-Action")?
        .to_str()?
        .trim()
        .to_ascii_lowercase();
    let content_type = request
        .headers
        .get(CONTENT_TYPE)
        .context("TC3 需要 Content-Type")?
        .to_str()?
        .trim()
        .to_ascii_lowercase();
    let host = authority(&request.url);
    let names = "content-type;host;x-tc-action";
    let headers = format!("content-type:{content_type}\nhost:{host}\nx-tc-action:{action}\n");
    let payload = audio::hash(&request.raw_body);
    let query = request.url.query().unwrap_or_default();
    let path = request.url.path();
    ensure!(path == "/", "TC3 云 API 使用根路径 /");
    let canonical = format!(
        "{}\n{path}\n{query}\n{headers}\n{names}\n{payload}",
        request.method
    );
    let scope = format!("{date}/{service}/tc3_request");
    let sign = format!(
        "TC3-HMAC-SHA256\n{seconds}\n{scope}\n{}",
        audio::hash(canonical.as_bytes())
    );
    let key = hmac(format!("TC3{secret}").as_bytes(), date);
    let key = hmac(&key, service);
    let key = hmac(&key, "tc3_request");
    let signature = hex::encode(hmac(&key, sign));
    request.secret_header(
        HeaderName::from_static("x-tc-timestamp"),
        &seconds.to_string(),
    )?;
    request.secret_header(
        AUTHORIZATION,
        &format!(
            "TC3-HMAC-SHA256 Credential={id}/{scope}, SignedHeaders={names}, Signature={signature}"
        ),
    )
}

fn xfyun(request: &mut Prepared, id: &str, secret: &str, now: std::time::SystemTime) -> Result<()> {
    let date = httpdate::fmt_http_date(now);
    let host = authority(&request.url).to_owned();
    ensure!(
        request.url.query().is_none(),
        "讯飞签名使用固定握手查询参数"
    );
    let source = format!(
        "host: {host}\ndate: {date}\nGET {} HTTP/1.1",
        request.url.path()
    );
    let signature = STANDARD.encode(hmac(secret.as_bytes(), source));
    let authorization = format!(
        "api_key=\"{id}\", algorithm=\"hmac-sha256\", headers=\"host date request-line\", signature=\"{signature}\""
    );
    request
        .url
        .query_pairs_mut()
        .append_pair("host", &host)
        .append_pair("date", &date)
        .append_pair("authorization", &STANDARD.encode(authorization));
    Ok(())
}

impl Prepared {
    pub fn secret_header(&mut self, name: HeaderName, value: &str) -> Result<()> {
        ensure!(
            !self.headers.contains_key(&name),
            "认证头 {name} 与请求头冲突"
        );
        let mut value = HeaderValue::from_str(value).context("凭据无法用于请求头")?;
        value.set_sensitive(true);
        self.headers.insert(name, value);
        Ok(())
    }

    fn query_secret(&mut self, name: &str, value: &str) -> Result<()> {
        ensure!(
            !self.url.query_pairs().any(|(key, _)| key == name),
            "认证参数与查询字段冲突"
        );
        self.url.query_pairs_mut().append_pair(name, value);
        Ok(())
    }

    fn form_secret(&mut self, name: &str, value: &str) -> Result<()> {
        let mut fields: Vec<_> = url::form_urlencoded::parse(&self.raw_body)
            .into_owned()
            .collect();
        ensure!(
            !fields.iter().any(|(key, _)| key == name),
            "认证参数与表单字段冲突"
        );
        fields.push((name.to_owned(), value.to_owned()));
        self.raw_body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(fields)
            .finish()
            .into_bytes();
        Ok(())
    }
}
