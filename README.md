# Audiobook Studio

English | [简体中文](README_ZH.md)

Import a TXT manuscript, organize chapters, preview selected segments, and synthesize audio in batches. Export a single chapter as an MP3 or package the book's audio in a ZIP. The default engine uses an OpenAI-compatible cloud text-to-speech (TTS) API. Advanced mode lets you configure voice APIs from other providers.

## Downloads

| Platform | Download | SHA-256 |
| --- | --- | --- |
| Linux x86_64 | [linux-x86_64](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-linux-x86_64.tar.gz) | [sha256](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-linux-x86_64.tar.gz.sha256) |
| Linux arm64 | [linux-arm64](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-linux-arm64.tar.gz) | [sha256](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-linux-arm64.tar.gz.sha256) |
| Windows x86_64 | [windows-x86_64](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-windows-x86_64.zip) | [sha256](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-windows-x86_64.zip.sha256) |
| Windows arm64 | [windows-arm64](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-windows-arm64.zip) | [sha256](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-windows-arm64.zip.sha256) |
| macOS x86_64 | [macos-x86_64](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-macos-x86_64.tar.gz) | [sha256](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-macos-x86_64.tar.gz.sha256) |
| macOS arm64 | [macos-arm64](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-macos-arm64.tar.gz) | [sha256](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-macos-arm64.tar.gz.sha256) |

## Getting started

### Start from the command line

Extract the archive, then run the following command in a terminal on Linux or macOS.

```sh
./audiobook-studio --listen 127.0.0.1:5555
```

On Windows, run the following command in PowerShell.

```powershell
.\audiobook-studio.exe --listen 127.0.0.1:5555
```

The program listens on `127.0.0.1:5555` by default. Once it is running, open [Audiobook Studio](http://127.0.0.1:5555).

### Arguments and environment variables

| Command-line argument | Environment variable | Default |
| --- | --- | --- |
| `--listen <IP:PORT>` | `AUDIOBOOK_STUDIO_LISTEN` | `127.0.0.1:5555` |
| `--data-dir <DIRECTORY>` | `AUDIOBOOK_STUDIO_DATA_DIR` | The current user's [application data directory](#data-and-backups) |

Command-line arguments take precedence over environment variables, which take precedence over defaults. Relative paths are resolved from the directory where you launch the program. Use `--help` to list the options. Terminal output is in English. To listen on all IPv4 interfaces, use `--listen 0.0.0.0:5555` and connect from other devices using the host machine's IP address. Wrap IPv6 addresses in square brackets, as in `[::1]:5555`.

### Create your first chapter

1. In **Settings → Voice engines**, enter the API base URL, model, default voice, and **Token**. You can use HTTP or HTTPS URLs, including addresses on your local network. Enable the options your service supports, such as speech rate, narration instructions, and audio format. Save the engine and click **Generate preview**.
2. In **Library → Import manuscript**, choose a UTF-8 TXT file of up to 30 MiB or paste the manuscript. Import detects common chapter headings and uses volume and contents headings to find chapter boundaries. Use **Organize chapters** in Studio to rename, reorder, split, or merge chapters.
3. In **Studio**, choose a voice engine and adjust its narration settings. Select **Preview segment** or **Generate chapter**. Select **Batch generate** and confirm to queue unfinished chapters in book order using saved text and narration settings. Chapters that are complete or already running or queued are skipped. The results link to chapters that need attention. Synthesis continues in the background if you close the browser tab while the program is running.
4. Select **Export audio** to download an MP3 of the current chapter. **Export audio ZIP** packages chapters with complete audio for their current text in book order.
Use **Set book default** or **Set for chapter** to save narration settings. If you have multiple voice engines, you can change the default in Settings. **Delete engine** and **Delete connection** both ask for confirmation.

### Advanced voice engines

1. In **Settings → Text API**, create a connection, choose a protocol, and enter the model, HTTP or HTTPS URL, and **Token**. Test the connection, then click **Save and select**. Presets include OpenAI-compatible APIs, Anthropic Messages, and Gemini.
2. In **Settings → Advanced voice engines**, turn on **Advanced mode**. If no text API connection has passed its test, the switch opens a setup prompt. Turning off advanced mode dims and disables the generator and draft workspace.
3. Paste the provider's API documentation into **Provider generator** and describe the options you want to expose. The generator uses the API's capabilities and your requirements to create adjustable settings in Studio. If the provider puts a workspace ID in the subdomain, you can expose it as an editable field.
4. After generating a draft, enter the voice API token and required values in **Configuration form**. Click **Preview draft**, then **Save and enable** once the preview succeeds. To import or edit a workflow manually, use **Workflow JSON** and click **Validate and save draft**.

### Segmentation and network settings

- Both switches under **Settings → Segment Merging** are enabled by default. You can specify the maximum number of characters per paragraph in a request. When a paragraph exceeds this limit, it is split, preferably after sentence-ending punctuation such as periods, exclamation points, or question marks; otherwise, at pauses such as commas. Consecutive short paragraphs below the specified character count can be merged, subject to both the per-paragraph limit and the speech API request limit.
- Under **Settings → Network**, up to 10 segments can synthesize at once by default. A Provider can set a lower limit for its engine with `concurrency`. Turn off concurrency to synthesize one segment at a time. Requests across the app start at least 300 milliseconds apart by default, without waiting for the previous request to finish; set the minimum request interval to `0` to remove this limit. The interval also applies to previews, retries, polling, audio downloads, and text API requests. HTTP/2, SSL verification, and a 120-second request timeout are on by default. Automatic retries are off by default. When enabled, the defaults allow up to three additional attempts, starting with a 0.5-second delay that doubles for each subsequent retry.

### Interface language

Use the language menu in the upper-right corner to choose Simplified Chinese, English, French, German, Italian, or Japanese. Your selection is saved in the current browser.

## Data and backups

The active data directory is shown under **Settings → Voice engines**.

| Operating system | Default data directory |
| --- | --- |
| Linux | `$XDG_DATA_HOME/audiobook-studio/` if `XDG_DATA_HOME` is an absolute path, otherwise `~/.local/share/audiobook-studio/` |
| macOS | `~/Library/Application Support/Audiobook-Studio/` |
| Windows | `%LOCALAPPDATA%\Audiobook-Studio\` |

`settings.json` stores application settings. `studio.sqlite3` stores the library index, connections, tokens, drafts, and jobs. Each book's original manuscript, chapter text, segment audio, and exports are stored under `books/<book-id>/`. Voice engine and draft previews are under `previews/`.

When editing an existing connection, leave **Token** blank to reuse the saved value. To back up your data, stop the program and copy the entire data directory. Backups include tokens. To restore, start the program with `--data-dir` pointing to the backup directory.

On upgrade, existing Provider and job concurrency values of `1` switch to the global setting. To limit an individual engine to one segment at a time after the upgrade, set `concurrency` to `1` in its **Workflow JSON** and preview and enable the updated draft.

## Build from source

On Linux or macOS, you need `rustup`, a C toolchain, Bash, GNU Make, `tar`, `curl`, and a SHA-256 verification tool (`sha256sum` or `shasum`). Run the following command from the source directory. `rustup` selects the pinned Rust version `1.100.1`. The first build downloads and compiles the embedded audio libraries. [Build notes (Simplified Chinese)](AGENTS.md#构建验证与发布)

```sh
cargo build --release --locked
```

The executable is located at `target/release/audiobook-studio`. The Windows builds are cross-compiled on Linux with LLVM-MinGW.

## License

Audiobook Studio is licensed under the GNU General Public License version 3 or any later version (`GPL-3.0-or-later`). [License text](LICENSE) · [Copyright notice](NOTICE)
