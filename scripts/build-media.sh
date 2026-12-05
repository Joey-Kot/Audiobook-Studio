#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 4 ]]; then
    printf 'Usage: %s <target> <output-dir> <compiler> <archiver>\n' "${0##*/}" >&2
    exit 2
fi

target=$1
output=$2
compiler=$3
archiver=$4
jobs=${NUM_JOBS:-2}
ffmpeg=ffmpeg-9.0.3
lame=lame-3.100
ffmpeg_archive="$ffmpeg.tar.xz"
lame_archive="$lame.tar.gz"
libraries=(avformat avcodec swresample avutil mp3lame)

if command -v sha256sum >/dev/null 2>&1; then
    checksum=(sha256sum)
elif command -v shasum >/dev/null 2>&1; then
    checksum=(shasum -a 256)
else
    printf 'Building the embedded audio libraries requires sha256sum or shasum.\n' >&2
    exit 1
fi

sha256() {
    local digest
    digest=$("${checksum[@]}" < "$1") || return
    printf '%s\n' "${digest%% *}"
}

mkdir -p -- "$output"
output=$(cd -- "$output" && pwd -P)
stamp="$output/build-stamp"
script_digest=$(sha256 "${BASH_SOURCE[0]}")
fingerprint=$(printf '%s\n' "$target" "$compiler" "$archiver" "${MACOSX_DEPLOYMENT_TARGET:-}" "$script_digest")
if [[ -f "$stamp" && "$(<"$stamp")" == "$fingerprint" ]]; then
    exit 0
fi

cache=${AUDIOBOOK_STUDIO_MEDIA_CACHE:-"${output%/*}/media-sources"}
mkdir -p -- "$cache"
cache=$(cd -- "$cache" && pwd -P)

fetch_archive() (
    local url=$1 expected=$2 archive=$3 download actual
    if [[ -f "$archive" ]] && [[ "$(sha256 "$archive")" == "$expected" ]]; then
        return
    fi
    download=$(mktemp "$cache/.download-XXXXXXXX")
    trap 'rm -f -- "$download"' EXIT
    curl --fail --location --silent --show-error --retry 2 \
        --connect-timeout 20 --max-time 120 --output "$download" "$url"
    actual=$(sha256 "$download")
    if [[ "$actual" != "$expected" ]]; then
        printf 'SHA-256 mismatch for %s\n' "$url" >&2
        exit 1
    fi
    mv -f -- "$download" "$archive"
)

fetch_archive "https://ffmpeg.org/releases/$ffmpeg_archive" \
    ca9648b3add91f598ae8fecdddc18d8e58adc210efff22fd14a3ed39664aa7da "$cache/$ffmpeg_archive"
fetch_archive https://deb.debian.org/debian/pool/main/l/lame/lame_3.100.orig.tar.gz \
    ddfe36cab873794038ae2c1210557ad34857a4b6bdc515785d1da9e175b1da1e "$cache/$lame_archive"

work=$(mktemp -d "${TMPDIR:-/tmp}/audiobook-studio-media-XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
install="$work/install"
tar -xf "$cache/$lame_archive" -C "$work"
tar -xf "$cache/$ffmpeg_archive" -C "$work"

demuxers=wav,mp3,flac,ogg,aac,mov,matroska
parsers=mpegaudio,flac,opus,vorbis,aac,aac_latm
decoders=mp1,mp1float,mp2,mp2float,mp3,mp3float,flac,opus,vorbis,speex
decoders+=,aac,aac_latm,alac,amrnb,amrwb,adpcm_ms,adpcm_ima_wav,adpcm_ima_qt
decoders+=,pcm_s8,pcm_u8,pcm_s16le,pcm_s16be,pcm_s24le,pcm_s24be
decoders+=,pcm_s32le,pcm_s32be,pcm_s64le,pcm_s64be,pcm_f32le,pcm_f32be
decoders+=,pcm_f64le,pcm_f64be,pcm_alaw,pcm_mulaw
encoder=libmp3lame
muxer=mp3

lame_flags=(
    "--prefix=$install" --disable-shared --enable-static
    --disable-frontend --disable-decoder --disable-nasm --with-pic
)
ffmpeg_flags=(
    "--prefix=$install" "--cc=$compiler"
    --extra-cflags=-I../install/include --extra-ldflags=-L../install/lib
    --enable-gpl --enable-version3 --enable-static --enable-pic
    --disable-shared --disable-doc --disable-programs --disable-debug
    --disable-network --disable-autodetect --disable-everything
    --disable-asm --disable-pthreads --disable-w32threads
    --disable-avdevice --disable-avfilter --disable-swscale
    --enable-libmp3lame
    "--enable-demuxer=$demuxers" "--enable-parser=$parsers"
    "--enable-decoder=$decoders" "--enable-encoder=$encoder" "--enable-muxer=$muxer"
)
case "$target" in
    *-windows-gnullvm)
        arch=${target%%-*}
        if [[ "$archiver" == ar ]]; then
            archiver=llvm-ar
        fi
        export RANLIB=llvm-ranlib NM=llvm-nm STRIP=llvm-strip
        lame_flags+=("--host=$arch-w64-mingw32")
        ffmpeg_flags+=(
            --target-os=mingw32 "--arch=$arch" --enable-cross-compile
            --ranlib=llvm-ranlib --nm=llvm-nm --strip=llvm-strip
        )
        ;;
    *-windows-*)
        printf 'Use the Windows gnullvm target with LLVM-MinGW for embedded audio.\n' >&2
        exit 1
        ;;
esac
export CC="$compiler" AR="$archiver" CFLAGS=-O2

check_components() {
    local kind=$1 names=$2 name symbol
    local -a components
    IFS=, read -r -a components <<< "$names"
    for name in "${components[@]}"; do
        symbol=$(printf 'CONFIG_%s_%s' "$name" "$kind" | LC_ALL=C tr '[:lower:]' '[:upper:]')
        if ! grep -Fqx "#define $symbol 1" config_components.h; then
            printf 'FFmpeg did not enable %s %s.\n' "$kind" "$name" >&2
            return 1
        fi
    done
}

(
    cd -- "$work/$lame"
    sh configure "${lame_flags[@]}"
    make -j "$jobs"
    make install
)
(
    cd -- "$work/$ffmpeg"
    sh configure "${ffmpeg_flags[@]}" "--ar=$archiver"
    check_components demuxer "$demuxers"
    check_components parser "$parsers"
    check_components decoder "$decoders"
    check_components encoder "$encoder"
    check_components muxer "$muxer"
    make -j "$jobs"
    make install
)

# Invalidate the stamp before replacing any installed files.
: > "$stamp"
mkdir -p -- "$output/include" "$output/lib"
cp -R -- "$install/include/." "$output/include/"
for library in "${libraries[@]}"; do
    cp -p -- "$install/lib/lib$library.a" "$output/lib/"
done
printf '%s\n' "$fingerprint" > "$stamp"
