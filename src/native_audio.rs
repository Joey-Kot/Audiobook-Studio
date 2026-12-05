use anyhow::{Result, bail, ensure};
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    ptr, slice,
    sync::Once,
};

#[repr(C)]
struct AudioFile {
    context: *mut c_void,
    read: unsafe extern "C" fn(*mut c_void, *mut u8, c_int) -> c_int,
    write: unsafe extern "C" fn(*mut c_void, *const u8, c_int) -> c_int,
    seek: unsafe extern "C" fn(*mut c_void, i64, c_int) -> i64,
    size: unsafe extern "C" fn(*mut c_void) -> i64,
}

impl AudioFile {
    fn new(file: &mut File) -> Self {
        Self {
            context: ptr::from_mut(file).cast(),
            read: read_file,
            write: write_file,
            seek: seek_file,
            size: file_size,
        }
    }
}

unsafe extern "C" {
    fn studio_audio_quiet();
    fn studio_audio_decode(
        data: *const u8,
        length: i64,
        container: *const c_char,
        pcm: *const AudioFile,
        duration_us: *mut i64,
    ) -> c_int;
    fn studio_audio_encode_mp3(pcm: *const AudioFile, mp3: *const AudioFile) -> c_int;
}

// The C bridge passes a live File and a buffer that is valid for the callback.
unsafe extern "C" fn read_file(context: *mut c_void, data: *mut u8, size: c_int) -> c_int {
    let file = unsafe { &mut *context.cast::<File>() };
    let data = unsafe { slice::from_raw_parts_mut(data, size as usize) };
    file.read(data).map_or(-1, |bytes| bytes as c_int)
}

unsafe extern "C" fn write_file(context: *mut c_void, data: *const u8, size: c_int) -> c_int {
    let file = unsafe { &mut *context.cast::<File>() };
    let data = unsafe { slice::from_raw_parts(data, size as usize) };
    file.write_all(data).map_or(-1, |()| size)
}

unsafe extern "C" fn seek_file(context: *mut c_void, offset: i64, whence: c_int) -> i64 {
    let seek = match whence {
        0 if offset >= 0 => SeekFrom::Start(offset as u64),
        1 => SeekFrom::Current(offset),
        2 => SeekFrom::End(offset),
        _ => return -1,
    };
    let file = unsafe { &mut *context.cast::<File>() };
    file.seek(seek).map_or(-1, |position| position as i64)
}

unsafe extern "C" fn file_size(context: *mut c_void) -> i64 {
    let file = unsafe { &*context.cast::<File>() };
    file.metadata().map_or(-1, |metadata| metadata.len() as i64)
}

fn demuxer(extension: &str) -> Result<&'static CStr> {
    Ok(match extension {
        "mp3" => c"mp3",
        "wav" => c"wav",
        "flac" => c"flac",
        "ogg" => c"ogg",
        "aac" => c"aac",
        "m4a" => c"mov",
        "webm" => c"matroska",
        _ => bail!("厂商响应没有可识别的音频数据"),
    })
}

fn quiet() {
    static INIT: Once = Once::new();
    // Initialize the global log level before any parallel codec call.
    INIT.call_once(|| unsafe { studio_audio_quiet() });
}

fn check(status: c_int) -> Result<()> {
    match status {
        0 => Ok(()),
        1 => bail!("FFmpeg 处理超时"),
        _ => bail!("FFmpeg 无法解码或编码音频"),
    }
}

pub fn decode(bytes: &[u8], extension: &str, pcm: Option<&mut File>) -> Result<u64> {
    let length = i64::try_from(bytes.len())?;
    let container = demuxer(extension)?;
    let output = pcm.map(AudioFile::new);
    let mut duration_us = 0;
    quiet();
    // Inputs stay borrowed throughout the call. Libav releases its callbacks before returning.
    check(unsafe {
        studio_audio_decode(
            bytes.as_ptr(),
            length,
            container.as_ptr(),
            output.as_ref().map_or(ptr::null(), ptr::from_ref),
            &mut duration_us,
        )
    })?;
    ensure!(duration_us > 0, "音频时长为零");
    Ok((duration_us as u64).div_ceil(1_000))
}

pub fn encode_mp3(pcm: &mut File, mp3: &mut File) -> Result<()> {
    let input = AudioFile::new(pcm);
    let output = AudioFile::new(mp3);
    quiet();
    // Each callback has exclusive access to its own borrowed File.
    check(unsafe { studio_audio_encode_mp3(&input, &output) })
}
