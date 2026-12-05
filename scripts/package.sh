#!/usr/bin/env bash
set -euo pipefail

usage() {
    printf 'Usage: %s <executable> <archive.tar.gz|archive.zip>\n' "${0##*/}"
}

if [[ $# -eq 1 && ( $1 == --help || $1 == -h ) ]]; then
    usage
    exit 0
fi
if [[ $# -ne 2 ]]; then
    usage >&2
    exit 2
fi

executable=$1
archive=$2
name=${executable##*/}
if [[ ! -f "$executable" ]]; then
    printf 'Executable not found: %s\n' "$executable" >&2
    exit 2
fi
case "$archive" in
    *.zip|*.tar.gz) ;;
    *) printf 'Output archive must end in .tar.gz or .zip.\n' >&2; exit 2 ;;
esac
case "$name" in
    LICENSE|README.md|README_ZH.md|NOTICE)
        printf 'Executable name conflicts with a packaged document: %s\n' "$name" >&2
        exit 2
        ;;
esac
if [[ -d "$archive" ]]; then
    printf 'Output archive is a directory: %s\n' "$archive" >&2
    exit 2
fi

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
archive_dir=$(dirname -- "$archive")
mkdir -p -- "$archive_dir"
archive_dir=$(cd -- "$archive_dir" && pwd -P)
archive="$archive_dir/${archive##*/}"
work=$(mktemp -d "$archive_dir/.package-XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
mkdir -- "$work/files"
cp -p -- "$root/LICENSE" "$root/README.md" "$root/README_ZH.md" "$root/NOTICE" "$work/files/"
cp -p -- "$executable" "$work/files/$name"

files=(LICENSE README.md README_ZH.md NOTICE "$name")
if [[ "$archive" == *.zip ]]; then
    staged="$work/package.zip"
    (cd -- "$work/files" && zip -q "$staged" -- "${files[@]}")
else
    staged="$work/package.tar.gz"
    COPYFILE_DISABLE=1 tar -czf "$staged" -C "$work/files" -- "${files[@]}"
fi
mv -f -- "$staged" "$archive"
