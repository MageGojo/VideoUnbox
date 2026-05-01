# GitHub 上传准备说明

## 已整理内容

- 已补齐 Windows 专项兼容代码：
  - 后端启动/停止改为后台线程，避免 UI 假死
  - Windows 代理改为注册表 PAC 管理
  - Windows 根证书支持一键安装
  - Windows 根窗口字体切换为 `Microsoft YaHei`
  - Windows 不再渲染原生菜单栏，减少异常弹窗
  - Windows 链接栈提升到 16MB，降低设置页栈溢出风险
- 已补充截图资源：
  - `docs/screenshots/app-home.png`
  - `docs/screenshots/app-icon.png`
- 已补充 Git 仓库忽略规则：
  - `.gitignore`

## 推荐上传内容

根目录建议保留：

- `src/`
- `assets/`
- `scripts/`
- `docs/`
- `Cargo.toml`
- `Cargo.lock`
- `README.md`
- `BUILD_WINDOWS.md`
- `build.rs`
- `.gitignore`

## 不建议上传

- `target/`
- `dist/`
- 本机运行日志
- 运行时证书与缓存目录

## 推荐 Git 操作

```bash
git init -b main
git add .
git commit -m "feat: optimize windows build and backend workflow"
```

## GitHub 仓库描述建议

```text
A Rust + GPUI desktop toolkit for link extraction, download orchestration and Windows/macOS packaging.
```

## README 建议重点

1. 首页截图
2. Windows 专项优化说明
3. macOS / Windows 构建步骤
4. 下载、证书、代理说明
