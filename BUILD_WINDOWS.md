# Windows 编译与打包

## 1. 编译
在 Windows PowerShell 中执行：

```powershell
cargo build --release
```

产物：

```text
target\release\videounbox.exe
```

> 已内置 Windows 专项优化：后台启动/停止后端、跳过原生菜单、`Microsoft YaHei` 字体、注册表 PAC 代理、16MB 栈大小。

## 2. 轻量打包
只打包运行必需文件：

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\package_windows.ps1
```

产物：

```text
dist\windows\VideoUnbox-windows-x64.zip
```

ZIP 内默认仅包含：

- `VideoUnbox.exe`
- `README.md`（若存在）

## 3. 体积优化说明
当前 `Cargo.toml` 已启用：

- `opt-level = "z"`
- `lto = true`
- `codegen-units = 1`
- `panic = "abort"`
- `strip = "symbols"`

这已经是偏小体积的 release 配置。

## 4. 额外建议
如果你在 Windows 上还想进一步减小体积，可以尝试：

```powershell
rustup target add x86_64-pc-windows-msvc
cargo build --release --target x86_64-pc-windows-msvc
```

如果后面需要安装包而不是 ZIP，再补：

- WiX / MSI
- Inno Setup
- NSIS

## 5. 上传到 GitHub 前建议

- 保留源码、`assets/`、`docs/`、`scripts/`
- 不要提交 `target/`、`dist/`
- 可直接参考 `docs/GITHUB_UPLOAD.md`
