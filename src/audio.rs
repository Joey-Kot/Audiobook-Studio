use crate::native_audio;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{Seek, Write},
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempPath};
use uuid::Uuid;

pub const EXTENSIONS: &[&str] = &["mp3", "wav", "flac", "ogg", "aac", "m4a", "webm"];

#[derive(Clone, Serialize, Deserialize)]
pub struct Audio {
    pub id: Uuid,
    pub path: String,
    pub duration_ms: u64,
    pub sha256: String,
}

pub fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub fn atomic_write(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .context("The destination directory is missing")?;
    std::fs::create_dir_all(parent)?;
    let mut file = NamedTempFile::new_in(parent)?;
    file.write_all(contents)?;
    publish(file, path)
}

fn publish(file: NamedTempFile, path: &Path) -> Result<()> {
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    #[cfg(unix)]
    std::fs::File::open(
        path.parent()
            .context("The destination directory is missing")?,
    )?
    .sync_all()?;
    Ok(())
}

pub fn format(bytes: &[u8]) -> Result<&'static str> {
    let ext = match bytes {
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'A',
            b'V',
            b'E',
            ..,
        ] => "wav",
        [b'f', b'L', b'a', b'C', ..] => "flac",
        [b'O', b'g', b'g', b'S', ..] => "ogg",
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => "m4a",
        [0x1a, 0x45, 0xdf, 0xa3, ..] => "webm",
        [0xff, b, ..] if b & 0xf6 == 0xf0 => "aac",
        [0xff, b, ..] if b & 0xe0 == 0xe0 => "mp3",
        [b'I', b'D', b'3', ..] => "mp3",
        _ => bail!("厂商响应没有可识别的音频数据"),
    };
    Ok(ext)
}

pub fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("aac") => "audio/aac",
        Some("m4a") => "audio/mp4",
        Some("webm") => "audio/webm",
        _ => "audio/mpeg",
    }
}

pub async fn save(root: &Path, base: &str, id: Uuid, bytes: Vec<u8>) -> Result<Audio> {
    let root = root.to_owned();
    let base = base.to_owned();
    tokio::task::spawn_blocking(move || {
        let audio = describe(&base, id, &bytes)?;
        atomic_write(&root.join(&audio.path), &bytes)?;
        Ok(audio)
    })
    .await?
}

pub async fn save_preview(
    root: &Path,
    base: &str,
    id: Uuid,
    bytes: Vec<u8>,
) -> Result<(Audio, TempPath)> {
    let root = root.to_owned();
    let base = base.to_owned();
    tokio::task::spawn_blocking(move || {
        let audio = describe(&base, id, &bytes)?;
        // Keep the file guarded until its index has been committed.
        let file = TempPath::try_from_path(root.join(&audio.path))?;
        atomic_write(&file, &bytes)?;
        Ok((audio, file))
    })
    .await?
}

fn describe(base: &str, id: Uuid, bytes: &[u8]) -> Result<Audio> {
    let extension = format(bytes)?;
    Ok(Audio {
        id,
        path: format!("{base}.{extension}"),
        duration_ms: native_audio::decode(bytes, extension, None)?,
        sha256: hash(bytes),
    })
}

pub async fn recover(root: &Path, base: &str, id: Uuid) -> Result<Option<Audio>> {
    let root = root.to_owned();
    let base = base.to_owned();
    tokio::task::spawn_blocking(move || {
        for extension in EXTENSIONS {
            let path = format!("{base}.{extension}");
            let file = root.join(&path);
            if !file.is_file() {
                continue;
            }
            let bytes = std::fs::read(&file)?;
            if format(&bytes).ok() != Some(extension) {
                continue;
            }
            if let Ok(duration_ms) = native_audio::decode(&bytes, extension, None) {
                return Ok(Some(Audio {
                    id,
                    path,
                    duration_ms,
                    sha256: hash(&bytes),
                }));
            }
        }
        Ok(None)
    })
    .await?
}

pub fn intact(root: &Path, audio: &Audio) -> bool {
    std::fs::read(root.join(&audio.path)).is_ok_and(|bytes| hash(&bytes) == audio.sha256)
}

pub async fn export(root: &Path, book: Uuid, filename: &str, sources: Vec<Audio>) -> Result<Audio> {
    let id = Uuid::new_v4();
    let path = format!("books/{book}/exports/{id}/{filename}");
    let root = root.to_owned();
    let destination = root.join(&path);
    tokio::task::spawn_blocking(move || {
        let parent = destination.parent().context("缺少导出目录")?;
        std::fs::create_dir_all(parent)?;
        let staged = chapter_mp3(&root, parent, sources)?;
        let bytes = std::fs::read(staged.path())?;
        let duration_ms = native_audio::decode(&bytes, "mp3", None)?;
        let sha256 = hash(&bytes);
        publish(staged, &destination)?;
        Ok(Audio {
            id,
            path,
            duration_ms,
            sha256,
        })
    })
    .await?
}

fn chapter_mp3(root: &Path, parent: &Path, sources: Vec<Audio>) -> Result<NamedTempFile> {
    ensure!(!sources.is_empty(), "当前章节还没有音频");
    let mut pcm = tempfile::tempfile_in(parent)?;
    for source in sources {
        let bytes = std::fs::read(root.join(&source.path))
            .context("片段文件缺失或校验失败，请重新生成该片段")?;
        ensure!(
            hash(&bytes) == source.sha256,
            "片段文件缺失或校验失败，请重新生成该片段"
        );
        native_audio::decode(&bytes, format(&bytes)?, Some(&mut pcm))?;
    }
    pcm.rewind()?;
    let mut staged = NamedTempFile::new_in(parent)?;
    native_audio::encode_mp3(&mut pcm, staged.as_file_mut())?;
    Ok(staged)
}

pub async fn bundle(
    root: &Path,
    destination: PathBuf,
    chapters: Vec<(String, Vec<Audio>)>,
) -> Result<()> {
    let root = root.to_owned();
    tokio::task::spawn_blocking(move || {
        let parent = destination.parent().context("缺少导出目录")?;
        std::fs::create_dir_all(parent)?;
        let staged = NamedTempFile::new_in(parent)?;
        let mut zip = zip::ZipWriter::new(staged);
        for (name, sources) in chapters {
            let mut mp3 = chapter_mp3(&root, parent, sources)?;
            let bytes = mp3.as_file().metadata()?.len();
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored)
                .large_file(bytes >= u32::MAX as u64);
            zip.start_file(name, options)?;
            mp3.as_file_mut().rewind()?;
            std::io::copy(mp3.as_file_mut(), &mut zip)?;
        }
        publish(zip.finish()?, &destination)
    })
    .await?
}

fn filename_title(title: &str, fallback: &str) -> String {
    let safe = title
        .chars()
        .map(|c| {
            if "\\/:*?\"<>|".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .take(48)
        .collect::<String>();
    let name = safe.trim_matches([' ', '.']);
    if name.is_empty() { fallback } else { name }.to_owned()
}

pub fn chapter_filename(position: usize, title: &str) -> String {
    format!("{:03}-{}.mp3", position + 1, filename_title(title, "章节"))
}

pub fn bundle_filename(title: &str) -> String {
    format!("{}.zip", filename_title(title, "audiobook"))
}

pub fn bundle_path(book: Uuid, id: Uuid) -> PathBuf {
    PathBuf::from(format!("books/{book}/exports/{id}.zip"))
}
