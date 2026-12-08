# 云端 TTS 接口与 Provider 协议设计

这份文档按**端点**记录覆盖范围。同一厂商的短句、长文本和实时接口可能使用三套协议。程序按执行器实际注册的能力校验工作流，文末记录样例验证与真实厂商联调状态。

## 已核对的厂商端点

| 云端服务 | 认证、请求与音频交付 | 对应的实施范围 |
| --- | --- | --- |
| OpenAI Speech | Bearer 认证。向 `/v1/audio/speech` POST JSON，正文含 `model`、`input`、`voice`。直接接收音频字节。还提供按模型区分的 `stream_format` 选项，包括 SSE。[接口](https://developers.openai.com/api/reference/resources/audio/subresources/speech/methods/create) | 首版内置默认配置。按模型声明可调参数和返回方式。 |
| 硅基流动 | 官方示例通过 OpenAI 兼容的 `/v1/audio/speech` 合成，模型及音色标识采用服务商约定。[中文云端 TTS](https://api-docs.siliconflow.cn/docs/userguide/capabilities/text-to-speech) | 首版用来核对自定义根地址、厂商模型和音色值。 |
| ElevenLabs | `xi-api-key` 请求头。音色在 `/v1/text-to-speech/{voice_id}` 路径中，`output_format` 在查询中，文本和 `voice_settings` 在 JSON 中。HTTP 返回音频。实时端点通过 WSS 发送多条 JSON 消息，响应 JSON 可携带 Base64 音频。[HTTP](https://elevenlabs.io/docs/api-reference/text-to-speech/convert) · [WSS](https://elevenlabs.io/docs/api-reference/text-to-speech/v-1-text-to-speech-voice-id-stream-input) | 首版 HTTP、JSON 消息式 WebSocket。 |
| Cartesia Sonic | 请求同时使用 Bearer 认证和 `Cartesia-Version` 版本头。JSON 包含 `model_id`、`transcript`、`voice` 和 `output_format`。字节流、SSE 和 WebSocket 采用各自的端点。[Bytes](https://docs.cartesia.ai/api-reference/tts/bytes) · [SSE](https://docs.cartesia.ai/api-reference/tts/sse) · [WebSocket](https://docs.cartesia.ai/api-reference/tts/websocket) | 首版按接口版本固定请求头，用独立端点配置区分返回形式。 |
| Azure Speech | 区域端点接受订阅密钥或访问令牌，SSML 放入 `application/ssml+xml` 正文，输出编码用 `X-Microsoft-OutputFormat` 请求头指定。批量端点用 PUT 创建指定 ID 的任务，GET 查询，最后从 `outputs.result` 下载含音频和摘要的 ZIP。[短句 REST](https://learn.microsoft.com/en-us/azure/ai-services/speech-service/rest-text-to-speech) · [批量合成](https://learn.microsoft.com/en-us/azure/ai-services/speech-service/batch-synthesis) | 首版 SSML、异步轮询和归档取件。 |
| IBM Watson Text to Speech | 云端实例可使用 HTTP Basic 传入用户名 `apikey` 和该实例的密钥。合成时通过查询参数传音色，通过 `Accept` 选取音频格式，文本可以放在 POST 的 JSON 正文中。[IBM 合成请求示例](https://cloud.ibm.com/docs/apis/text-to-speech?language=curl) | 首版 Basic 认证、查询参数、响应内容协商。 |
| Google Cloud TTS | REST 示例采用 OAuth 访问令牌，JSON 接受 `input.text` 或 `input.ssml`、`voice`、`audioConfig`，从 `audioContent` 取 Base64。长音频使用长时间运行的操作并写入 `gs://`。双向流式 RPC 第一条消息传配置，后续传文本。[REST](https://docs.cloud.google.com/text-to-speech/docs/reference/rest/v1/text/synthesize) · [长音频](https://docs.cloud.google.com/text-to-speech/docs/create-audio-text-long-audio-synthesis) · [流式 RPC](https://docs.cloud.google.com/text-to-speech/docs/create-audio-text-streaming) | 首版 REST 与 OAuth。Cloud Storage 取件和 gRPC/Protobuf 双向流列入专用扩展。 |
| Google Gemini TTS | `generateContent` 也可以用作语音引擎。请求指定 `responseModalities: ["AUDIO"]` 和 `speechConfig`，多角色对话可映射说话人与音色。按音频部分的 MIME 和 `inlineData.data` 提取 Base64 音频。同一协议的生成器文本连接读取文本部分。[Google 语音生成示例](https://docs.cloud.google.com/gemini-enterprise-agent-platform/models/text-to-speech/overview?hl=en) | 首版按 TTS 的结构化请求和音频提取规则表达。多角色参数仅在所选配置开放时显示。 |
| Amazon Polly | 区域端点用 AWS SigV4 签名。同步 JSON 正文含 `Text`、`TextType`、`VoiceId`、`OutputFormat`，响应为音频流。Speech Marks 的 JSON 是标注。长文本任务交付到 S3。双向合成使用 HTTP/2 事件流。[同步](https://docs.aws.amazon.com/polly/latest/APIReference/API_SynthesizeSpeech.html) · [签名](https://docs.aws.amazon.com/IAM/latest/UserGuide/reference_sigv.html) · [异步](https://docs.aws.amazon.com/polly/latest/APIReference/API_StartSpeechSynthesisTask.html) · [双向流](https://docs.aws.amazon.com/polly/latest/dg/bidirectional-streaming.html) | 首版同步合成和原生 SigV4 签名。S3 取件和 AWS 事件流列入专用扩展。 |
| MiniMax | Bearer 加嵌套 JSON。同步响应先读 `base_resp.status_code`，再取 `data.audio`，按请求选择 hex 或下载地址。长文本可先用 multipart 上传文件取得 ID，再提交、查询和取件。WebSocket 端点以 JSON 事件传输，音频字段用 hex。[同步](https://platform.minimax.io/docs/api-reference/speech-t2a-http) · [异步上传与取件](https://platform.minimax.io/docs/guides/speech-t2a-async) · [WSS](https://platform.minimax.io/docs/api-reference/speech-t2a-websocket) | 首版同步、异步和 JSON 事件，示例见下文。 |
| 阿里云百炼 | Qwen TTS 经 Bearer 认证接收嵌套 JSON，同步结果返回音频 URL。设置 `X-DashScope-SSE` 可接收 Base64 增量，末事件可另含完整音频 URL。CosyVoice 的 WSS 使用 JSON 任务控制消息和独立的二进制音频消息。[Qwen HTTP/SSE](https://www.alibabacloud.com/help/en/model-studio/qwen-audio-tts-http-api) · [CosyVoice 会话](https://www.alibabacloud.com/help/en/model-studio/cosyvoice-client-events) | 首版同时验证 SSE 增量和 WSS 控制消息与音频交错的情况。 |
| 火山引擎豆包语音 V3 | HTTP 单向流在分块响应中传送 JSON，另有 SSE 端点。新鉴权示例使用 `X-Api-Key` 和 `X-Api-Resource-Id`，应按文档版本选取整套请求头。双向 WebSocket 还有私有二进制协议头和事件。[HTTP Chunked/SSE](https://docs.volcengine.com/docs/doubao-voice/http-chunked-sse-unidirectional-streaming-v3?lang=en) · [V3 WebSocket 协议](https://docs.volcengine.com/docs/doubao-voice/websocket-bidirectional-streaming-v3?lang=zh) · [新版鉴权示例](https://docs.volcengine.com/docs/doubao-voice/bidirectional-streaming-text-to-speech-websocket?lang=zh) | 首版针对 HTTP/SSE 端点核对 JSON 消息边界。V3 专有 WebSocket 帧列入 Rust 扩展。 |
| 腾讯云 TTS | 云 API 使用 TC3-HMAC-SHA256 签名和 `X-TC-Action`、`X-TC-Version` 等头。基础合成的 `TextToVoice` 用 JSON 传参，读取 `Response.Audio` 的 Base64。长文本创建任务后通过对应查询接口取得结果。[基础合成](https://cloud.tencent.com/document/product/1073/37995) · [TC3 签名](https://cloud.tencent.com/document/api/213/30654) · [创建长文本任务](https://cloud.tencent.com/document/api/1073/57373) · [查询结果](https://cloud.tencent.com/document/api/1073/57372) | 首版原生 TC3 签名、同步 JSON 和长文本轮询。 |
| 百度短文本合成 | `text2audio` 可用 GET 查询参数或 POST 的 `application/x-www-form-urlencoded` 表单。凭据字段 `tok` 填访问令牌，`tex` 按接口规则编码。成功返回音频，失败可能返回 JSON，HTTP 状态之外还要检查内容类型。[短文本接口](https://ai.baidu.com/ai-doc/SPEECH/mlbxh7xie) | 首版表单、访问令牌、字段级编码、同一端点的音频与错误分支。 |
| 讯飞在线语音合成 | WSS 签名鉴权模式将 `host`、`date`、`authorization` 放入握手查询参数。JSON 消息分 `common`、`business`、`data`，文本按指定字符集编码再转 Base64，按序读取 `data.audio`，由业务状态判断结束。[在线 TTS 协议及签名](https://www.xfyun.cn/doc/tts/online_tts/API.html) | 首版固定实现讯飞签名器，使用通用 WebSocket JSON 会话。 |
| Fish Audio 云 API | `POST /v1/tts`。可使用已托管的音色引用。直接在请求中上传音色样本时，官方说明要求将请求序列化为 MessagePack，返回音频。[官方接口说明](https://github.com/fishaudio/docs/blob/main/api-reference/endpoint/openapi-v1/text-to-speech.mdx) | 首版覆盖使用托管音色的普通请求。需要 MessagePack 字节字段的形式列入编码器扩展。 |

## 生成器可以描述什么

Rust 维护一张有版本的能力表，按认证、传输、正文编码、会话规则和结果解码分别登记。每份 Provider 草稿声明所需能力，并以厂商文档、用户需求和实际可用的能力为输入。补齐材料后能表达的差异以配置解决。遇到专有协议，草稿给出缺少的适配器名称和涉及的端点。

通常省略 `concurrency`，由网络设置控制并发。厂商明确限制同时执行的请求数，或用户指定引擎上限时，填写对应的正整数。调度会同时遵守全局上限和该引擎上限。每分钟调用配额单独由厂商执行。

| 层次 | 首版设计 |
| --- | --- |
| 连接与认证 | 每个阶段声明主机、端点、区域和认证方式。`request.subdomain` 可以指定一个可编辑的 DNS 标签，拼入固定域名前。支持 HTTP Basic、Bearer、自定义头、查询或表单密钥、成组厂商头。独立令牌阶段按文档请求令牌、读取有效期并缓存，适配 OAuth 客户端凭据或由 Google 凭据提供器取得访问令牌。SigV4、TC3、讯飞 HMAC 是命名的 Rust 签名器，处理时间、区域、临时凭据及厂商规定的签名输入。 |
| 请求形状 | 各阶段独立设置方法（GET、POST、PUT，或有文档的取消方法）、路径段、查询键值、请求头、内容类型和接受的响应类型。正文可为空、嵌套 JSON、UTF-8 纯文本、XML/SSML、URL 编码表单，或含文本与文件分段的 multipart。文件部分声明字段名、文件名和 MIME，内容取自本任务已选定的资料。 |
| 参数映射 | 界面可声明文本、整数、小数、开关、单选、多选及结构化对象和数组，附带范围、默认值和适用条件。请求可包含固定值、片段文本、连接设置、用户选项或前一阶段的输出。整个 JSON 节点替换时保留值的类型。查询和表单数组按接口选用重复键或指定的序列化方式。路径段、查询、表单、XML 文本和属性分别转义。可选字段按声明省略，厂商需要预编码时只对指定字段应用。 |
| 长度与音频规格 | Provider 声明文本长度单位及计算位置，例如原文字符数、UTF-8 字节数或带 SSML 标签的正文大小。请求的编码、采样率和声道与响应校验对应。裸 PCM 另需位深、符号及字节序。MP3、WAV 等按实收音频检查。时间戳、词边界、字幕走单独的元数据输出。 |
| 响应判定 | 按 HTTP 状态、内容类型、响应头、JSON 字段和厂商成功码决定下一步。按声明提取原始音频、JSON Base64、JSON hex、文件 ID 或 HTTPS URL。短期签名 URL 按有效期取件，新的下载主机使用它自己的认证策略。ZIP 按任务清单选择允许的条目并限制解包大小。 |
| 工作流状态 | 每个阶段声明输入和输出。前一阶段可以捕获任务 ID、令牌、轮询地址、文件 ID 和结果地址，供后续阶段使用。请求超时、总时限、轮询间隔、重试条件和终态明确记录。任务提交结果未知时，先按已有 ID 或幂等键查询，避免自动重复提交付费合成。 |

### 四种执行方式

1. **同步 HTTP。** 发出一次请求，按声明读取音频字节、结构化响应或后续下载。HTTP 分块传输的字节边界可能切开一个音频帧或 JSON 值，按应用层格式读取。
2. **HTTP 流。** 区分连续音频、SSE、按行分隔的 JSON，以及厂商有明确定界方式的连续 JSON。SSE 先还原完整事件，再解析事件里的 JSON 和音频。区分新增音频、完整汇总、标注、终止及错误。出现最终完整文件时，按配置选择增量拼接或整件替换。
3. **异步任务。** 允许“准备或上传 → 提交 → 轮询 → 取得文件信息 → 下载”。保存厂商任务 ID、提交状态和取件信息。支持按响应头或 JSON 字段取得 ID、区分成功与失败终态、重新获取过期下载地址。S3 和 Cloud Storage 对象由对应云端适配器取件。
4. **WebSocket 会话。** 声明握手认证、可选子协议、启动消息、等待就绪、输入消息、结束输入、接收和终止条件。分别匹配文本控制帧、JSON 内的 Base64/hex、独立音频二进制消息。处理多个输入和输出事件的交错，只有收到厂商定义的完成信号并通过音频校验才登记成功。

### 专用扩展怎样接入

| 扩展 | Rust 适配器的职责与验收 |
| --- | --- |
| Google 双向 gRPC | 使用对应版本的 Protobuf 消息。验证配置先发、文本分多条发送、音频按接收顺序写入，并检查 RPC 最终状态。[Google 流式 RPC 定义](https://docs.cloud.google.com/text-to-speech/docs/reference/rpc/google.cloud.texttospeech.v1) |
| AWS 双向事件流 | 由支持该操作的客户端处理 HTTP/2 事件编码与鉴权。用多段文本核对输出顺序，分别测试正常结束与服务端错误事件。[Polly 双向流](https://docs.aws.amazon.com/polly/latest/dg/bidirectional-streaming.html) |
| 豆包 WSS V3 | 在 WebSocket 消息层之上解析厂商二进制头、事件和会话标识。用厂商样例核对启动、音频、结束和错误四类消息的编码与解码。[V3 帧协议](https://docs.volcengine.com/docs/doubao-voice/websocket-bidirectional-streaming-v3?lang=zh) |
| Fish MessagePack | 为有二进制字段的请求注册编码器。使用文件字节构造厂商示例，对照解包后的字段类型和原始字节，然后试听返回音频。[Fish Audio 请求说明](https://github.com/fishaudio/docs/blob/main/api-reference/endpoint/openapi-v1/text-to-speech.mdx) |
| 云对象取件 | S3 和 Cloud Storage 各自解析桶与对象名，使用对应账号授权下载，校验任务产物。用“任务完成但没有对象读取权限”和重启后成功取件两种样例验收。[Polly 长文本](https://docs.aws.amazon.com/polly/latest/APIReference/API_StartSpeechSynthesisTask.html) · [Google 长音频](https://docs.cloud.google.com/text-to-speech/docs/create-audio-text-long-audio-synthesis) |

扩展完成验收后注册到能力表，生成器即可在草稿中引用它。厂商资料缺关键字段时返回 `needs_more_information` 并指出缺少的样例。端点明确要求当前版本缺少的适配器时返回 `unsupported` 并指出名称。仅向公网回调交付结果、又没有轮询接口的服务，还需要独立的回调接收方式。本机服务默认监听 `127.0.0.1:5555`。

### 业务空间在子域名中的 HTTP 接口

百炼 Qwen-Audio-TTS 的北京端点使用 `https://{WorkspaceId}.cn-beijing.maas.aliyuncs.com/api/v1/services/audio/tts/SpeechSynthesizer`，新加坡使用后缀 `ap-southeast-1.maas.aliyuncs.com`。在生成需求中要求开放业务空间 ID，试听前填写实际值和同地域的 Token。以下是北京端点的 Provider 配置片段。[Qwen-Audio-TTS HTTP API](https://docs.bailian.console.aliyun.com/zh/model-studio/qwen-audio-tts-http-api)

```json
{
  "options": {
    "workspace_id": { "label": "业务空间 ID", "type": "text", "required": true }
  },
  "request": {
    "method": "POST",
    "url": "https://cn-beijing.maas.aliyuncs.com/api/v1/services/audio/tts/SpeechSynthesizer",
    "subdomain": { "$option": "workspace_id" }
  }
}
```

`subdomain` 绑定无条件的文本或字符串单选参数。每次请求只允许填入一个 DNS 标签，程序保留协议、固定域名、端口和路径。试听通过后，填入的子域名选项成为已启用引擎的初始值，制作台仍可覆盖。

官方 HTTP 文档的 `input.text` 未列单次长度上限。Python SDK 文档给出一次性 `synthesize()` 和 `stream()` 的上限为 20,000 字符。生成器按所用接口资料或用户给定值处理长度。省略 `input_limit` 时程序按每段 500 个字符本地切分，相当于 `unit: "character"`、`measure: "segment_text"`、`max_exclusive: 501`。已知包含上限的接口值时，`max_exclusive` 填上限加一。[HTTP 请求参数](https://help.aliyun.com/zh/model-studio/qwen-audio-tts-http-api) · [Python SDK 文本长度](https://docs.bailian.console.aliyun.com/zh/model-studio/qwen-audio-tts-websocket-sdk-python)

### 一份具体的生成结果

下面是与 SVG 相同的 MiniMax 旁白配置示例。音色、语速和输出格式固定，用户只要求在制作台调音调。`$input` 和 `$option` 是类型化的值来源。两个响应路径均从返回 JSON 根节点读取。模型和音色 ID 由所选厂商账号实际可用的值决定。[MiniMax 请求与响应](https://platform.minimax.io/docs/api-reference/speech-t2a-http) · [生成器设计稿](<../UI-Design/DesktopUI/Advanced Engines.light.svg>)

```json
{
  "schema_version": 1,
  "name": "MiniMax 旁白",
  "transport": "http",
  "auth": { "kind": "bearer", "credential_ref": "minimax-tts" },
  "input_limit": { "unit": "character", "measure": "segment_text", "max_exclusive": 10000 },
  "options": {
    "pitch": { "label": "音调", "type": "integer", "min": -12, "max": 12, "default": 0 }
  },
  "request": {
    "method": "POST",
    "url": "https://api.minimax.io/v1/t2a_v2",
    "headers": { "Content-Type": "application/json" },
    "body": {
      "kind": "json",
      "value": {
        "model": "speech-2.8-hd",
        "text": { "$input": "segment_text" },
        "stream": false,
        "output_format": "hex",
        "voice_setting": { "voice_id": "female-shaonv", "speed": 1.0, "pitch": { "$option": "pitch" } },
        "audio_setting": { "format": "mp3" }
      }
    }
  },
  "response": {
    "http_status": [200],
    "success": { "pointer": "/base_resp/status_code", "equals": 0 },
    "error_message": { "pointer": "/base_resp/status_msg" },
    "audio": { "pointer": "/data/audio", "decode": "hex", "format": "mp3" }
  }
}
```

### 验收记录怎么做

| 样本 | 通过条件 |
| --- | --- |
| 路径、查询、表单、SSML、multipart | 用含中文、空格、`&` 和尖括号的短句核对实际发送的 URL、请求头和正文。按文档解码后，厂商收到的文本等于原文。文件字段带正确名称、MIME 和内容。 |
| 签名和令牌 | 对照厂商给定的时间、凭据示例和请求逐字节核对签名，验证临时凭据及令牌过期后的刷新。 |
| 业务响应 | 覆盖 HTTP 200 但业务失败、音频为空、Base64 或 hex 截断、有效 PCM、同一端点交替返回 JSON 错误或音频。 |
| 流和任务 | 将一个 SSE 事件拆到多个读块，将多个事件放入同一块。交错发送 WebSocket 控制消息、音频和最终汇总，核对末尾不重复。轮询中重启、下载 URL 失效后重新取件，都能生成相同的完整章节。 |
| 生成器输出 | 对同一厂商分别要求“只开放音调”和“开放音色、语速”，核对最终参数类型、预览、制作台和实际请求。对缺少响应样本和缺少专有适配器的情况，分别返回需要的材料和能力名称。 |

每个端点分开记录文档版本、样例来源、模型、Provider 版本、验证方式和结果。样例通过后，使用真实凭据完成短句、取件及播放，才标记该端点已联调。

### 当前验收记录

| 验证范围 | 结果 |
| --- | --- |
| OpenAI 兼容语音 | 模拟端点通过 Bearer 认证、带前缀 URL、中文试听、正文修改后的片段复用、两章 MP3 导出与音频范围请求。 |
| 高级 Provider | 模拟文本接口生成只开放音调的工作流。对比了实际请求中的固定音色与可调音调，并验证 JSON 十六进制音频、保存、试听、启用和导出。 |
| 通用请求与传输 | 路径、中文表单、SSML、multipart、分块 SSE、连续 JSON 和交错 WebSocket 消息通过模拟样例。AWS SigV4 通过 AWS 公布的签名向量。[AWS 签名样例](https://docs.aws.amazon.com/AmazonS3/latest/developerguide/sig-v4-header-based-auth.html) |
| 异步任务与取件 | 模拟上传、提交、保存任务 ID、轮询、额外文件查询、ZIP 下载及直接读取取件端点的二进制音频。恢复时凭已有任务 ID 继续取件，跨域下载请求没有携带原接口的认证头。测试覆盖音频已发布但任务尚未登记的中断窗口。 |
| 生成器文本 API | 25 个预设逐一向模拟端点发送请求，核对路径、认证头、模型位置和可见 JSON。覆盖 Chat Completions、Responses、Messages、generateContent、DashScope 文本和多模态、MiniMax 七种格式。独立配置页通过 HTTP 模拟端点验证请求地址、Token 入库与高级模式的启用条件。 |
| 本机发布版 | 验证默认监听与命令行、环境变量优先级。在 Chromium 的桌面和手机尺寸下完成导入、修改正文、调整分章、切换主题、配置文本 API 和返回生成器。 |
| 真实云端联调 | OpenAI 兼容语音服务、ElevenLabs、MiniMax 和 25 个文本预设均待有可用账号、模型和凭据的环境联调。 |

异步定义的 `poll.captures` 可以从完成响应提取文件 ID，`poll.prepare_result` 继续执行取件准备阶段，`poll.result_request` 获取最终响应。取件端点直接返回音频字节时，将 `response.audio.decode` 设为 `raw`。MiniMax 长文本的汉字计数可以使用 `minimax_chinese`。直接下载仍可使用响应中的 HTTPS URL。[MiniMax 长文本合成](https://platform.minimax.io/docs/guides/speech-t2a-async)
