# Audiobook Studio

[English](README.md) | 简体中文

导入 TXT 书稿后，可以调整分章、试听选段、批量合成，再导出单章 MP3 或整书 ZIP。程序默认使用 OpenAI 兼容的云端 TTS，也可以用高级模式配置其他厂商的语音接口。

## 下载

| 平台 | 下载 | SHA-256 |
| --- | --- | --- |
| Linux x86_64 | [linux-x86_64](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-linux-x86_64.tar.gz) | [sha256](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-linux-x86_64.tar.gz.sha256) |
| Linux arm64 | [linux-arm64](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-linux-arm64.tar.gz) | [sha256](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-linux-arm64.tar.gz.sha256) |
| Windows x86_64 | [windows-x86_64](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-windows-x86_64.zip) | [sha256](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-windows-x86_64.zip.sha256) |
| Windows arm64 | [windows-arm64](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-windows-arm64.zip) | [sha256](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-windows-arm64.zip.sha256) |
| macOS x86_64 | [macos-x86_64](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-macos-x86_64.tar.gz) | [sha256](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-macos-x86_64.tar.gz.sha256) |
| macOS arm64 | [macos-arm64](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-macos-arm64.tar.gz) | [sha256](https://github.com/Joey-Kot/Audiobook-Studio/releases/download/Latest/audiobook-studio-macos-arm64.tar.gz.sha256) |

## 使用方法

### 命令行启动

解压后，在 Linux 或 macOS 的终端运行以下命令。

```sh
./audiobook-studio --listen 127.0.0.1:5555
```

在 Windows 的 PowerShell 中运行以下命令。

```powershell
.\audiobook-studio.exe --listen 127.0.0.1:5555
```

程序默认监听 `127.0.0.1:5555`。启动后打开 [Audiobook Studio](http://127.0.0.1:5555)。

### 参数和环境变量

| 命令行参数 | 环境变量 | 默认值 |
| --- | --- | --- |
| `--listen <IP:端口>` | `AUDIOBOOK_STUDIO_LISTEN` | `127.0.0.1:5555` |
| `--data-dir <目录>` | `AUDIOBOOK_STUDIO_DATA_DIR` | 当前账户的应用数据目录，见下文 |

取值顺序为**命令行参数 → 环境变量 → 默认值**。相对路径以启动目录为基准。运行 `--help` 查看参数，终端输出统一使用英语。通过 `--listen 0.0.0.0:5555` 可监听所有 IPv4 网卡，其他设备使用运行机器的实际 IP 地址访问。IPv6 地址用方括号括起，例如 `[::1]:5555`。

### 制作第一章

1. 在 **设置 → 语音引擎** 填写 API 根地址、模型、音色和 **Token**。地址支持 HTTP 和 HTTPS，也支持局域网地址。按服务支持的能力勾选语速、朗读指令或音频格式，保存后点击 **生成试听**。
2. 在 **书库 → 导入书稿** 选择不超过 30 MiB 的 UTF-8 TXT 文件或粘贴正文。导入时会识别常见章名，并结合目录和分卷判断章节边界。制作台的 **调整分章** 支持改名、排序、拆章和合章。
3. 在 **制作台** 选择语音引擎，调整朗读参数，点击 **试听选段** 或 **生成本章**。点击 **批量生成** 并确认后，程序用已保存的正文和朗读设置，按书目顺序提交待生成的章节。已完成、正在执行或排队的章节会跳过。结果中会给出需要单独处理的章节入口。程序运行期间可以关掉网页，合成会在后台继续。
4. 点击 **导出音频** 导出当前章节的 MP3。**打包导出音频** 将当前正文已有完整音频的章节按顺序打包为 ZIP。

可以把朗读参数 **设为全书默认** 或 **设为本章**。已有多组语音引擎时，可在设置中更换默认引擎。点击 **删除引擎** 或 **删除连接** 后，需要在弹窗中确认。

### 高级语音引擎

1. 在 **设置 → 文本 API** 新建连接，选择协议，填写模型、HTTP 或 HTTPS 地址及 **Token**。测试连接后点击 **保存并选用**。预设包括 OpenAI 兼容接口、Anthropic Messages 和 Gemini 等。
2. 在 **设置 → 高级语音引擎** 打开 **高级模式**。没有通过测试的文本连接时，开关会弹出配置入口。关闭高级模式后，生成器和草稿区会变灰并停用。
3. 将厂商的接口资料粘贴到 **Provider 生成器**，写明想开放的选项。生成器根据 API 支持的能力和你的需求创建制作台可调参数。业务空间 ID 在子域名里时，也可以把它设为可填选项。
4. 生成草稿后，在 **配置表单** 填写语音服务的 Token 和所需参数。点击 **试听草稿**，通过后点击 **保存并启用**。需要手动导入或修改工作流时，在 **工作流 JSON** 中编辑，然后点击 **校验并保存草稿**。

### 分段与网络

- **设置 → 分段合并** 的两个开关默认开启。每请求段落字数长度上限可进行指定，超长时优先在句号、感叹号、问号等句末标点后切分，其次选择逗号等停顿处。连续少于指定字数的短段可以合并，结果仍受单段上限和语音接口的请求上限约束。
- **设置 → 网络** 默认最多同时合成 10 个片段，关闭并发后逐段合成。Provider 可用 `concurrency` 为引擎设定更低的并发上限。全局相邻两次请求的发起间隔默认至少为 300 毫秒，等待间隔后即可发起下一次请求，无需等上一次完成；设为 `0` 可取消间隔限制。该间隔也适用于试听、重试、轮询、音频取件和文本 API 请求。HTTP/2、SSL 验证和 120 秒请求超时默认开启。自动重试默认关闭，开启后默认最多额外重试 3 次，初次等待 0.5 秒，之后每次翻倍。

### 界面语言

右上角可切换简体中文、英语、法语、德语、意大利语和日语，选择保存在当前浏览器。

## 数据和备份

实际数据目录显示在 **设置 → 语音引擎** 中。

| 系统 | 默认数据目录 |
| --- | --- |
| Linux | `$XDG_DATA_HOME/audiobook-studio/`。未设置绝对路径时使用 `~/.local/share/audiobook-studio/` |
| macOS | `~/Library/Application Support/Audiobook-Studio/` |
| Windows | `%LOCALAPPDATA%\Audiobook-Studio\` |

`settings.json` 保存应用设置，`studio.sqlite3` 保存书库索引、连接、Token、草稿和任务记录。每本书的原稿、章节正文、片段音频和导出文件在 `books/<书籍ID>/`，引擎与草稿的试听音频在 `previews/`。

编辑同一连接时，Token 留空会沿用保存的值。备份前先停止程序，再复制整个数据目录。备份包含 Token，恢复时可用 `--data-dir` 指向备份目录。

升级时，旧 Provider 和任务中存为 `1` 的并发上限会改为继承全局设置。升级后，如果某个引擎需要逐段合成，可以在 **工作流 JSON** 中将 `concurrency` 设为 `1`，再试听并启用草稿。

## 从源码构建

在 Linux 或 macOS 上使用 `rustup`、C 工具链、Bash、GNU Make、`tar`、`curl` 和 SHA-256 校验工具（`sha256sum` 或 `shasum`）。在源码目录运行以下命令，`rustup` 会选择锁定的 Rust `1.100.1`。首次构建会下载并编译内嵌音频库。[构建说明](AGENTS.md#构建验证与发布)

```sh
cargo build --release --locked
```

可执行文件位于 `target/release/audiobook-studio`。Windows 版本在 Linux 上用 LLVM-MinGW 交叉构建。

## 许可证

本项目采用 GNU 通用公共许可证第 3 版或任何更新版本（`GPL-3.0-or-later`）。[许可证全文](LICENSE) · [版权声明](NOTICE)
