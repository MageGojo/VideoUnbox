# VideoUnbox

VideoUnbox 是一个使用 **Rust + GPUI + GPUI Component** 构建的现代化桌面视频解析工具，界面风格参考 Zed / Raycast，主打：

- 极简深色 UI
- 异步视频解析
- API Key 会话配置
- 一键复制无水印下载地址
- 支持菜单栏与自定义标题栏
- 已把微信视频号抓包/下载核心链路迁入 Rust，可在设置页直接启动 / 停止 / 打开配置 / 打开日志 / 查看 Channels 数据
- 详细链路文档见：`/Users/magegojo/Demo/VideoUnbox/docs/WX_CHANNELS_PIPELINE.md`

## 截图预览

![App Home](./docs/screenshots/app-home.png)

![App Icon](./docs/screenshots/app-icon.png)

## 功能特性

- 粘贴视频分享 URL 后调用 `https://v1.apizero.cn/videoparse`
- 自动从一整段粘贴文本中提取第一个链接
- 展示：
  - 视频标题
  - 封面图 URL
  - 音频 URL
  - 无水印视频 URL
  - 多码率 `video_list`
  - 作者 / 播放 / 点赞 / 发布时间等统计信息
- 如果接口提示需要登录，支持跳转登录页
- 点击 Copy 按钮即可复制下载地址到剪贴板
- 内置菜单栏：Settings / Edit / Quit

## 技术栈

- Rust
- [GPUI](https://github.com/zed-industries/zed)
- [GPUI Component](https://github.com/longbridge/gpui-component)
- reqwest
- serde / serde_json
- winreg（Windows 代理配置）

## 项目结构

```text
src/
├── api.rs         # 解析接口封装
├── app_view.rs    # 核心 UI / 状态管理 / 菜单栏
├── main.rs        # 程序入口
├── models.rs      # API 响应模型
├── settings.rs    # Key 设置管理
└── wx_backend.rs  # Rust 版微信视频号后端（配置 / API / 解密 / 下载任务）

```

## 运行

> GPUI 仍在快速迭代，建议使用较新的稳定 Rust，并确保 macOS 已安装 Xcode / Command Line Tools。

```bash
cargo run
```

## Windows 专项优化

- 启动 / 停止后端改为后台线程，避免窗口“未响应”
- Windows 不再挂原生菜单栏，减少意外弹窗
- 设置页与主窗口切换到 `Microsoft YaHei`
- 使用注册表 PAC 自动代理，无需依赖第三方代理软件
- 支持一键提权安装根证书
- Windows 链接栈提升到 16MB，缓解深层 UI 渲染栈溢出

## 微信视频号下载器 Rust 化集成

- 当前实际运行的是 **Rust 原生内嵌后端**
- 运行时目录：`~/Library/Application Support/VideoUnbox/wx_channels_download`
- 在应用 **设置** 页可以：
  - 启动 / 停止 Rust 后端
  - 打开 `config.yaml`
  - 打开后端日志与 API 状态页
  - 打开证书文件 / 下载证书
  - 查看 Channels 独立页面

### 当前已迁移的核心能力

- YAML 配置读写
- `/api/status`
- `/api/task/create2`
- `/api/task/list`
- `/api/task/profile`
- `/api/task/start|pause|resume|delete|clear`
- `/api/file`
- `/file`
- `/play`


### 新增抓包接口

- `/api/proxy/cert`：下载/导出本地 MITM 根证书
- `/api/capture/list?limit=50`：查看最近抓包 JSON
- `/api/capture/latest`：查看最近一条抓包
- `/api/capture/clear`：清空抓包记录
- `/api/channels/capture/list?limit=50`：查看已归一化的 channels 抓包
- `/api/channels/contact/search/latest`
- `/api/channels/contact/feed/list/latest`
- `/api/channels/live/replay/list/latest`
- `/api/channels/interactioned/list/latest`
- `/api/channels/feed/profile/latest`

### 说明

- 当前不再依赖本机 Go 工具链即可运行上述 Rust 后端
- `127.0.0.1:2023` 现在是 Rust MITM 代理端口
- 首次启动会生成本地根证书：
  - `~/Library/Application Support/VideoUnbox/wx_channels_download/mitm_ca.cer`
  - `~/Library/Application Support/VideoUnbox/wx_channels_download/mitm_ca.key`
- 不自动安装根证书，但会在启动后**自动强制覆盖系统 PAC 代理**
- 需要手动把 `mitm_ca.cer` 导入并信任到本机后，微信经由该代理的 HTTPS 流量才能被解包为 JSON
- 当前 PAC 会把 `channels.weixin.qq.com`、`res.wx.qq.com`、`finder.video.qq.com`、`*.video.qq.com` 等视频号相关流量导到 `127.0.0.1:2023`
- 停止后端后不会自动关闭系统代理，请提醒用户手动关闭；如果想减少授权弹窗，建议以管理员身份启动应用
- 设置页已内置安装证书与代理说明
- 当前已经包含页面注入、运行时 JS patch、抓包 JSON 归一化、首页展示、多清晰度下载、下载完成后按 `key` 自动解密
- 注入 / 归一化 / 解密细节见：
  - `/Users/magegojo/Demo/VideoUnbox/docs/WX_CHANNELS_PIPELINE.md`

## 后续可扩展方向

- 本地持久化设置（如 `confy` / `directories`）
- 历史记录面板
- 远程封面图片预览
- 下载任务管理器
- Toast / Sheet / Dialog 的进一步交互细化
- GitHub Actions 自动构建 Windows ZIP / macOS DMG

## 鸣谢与说明

- 本项目为独立实现与整理。
- 在功能链路与工程拆分思路上，参考并感谢开源项目：
  - [ltaoo/wx_channels_download](https://github.com/ltaoo/wx_channels_download)
- 在开发过程中的代码整理、文档补充、打包与发布流程推进中，感谢 Codex 提供的辅助。
- 项目当前公开署名：**山海云端**

如有署名、引用或版权相关问题，欢迎通过 GitHub Issue 联系，我会及时处理。

## License

MIT
