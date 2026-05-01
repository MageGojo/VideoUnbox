# 微信视频号抓取 / 注入 / 解密链路说明

本文档只描述当前项目里**已经落地**的 Rust 版微信视频号链路，重点说明两件事：

1. 页面 / 接口数据是怎么被注入、抓到并归一化的
2. 视频文件下载后是怎么按 `key` 自动解密的

---

## 1. 总体结构

核心文件：

- `/Users/magegojo/Demo/VideoUnbox/src/wx_backend.rs`
- `/Users/magegojo/Demo/VideoUnbox/src/app_view.rs`

运行时角色：

- `127.0.0.1:2022`：本地 API 服务
- `127.0.0.1:2023`：本地 MITM 代理

基本流程：

1. 启动 Rust 后端
2. 手动信任 `mitm_ca.cer`
3. 程序自动把系统 PAC 代理切到本地 `127.0.0.1:2023`
4. 代理拦截 `channels.weixin.qq.com` / `res.wx.qq.com` / `finder.video.qq.com` / `*.video.qq.com`
5. 对 HTML 注入脚本、对运行时 JS 打补丁
6. 前端把 feed/profile/capture 数据回传到本地 `/__wx_channels_api/*`
7. 后端归一化成 `NormalizedChannelsCapture`
8. 首页直接读取并展示
9. 首页视频下载会展开 `original + spec.fileFormat` 多个清晰度版本
10. 下载完成后按视频号 `key` + `enc_len` 自动解密文件

---

## 2. 代理拦截范围

Host 白名单在：

- `/Users/magegojo/Demo/VideoUnbox/src/wx_backend.rs`
- `should_capture_host`

当前会拦截：

- `channels.weixin.qq.com`
- `res.wx.qq.com`
- `localapi.weixin.qq.com`
- `remoteapi.weixin.qq.com`
- `official.weixin.qq.com`

其中：

- `channels.weixin.qq.com`：主要做 HTML 注入
- `res.wx.qq.com`：主要做运行时 JS patch

而视频流类资源走旁路：

- `finder.video.qq.com`
- `*.video.qq.com`

对应逻辑在：

- `/Users/magegojo/Demo/VideoUnbox/src/wx_backend.rs`
- `is_passthrough_media_response`

也就是：

- 页面和接口抓
- 大文件媒体流尽量直通，不在这里做内容重写

---

## 3. HTML 注入链路

注入脚本常量在：

- `/Users/magegojo/Demo/VideoUnbox/src/wx_backend.rs`
- `MINIMAL_CHANNELS_INJECT_SCRIPT`

HTML 注入入口在：

- `/Users/magegojo/Demo/VideoUnbox/src/wx_backend.rs`
- `inject_minimal_script_into_html`

做了几件事：

1. 给页面塞一个只注入一次的标记：
   - `window.__videounbox_capture_installed__`
2. 注入 `postJson`
3. 把页面内采集到的数据 POST 回本地：
   - `/__wx_channels_api/capture`
   - `/__wx_channels_api/profile`
   - `/__wx_channels_api/error`
4. 在前端建立一个简单事件总线：
   - `WXU.emit(...)`

前端脚本里定义了这些关键事件：

- `PCFlowLoaded`
- `RecommendFeedsLoaded`
- `InteractionedFeedsLoaded`
- `LiveUserFeedsLoaded`
- `UserFeedsLoaded`
- `FeedProfileLoaded`
- `LiveProfileLoaded`
- `JoinLive`

作用很直接：

- 页面里有数据一出来，就立刻发回本地后端

---

## 4. 运行时 JS patch 链路

入口在：

- `/Users/magegojo/Demo/VideoUnbox/src/wx_backend.rs`
- `patch_res_wx_runtime_js`

这个 patch 主要针对 `res.wx.qq.com` 下发的运行时代码，把原始函数包一层，在原函数返回后追加：

- `WXU.emit(...)`

例如：

- `finderInit` → `WXU.emit(WXU.Events.Init, ...)`
- `finderPcFlow` → `WXU.emit(WXU.Events.PCFlowLoaded, ...)`
- `finderGetRecommend` → `WXU.emit(WXU.Events.RecommendFeedsLoaded, ...)`

这一步的目的不是篡改业务结果，而是：

- 在页面原本拿到数据的那个时刻
- 把结构化数据顺手抄送到本地

---

## 5. 本地注入回传接口

后端在代理请求阶段直接处理这些本地回传路径：

- `/__wx_channels_api/capture`
- `/__wx_channels_api/profile`
- `/__wx_channels_api/tip`
- `/__wx_channels_api/error`

代码位置：

- `/Users/magegojo/Demo/VideoUnbox/src/wx_backend.rs`
- `CaptureProxyHandler::handle_request`

两个核心入口：

### 5.1 capture

函数：

- `add_injected_capture`

作用：

- 把前端主动上报的 URL / method / request_body / response_body 转成 `CaptureRecord`
- 尝试把 `response_body` 解析成 JSON
- 再提取出更有价值的业务字段

### 5.2 profile

函数：

- `add_injected_profile`

作用：

- 直接接收 `InjectedChannelMediaProfile`
- 这是下载链路最关键的结构之一
- 里面通常已经带了：
  - `id`
  - `nonce_id`
  - `title`
  - `url`
  - `cover_url`
  - `key`
  - `spec`
  - `files`

---

## 6. 归一化链路

抓到原始 `CaptureRecord` 后，会继续走：

- `normalize_capture`
- `classify_capture_kind`
- `normalize_capture_payload`

代码位置：

- `/Users/magegojo/Demo/VideoUnbox/src/wx_backend.rs`

### 6.1 分类

当前会归类为这些 kind：

- `contact_search`
- `api_loaded`
- `utils_loaded`
- `init`
- `pc_flow`
- `recommend_feed_list`
- `contact_feed_list`
- `live_replay_list`
- `interactioned_feed_list`
- `feed_profile`
- `live_profile`
- `join_live`

### 6.2 标准输出

最终统一成：

- `NormalizedChannelsCapture`

它带：

- `kind`
- `capture_id`
- `ts`
- `host`
- `path`
- `query`
- `request`
- `data`

这就是首页和 API 最终消费的结构。

---

## 7. 首页展示链路

首页视频号区入口在：

- `/Users/magegojo/Demo/VideoUnbox/src/app_view.rs`
- `render_wx_channels_result`

逻辑：

1. 调 `wx_backend::list_channels_captures(60)`
2. 只取：
   - `feed_profile`
   - `live_profile`
3. 每条 capture 再调：
   - `wx_backend::channel_download_assets(capture)`
4. 转成首页卡片和下载行

特点：

- 不是只拿最新一条
- 是把最近抓到的可展示视频号内容批量展示

---

## 8. 下载资源生成链路

入口：

- `/Users/magegojo/Demo/VideoUnbox/src/wx_backend.rs`
- `channel_download_assets`
- `download_assets_from_value`

它会把 `InjectedChannelMediaProfile` 展开成多个 `WxDownloadAsset`：

- `media`
- `live`
- `picture`
- `cover`

### 8.1 文件名来源

文件名组合来源：

- 标题
- `id`
- `nonce_id`
- 索引 / 扩展名

会经过：

- `truncate_string_bytes`
- `sanitize_file_name`

这里之前有过一个 UTF-8 截断崩溃，现已修成先找字符边界再截断。

### 8.2 解密参数怎么挂进去

视频资源会带：

- `decrypt_key: profile.key.parse::<u64>().ok()`
- `enc_len: DEFAULT_ENC_LEN`

默认：

- `DEFAULT_ENC_LEN = 131072`

也就是前 `128 KB` 按视频号规则解密。

---

## 9. 下载完成后的自动解密

UI 下载完成后会触发：

- `/Users/magegojo/Demo/VideoUnbox/src/app_view.rs`
- `DownloadEvent::Completed`

这里会判断当前下载项有没有：

- `decrypt_key`

如果有，就调用：

- `wx_backend::decrypt_download_file(&path, key, enc_len)`

也就是：

- 下载完成
- 原地解密
- 再把状态标记为完成

---

## 10. 解密算法实现

入口：

- `/Users/magegojo/Demo/VideoUnbox/src/wx_backend.rs`
- `decrypt_download_file`
- `decrypt_file`
- `decrypt_in_place`

实现要点：

1. 整个文件读入内存
2. 如果文件长度小于 `enc_len`，直接返回，不解
3. 用 `Isaac64::new(key)` 初始化 PRNG
4. 取随机流按 8 字节分块
5. 只对前 `enc_len` 字节执行 XOR
6. 写回原文件

即：

- 算法：`ISAAC64`
- 模式：前 `enc_len` 字节 XOR 解密
- key：视频号 profile 里的 `key`

这就是当前项目里“按 key 自动解密”的完整落地方式。

---

## 11. 证书与代理前提

当前项目**不会**自动：

- 安装根证书
- 接管第三方代理客户端

所以要让注入生效，前提仍然是：

1. 启动 Rust 后端
2. 信任：
   - `~/Library/Application Support/VideoUnbox/wx_channels_download/mitm_ca.cer`
3. 程序会自动把系统 PAC 代理切到：
   - `127.0.0.1:2023`
4. 停止后端后不会自动关闭代理，需要用户手动关闭；如果不想频繁输入密码，建议以管理员身份启动应用

证书下载接口：

- `http://127.0.0.1:2022/api/proxy/cert`

---

## 12. 调试建议

如果注入没生效，先看这些日志关键字：

- `should_intercept ... matched=true`
- `injected channels html`
- `patched runtime js`
- `injected capture accepted`
- `injected profile accepted`
- `proxy response ... normalized=feed_profile`

只要这些关键点能串起来，后面的首页展示和自动解密才会成立。

---

## 13. 结论

当前 Rust 版链路已经具备：

- 本地 MITM 抓包
- 页面 HTML 注入
- 运行时 JS patch
- 前端事件回传
- 后端归一化
- 首页展示
- 下载完成后按 `key` 自动解密

其中真正最关键的两段是：

1. **注入链路**
   - `channels.weixin.qq.com` HTML 注入
   - `res.wx.qq.com` JS patch
   - `/__wx_channels_api/*` 回传

2. **解密链路**
   - `InjectedChannelMediaProfile.key`
   - `DEFAULT_ENC_LEN`
   - `Isaac64 + XOR`

如果后续要继续扩展，优先看的就是这两个链路。
