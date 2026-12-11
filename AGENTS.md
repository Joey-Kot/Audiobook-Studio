# Audiobook Studio 维护指南

本文件记录当前实现的模块边界、任务状态、存储和验证入口。安装与操作步骤见 [简体中文 README](README_ZH.md) 或 [英文 README](README.md)。

## 应用概况

Audiobook Studio 交付单个 Rust 可执行文件。书库导入 TXT，制作台管理章节、生成任务和音频导出，设置页管理云端语音服务和应用偏好。默认引擎使用 OpenAI 兼容 TTS。高级模式用单独配置的文本 API 生成声明式语音 Provider，再由后端向对应的 TTS 服务合成。

## 架构

`src/main.rs` 启动 Tokio 和 Axum。`src/api.rs` 提供内嵌网页、同源 JSON API、`GET /api/events` 的 SSE 任务进度和支持范围读取的音频文件。`web/index.html`、`web/style.css`、`web/app.js`、`web/i18n.js`、图标和 `web/book-covers.svg` 编入可执行文件。合成任务由后端管理，网页播放器使用浏览器的音频与范围控件。

```mermaid
flowchart LR
    Browser["内嵌网页"] <-->|"JSON / SSE / 音频"| Api["Axum"]
    Api --> Books["书库与章节"]
    Api --> Jobs["分段派发与导出"]
    Api --> Text["Provider 生成器"]
    Text --> Model["文本 API"]
    Jobs --> Provider["Provider 执行器"]
    Provider --> Tts["语音 API"]
    Books --> Store["SQLite 和内容目录"]
    Jobs --> Store
```

## 网页界面

### 路由、布局和控件

顶栏使用居中的书库、制作台、设置胶囊导航。手机上导航移到品牌和语言控件下方。`setSettingsPage` 把设置分类放在桌面左侧、手机内容上方，右侧内容与选项卡顶端对齐。`scrollbar-gutter: stable` 和设置网格列宽避免切换不同高度的子页时横向跳动。选中项使用 `aria-current`，右侧从面板内容开始。

`showLibrary` 使用 `book-covers.svg` 的四套封面，按书库中的新增顺序轮换。全书进度来自已生成的章节。继续制作跳到当前页面会话中最近打开的章节，最近试听播放该会话中最后试听的片段。`showStudio` 在桌面将章节目录、正文和试听、朗读设置和进度三栏限制在视口内。目录、朗读参数和任务错误可独立滚动，空间不足时对应栏也可滚动。切换同一本书的章节时，目录保留滚动位置并将当前章滚入可视范围。手机上用下拉框选章，各面板纵向排列，使用页面滚动。

`wavePlayer` 使用音频元素播放和读取时长，范围控件负责定位。浏览器尝试解码不超过 180 秒且不大于 4 MiB 的本机音频来绘制波形，较长或无法解码的文件使用均匀刻度。

| 设置分类 | 路由 | 渲染入口 |
| --- | --- | --- |
| 语音引擎 | `#settings/engines`，也是 `#settings` 的默认页 | `showEngines` |
| 高级语音引擎 | `#settings/advanced` | `showGenerator` |
| 文本 API | `#settings/text` | `showText` |
| 分段合并 | `#settings/segmentation` | `showSegmentation` |
| 网络 | `#settings/network` | `showNetwork` |

`parts` 继续识别旧书签。`enhanceSelects` 为原生单选框渲染主题菜单，取值、校验和提交沿用 `select`。菜单随视口和滚动容器重新定位，触发按钮完全离开可视区域时关闭。测试空菜单、选中勾选、方向键与 Escape、分章弹窗内的菜单，以及暗色和手机布局。导航、紧凑标题和列表名称超出单行宽度时显示省略号。悬停截断的文本或用键盘聚焦对应控件时显示全文。提示框使用当前主题，优先放在控件右侧，空间不足时换边，尖角指向控件。输入控件的键盘焦点使用 1 像素内侧描边，弹窗容器本身无焦点框。

主要操作使用 `.action-button` 胶囊按钮，图标和文字一同居中，颜色区分普通、主要和删除操作。导入弹窗的书名框接收初始焦点，**选择 TXT 文件** 打开原生文件选择器，文件名通过状态区显示。删除与批量生成弹窗复用 `bindConfirmDialog`，提交前可取消，提交期间锁定操作按钮。界面变化同步到 `UI-Design/DesktopUI/` 与 `UI-Design/MobileUI/` 的明暗 SVG。

### 多语言

语言选择与主题按钮共用顶栏控件高度。网页支持简体中文、英语、法语、德语、意大利语和日语。默认英语，选择保存在浏览器的 `localStorage`。切换时原地更新文本、表单属性和下拉菜单，保留未保存的值与焦点。导入书稿和生成 Provider 时发送 `language`，用于生成章名、选项标签和补充资料提示。

`i18n.js` 的固定文案用 `data-i18n`，带参数的状态用 `setMessage` 或 `messageAttrs`。`setError`、`toastError` 和 `{error}` 负责渲染错误，`englishDiagnostics` 匹配英语源文案。厂商诊断值、用户输入和已保存的自定义标签按原值显示。

## 命令行和配置

`src/config.rs` 用 `SocketAddr` 解析 `--listen` 或 `AUDIOBOOK_STUDIO_LISTEN`，默认 `127.0.0.1:5555`。`--data-dir` 或 `AUDIOBOOK_STUDIO_DATA_DIR` 可以指定应用数据目录。参数优先于环境变量，未设置时使用默认值。`GET /api/settings` 返回实际数据目录和当前偏好。

帮助、启动信息和终端诊断统一使用英语。`config::terminal_error` 用英语的 I/O 错误类别和原始系统错误码表示系统错误。命令行和网页共用的英语诊断由网页翻译层本地化。

### 数据目录和持久化

| 位置 | 内容 |
| --- | --- |
| `settings.json` | 主题、高级模式、默认引擎、选用的文本连接、分段与网络设置 |
| `studio.sqlite3` | 书库与章节索引、引擎和 Provider 版本、文本连接、Token、草稿、任务及音频索引 |
| `books/<书籍ID>/source.txt` | 导入时的原稿 |
| `books/<书籍ID>/text/<章节ID>/<修订ID>.txt` | 各次章节正文修订 |
| `books/<书籍ID>/audio/` | 校验通过的片段音频 |
| `books/<书籍ID>/exports/` | 单章 MP3 和整书音频 ZIP |
| `previews/` | 引擎与 Provider 草稿的试听音频 |

- `settings.json` 通过同目录临时文件写入。旧配置缺少 `segmentation` 或 `network` 时使用相应默认值。`studio.sqlite3` 使用 WAL 和 `PRAGMA user_version`。`schema.sql` 定义初始表，`store::Studio::open` 执行版本迁移。版本 2 新增 `tokens` 表，版本 3 把 `segments.ready_at` 转为毫秒。版本 4 在同一事务中将旧 Provider、草稿及任务中存为 `1` 的并发上限迁为继承全局设置，并更新受影响的草稿修订号。早期凭据配置可在连接页面重新填写 Token。
- 启动时用 `studio.lock` 对数据目录加独占锁。数据库存放应用相对路径。读取书稿修订时校验 SHA-256，音频缓存也用 SHA-256 判断可复用性。
- 修改正文时先写新修订文件，再提交 SQLite 指针。任务固定读取提交时的修订。调整分章会归档移出的章节记录及历史。导入入口为 `POST /api/books`。分章页面从书籍响应读取 `structure_version`，保存时通过 `PUT /api/books/{id}/chapters` 一并提交 `structure_version` 和 `chapters`。后端在同一事务内核对由章节顺序、章名和正文修订计算的版本。
- `credentials::Binding` 解析网页 Token 输入。令牌值写入 SQLite 的 `tokens` 表，连接、草稿和引擎版本持有数据库引用。保存新值和引用时共用事务。同一连接的 Token 留空时沿用原值。变更请求源地址时重新填写。
- 备份或搬移前先停止程序，使 SQLite 和内容目录处在同一时点。数据目录备份也包含 Token。恢复时使用同一目录结构。

## 语音引擎和 Provider

### API 特性与朗读参数

`OpenAi::provider` 将内置引擎转成 HTTP 工作流，使用 Bearer 和 JSON 向 `/audio/speech` 发送模型、正文和音色。音色、语速、朗读指令、音频格式是 API 特性。内置兼容引擎用配置开关声明可选特性，高级生成器根据厂商允许的特性和用户需求决定哪些取值写成固定请求字段、哪些通过 `options` 开放给制作台。`optionsPanel` 在制作台、引擎试听和草稿配置表单中渲染当前工作流的声明。

`DELETE /api/engines/{id}` 移除引擎并清理引用该引擎的书籍和章节覆盖值。删除全局默认引擎时，选用当前模式下第一组可用引擎。任务或草稿仍引用的引擎版本及 Token 会保留，其余可回收。`configuration_update` 串行化设置修改、引擎保存与删除及朗读设置提交。任务入队时在事务内核对章节修订和引擎。

### 文本连接

`text_api::PRESETS` 登记 25 个预设，声明默认地址、路径、请求格式和认证头。`Settings::url` 同时用于地址预览和实际请求，接受 HTTP 与 HTTPS，处理已有路径前缀、完整端点、模型和 Vertex 项目路径。Vertex AI 的默认路径需要项目和区域，调用使用 OAuth 访问令牌。

| 服务 | 预设协议 |
| --- | --- |
| 自定义 | OpenAI 兼容 Chat Completions |
| OpenAI、Azure OpenAI、xAI Grok、月之暗面 Kimi、DeepSeek、火山方舟 | Chat Completions、Responses |
| Anthropic Claude | Messages |
| Google Gemini、Google Vertex AI | generateContent |
| 阿里云百炼 Qwen | DashScope 文本生成、DashScope 多模态生成 |
| 智谱 Z.AI、百度千帆、腾讯云 TokenHub、Mistral AI、GroqCloud | Chat Completions |
| MiniMax | ChatCompletion V2 |
| Cohere | Compatibility API |

`Settings::call` 组装文本请求和认证，`full_text`、`read_stream` 识别可见正文和结束状态。`POST /api/text/test` 用当前表单发出短 JSON 请求。保存时记录验证结果，`Studio::usable_text_profile` 同时核对验证状态、配置和 Token。`DELETE /api/text/profiles/{id}` 在一个 SQLite 事务内删除连接及关联 Token，随后校正文本连接和高级模式。当前连接失效后可切换到另一组可用连接。没有可用连接时关闭高级模式。连接更新会释放已替换的 Token，保存时核对原连接和凭据以避免并发恢复已删除的连接。

新增文本端点时，为 `PRESETS` 添加稳定 ID 并选择协议。用根地址、带前缀根地址与完整端点核对 `Settings::url`，再检查使用哪个认证头、模型位置和响应完成标志。新增协议时同时扩展 `Settings::body`、`full_text`、`read_stream` 和测试。网页预设列表从 `GET /api/text/presets` 获取。

### 生成、试听和启用

1. 高级模式关闭时，`showGenerator` 将生成器和草稿区变灰，并用 `inert` 禁止操作，后端同时限制草稿与生成入口。没有可用文本 API 时，启用开关弹出引导。从弹窗进入文本 API 并保存通过测试的连接后，回到高级语音引擎并启用。
2. `text_api::generate` 向选用的文本 API 发送 `Materials::sanitized` 处理后的厂商资料、需求、`provider::capabilities` 和 JSON Schema。生成状态为 `ready`、`needs_more_information` 或 `unsupported`。输出结构可修复时仅补发一次修复请求。书稿只走 TTS 路径。
3. `provider::parse` 校验版本和声明。`provider/schema.rs` 定义选项、长度计数、认证、请求、阶段和音频结果。`$input`、`$option`、`$capture`、`$task` 和 `$encode` 在声明支持的字段中展开。草稿的配置表单与工作流 JSON 可切换，未保存的 JSON 会阻止试听和启用。后端在每次调用前校验实际取值。
4. 草稿保存到 `drafts`。试听需收到完整响应，并通过 FFmpeg 解码和时长校验。`Draft.revision` 防止编辑和试听同时提交旧版本。启用时把已通过试听的工作流写入 `versions`，更新 `engines.version`。已有任务继续引用提交时固定的版本。

`Request::resolved_url` 将 `subdomain` 引用的选项渲染成固定域名前的单个 DNS 标签。通过试听的子域名取值成为引擎选项默认值。省略 `input_limit` 时，`InputLimit::default` 按每段 500 个字符做本地切分。构造 `input_limit` 时按对应端点的实际计量单位填写，`max_exclusive` 使用不含边界的上限。

执行器覆盖 HTTP、SSE、JSON Lines、连续 JSON、异步轮询和标准 WebSocket。工作流可声明路径、查询、请求头、JSON、纯文本、SSML、表单和 multipart 请求，以及原始音频、Base64、十六进制、结果 URL 和 ZIP 取件。认证与签名由 `provider/auth.rs` 处理。支持项与专有协议扩展由 `provider::capabilities` 明确列出。[协议覆盖、子域名示例与验收记录](docs/tts-protocols.md)

扩展音频响应时从 `schema::AudioResult`、`Decode` 和 `Executor::extract` 定位路径，再检查 `normalize` 或 `Track` 的解码。同步更新能力表，并验证成功、业务失败、损坏音频、提前断流及混合事件。

## 片段、任务和导出

### TXT 导入与分章

TXT 书稿与正文的大小上限为 30 MiB，前端文件检查和后端正文校验保持一致。`books::chapters::detect` 从编号、标题格式和相邻正文推断章节边界，识别目录、分卷、章节和具有连贯编号的列表式标题。目录条目只影响边界识别，原稿和章节范围保留原始字节。正文前的内容放入本地化的前言章，找不到标题时按单章导入。在制作台可以改名、排序、拆章和合章。

### 分段与网络设置

`books::Segmentation` 默认启用 1000 字符上限和短段合并，短段阈值为 100。已有配置保留用户保存的阈值。`books::segments` 优先保留段落。超限时依次选择句末标点、逗号等停顿处和字符边界。短段按去除首尾空白后的原片段计数，只合并连续低于阈值的片段。合并后的长度包含原换行，同时受启用的字符上限和 `Provider::fits` 约束。`spans` 记录原文 UTF-8 字节范围。片段编辑使用开始时的范围，选段提交时可以附带范围供后端核对。准备分段失败时，`ChapterView` 返回 `plan_error`，制作台仍可编辑正文和朗读参数。

`wire::NetworkSettings` 默认开启并发、HTTP/2、SSL 验证和 120 秒请求超时。全局并发上限为 10，关闭并发时为 1。Provider 省略 `concurrency` 时继承全局设置，显式填写时同时遵守该引擎的上限。自动重试默认关闭，次数默认 3，初始退避 0.5 秒，后续每次翻倍。`NetworkSettings::retry_wait` 依据请求可否安全重做和错误类型判定是否重试，等待时间取指数退避和 `Retry-After` 中较长的值。

`request_interval_ms` 设置全局相邻两次请求发起时间的最短间隔，默认 300 毫秒，设为 `0` 时不限制。旧网络配置缺少该字段时使用默认值。`Executor` 的所有副本共用 `wire::RequestPacer`，覆盖合成、试听、重试、轮询、取令牌、音频取件、文本 API 和 WebSocket 握手；请求可以重叠执行。首次合成提交前的本地节流等待不计入 Provider 工作流超时，包括认证取令牌与准备阶段的节流；请求执行本身仍计时。提交后或续查已有厂商任务时，工作流期限继续覆盖轮询与音频取件等等待。更新网络设置时沿用同一节流状态，保留上次发起时间并唤醒等待中的请求。

网页用 `PATCH /api/settings` 在服务端合并指定的顶层设置，完整替换使用 `PUT`。`Studio::update_settings` 在持久化网络设置后安装对应的 `Executor`，进行中的请求继续使用原客户端。HTTP/2 控制 HTTPS 的 ALPN 协商，SSL 验证应用于 HTTPS 和 WSS。全局请求超时作用于 HTTP 和 WebSocket，文本连接、取令牌和 Provider 工作流自己的时限同时有效。

### 任务状态和恢复

制作台的 **批量生成** 经弹窗确认后调用 `POST /api/books/{id}/generate`，按书目顺序使用已保存的正文和朗读设置创建整章任务。`jobs::enqueue_book` 在每章入队前重新核对正文修订和任务状态，跳过当前正文已生成或已有任务正在执行、排队的章节。已停止、有厂商任务待续查、结果未知或提交失败的章节会在结果弹窗列出，可打开对应章节处理。制作台随任务事件刷新全书进度，当前任务显示内容变化时才重绘状态区，保留错误列表的滚动位置及仍可用控件的焦点。

1. `jobs::enqueue` 固定修订、引擎版本、有效参数和片段顺序。`jobs::Plan::keys` 按章节、片段原文、引擎版本和有效参数计算缓存键。`number` 类型参数的数值相同但 JSON 写法不同时，例如 `1` 和 `1.0`，也查找历史任务使用的缓存键。音频散列一致时才复用。生成成功时，同一任务内仍待首次派发的同键片段共用音频。重做选段可跳过缓存。检查意外重新生成时，用 `audio::intact` 区分文件缺失和内容变化。
2. `jobs::dispatch` 按当前并发设置、厂商并发限制和毫秒级 `ready_at` 派发。普通片段从 `queued` 到 `running`，最终为 `done`、`failed` 或 `unknown`，空白片段为 `skipped`。结果未知时，同一任务内待提交的同键片段进入 `blocked`，等待共用后续恢复出的音频。其他任务若有同键的待提交片段，需要先处理原任务的未知结果才能继续。启动时暂停旧队列中仍有这种冲突的任务。停止派发或调低并发时，在途请求继续执行。制作台收到 SSE 事件后通过 `GET /api/chapters/{id}/job` 查找当前章节的任务，优先显示仍在执行或等待派发的任务，包括旧正文修订上的任务。
3. 同步请求返回音频地址后，自动重试仅下载该地址。取件失败或工作流总时限耗尽时记录为 `unknown`，由用户确认是否重新提交。异步请求先保存厂商任务 ID，按 `poll.task_id` 查进度，必要时经 `poll.prepare_result` 和 `poll.result_request` 获取最终响应。`poll.result_request` 可直接返回 `raw` 音频，轮询仍读取 JSON。提交返回成功状态且任务 ID 无法确认时，同样保留 `unknown`。有厂商任务 ID 时可用它重新查询过期的取件地址，厂商确认任务失败时清除旧 ID。
4. `audio::save` 在目标目录写临时文件，FFmpeg 解码通过后原子改名并登记散列、时长和路径。重启后 `jobs::start` 审核运行中的记录，补登记已发布文件，继续有厂商任务 ID 或幂等键的任务。`jobs::retry` 在用户确认后重试结果未知的片段，并沿用其请求 ID。

### 原稿、单章 MP3 和整书 ZIP

制作台的 **打包导出音频** 位于 **批量生成** 上方。原稿从 `GET /api/books/{id}/source` 下载。`jobs::export` 按当前修订、引擎版本和取值查找完整片段。当前分段缺少音频或无法生成分段方案时，可使用同修订、同引擎版本和同取值的已完成整章任务。`audio::export` 和 `audio::bundle` 共用章节编码流程，按顺序把片段解码为单声道 44.1 kHz PCM，再由 FFmpeg 的 `libmp3lame` 编码。

`POST /api/books/{id}/export` 按书目顺序打包当前修订有完整音频的章节，每章编码后立即写入临时 ZIP 并关闭章节文件。单章 MP3 和 ZIP 内章节文件名的序号均至少补齐至四位，例如 `0001-第一章.mp3`。`GET /api/books/{id}/exports/{archive}` 提供 ZIP 下载。单章和整书导出都在写完后原子发布。每次导出拥有独立路径，旧的下载链接继续提供原文件。

## 构建、验证与发布

`rust-toolchain.toml` 锁定 Rust `1.100.1`，使用 `minimal` 配置并安装 `rustfmt` 与 `clippy`。`Cargo.toml` 的 `rust-version` 声明源码兼容下限。构建使用平台 C 工具链、Bash、GNU Make 和 `tar`。

`build.rs` 调用 `scripts/build-media.sh`，使用 `curl` 下载 FFmpeg 和 LAME 源码，用 `sha256sum` 或 `shasum` 校验后按 Cargo 目标构建静态库。需要复用已下载的归档时，可用构建环境变量 `AUDIOBOOK_STUDIO_MEDIA_CACHE` 指向归档目录。归档每次解包前校验 SHA-256，构建配置只启用音频所需组件。依赖版本、源码地址和许可证见 [NOTICE](NOTICE)。

`src/native_audio.rs` 通过 C ABI 调用 `native/audio.c`。解码器从内存读取音频，PCM 和 MP3 通过 Rust 已打开的文件写入，支持带非 ASCII 字符的数据路径。解码、重采样和编码在阻塞工作线程中运行，时长从实际解码的样本数计算。网页资源与音频库都编入可执行文件。

```sh
rustup toolchain install --no-self-update
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --release --locked
./target/release/audiobook-studio --listen 127.0.0.1:5555 --data-dir ./studio-test-data
```

自动化验收在 `src/checks.rs`，使用独立数据目录、临时 HTTP 或 WebSocket 服务和可解码音频样本。音频用例覆盖损坏输入、混合采样率和非 ASCII 数据路径。签名向量在 `src/provider/execute.rs` 的 `signing_check`。登记真实厂商联调时记录日期、端点、请求格式、模型或部署、Provider 版本和播放结果。[云端 TTS 协议与验收](docs/tts-protocols.md#当前验收记录)

`.github/workflows/build.yml` 在推送 `main` 或 `dev`、提交 PR、手动触发和推送 `v*` 标签时运行 Rust 检查，再构建 Linux、macOS、Windows 的 x86_64 与 arm64。Linux 使用 musl，macOS 采用对应架构的 runner，Windows 在 Linux 上使用 LLVM-MinGW 交叉构建两个 `gnullvm` 目标。工作流核对 Windows 程序的 DLL 导入，并在 Windows runner 上从压缩包运行两个架构的程序。

本地交叉编译 Windows 版时，将 LLVM-MinGW 的 `bin` 加入 `PATH`。按目标配置 C 编译器、归档工具和 Rust 链接器。以下命令在 Linux 构建 Windows arm64。

```sh
rustup target add aarch64-pc-windows-gnullvm
CC_aarch64_pc_windows_gnullvm=aarch64-w64-mingw32-clang \
AR_aarch64_pc_windows_gnullvm=llvm-ar \
CARGO_TARGET_AARCH64_PC_WINDOWS_GNULLVM_LINKER=aarch64-w64-mingw32-clang \
cargo build --release --locked --target aarch64-pc-windows-gnullvm
```

`scripts/package.sh` 将程序、`LICENSE`、`README.md`、`README_ZH.md` 和 `NOTICE` 写入归档。Windows 包用 `zip` 生成 ZIP，Linux 和 macOS 包用 `tar` 生成 tar.gz。发布说明和包内的 `NOTICE` 都链接到该次构建的源码提交。

`main` 和 `dev` 共用一个发布队列和固定的 `Latest` 标签及 Release。发布作业下载六个归档后，按归档文件名生成对应的 `.sha256` 文件。后续发布同时替换 `Latest` 中的归档与校验文件，再移动标签并更新发布说明。GitHub Actions 让正在运行的一次发布执行完毕，并可用新推送替换仍在排队的运行。`v*` 标签独立发布固定版本。重跑已发布的版本时，用 Release 上的实际归档补齐缺失的校验文件。PR 运行检查和构建，发布权限只授予发布作业。

## 请求与数据边界

`src/api.rs` 按每条 TCP 连接的目标地址校验 `Host`，并校验浏览器请求的来源。本机服务默认仅监听回环地址。网页与 API 采用同源路径。

用户明确配置的 API 地址可以指向局域网。`binding_destinations` 按固定 URL 或带子域名变量的模板核对凭据绑定，请求先校验完整目标，再添加认证或签名。阶段继承认证时需要相同的主机或主机模板、端口和加密方式。跨域取件使用独立授权，厂商动态返回的下载地址由 `wire::download_client` 检查公网地址。

Provider JSON 导出只包含工作流和认证字段别名。诊断使用厂商错误状态、字段、阶段及本机任务 ID。保存测试材料和联调记录时使用凭据占位值。

## 仓库布局

| 路径 | 职责 |
| --- | --- |
| `src/main.rs`、`src/config.rs`、`src/api.rs` | 启动、监听、命令行、本机网页与 JSON API |
| `src/store.rs`、`src/schema.sql`、`src/credentials.rs` | 设置、SQLite 迁移和 Token |
| `src/books.rs`、`src/books/chapters.rs`、`src/jobs.rs`、`src/audio.rs` | 导入、分章、分段、队列、恢复和音频导出 |
| `src/native_audio.rs`、`native/audio.c` | 内嵌 FFmpeg 的文件读写、解码、重采样和 MP3 编码 |
| `src/text_api.rs`、`src/provider/`、`src/wire.rs` | 文本协议、Provider 校验与执行、认证和网络设置 |
| `web/`、`UI-Design/` | 内嵌前端、翻译，以及桌面和手机 SVG 设计稿 |
| `docs/`、`src/checks.rs` | 计划、协议覆盖记录与自动化验收 |
| `build.rs`、`scripts/build-media.sh`、`rust-toolchain.toml` | 工具链、音频库构建和静态链接 |
| `.github/workflows/build.yml`、`scripts/package.sh` | CI 矩阵、归档、滚动发布和版本发布 |

## 许可证

`Cargo.toml` 的 `license` 为 `GPL-3.0-or-later`。许可证正文和版权声明位于仓库根目录。[LICENSE](LICENSE) · [NOTICE](NOTICE)
