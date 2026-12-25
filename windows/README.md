# Abacus Windows

极轻量、全本地 SQLCipher 4 加密、物理零网络的个人记账桌面应用（Tauri 2 + Rust + Preact/TypeScript/CSS/SVG）。

## 环境要求

- **Rust**：`stable` + `clippy` + `rustfmt` + `x86_64-pc-windows-msvc` target（本机位于 `/Users/mima0000/Documents/develop/rust/`）
- **Node.js / npm**：`node >= 20`（当前 `v24.21.0` / `npm 11.19.0`）
- **Windows 原生打包**：Windows 10/11 + WebView2 运行时 + NSIS（通过 Tauri CLI 或 `scripts/build-windows.ps1` / GitHub Actions 手动触发）

## 标准构建顺序（S01）

`tauri::generate_context!()` 在编译期要求 `../web/dist` 已存在，**必须先构建前端，再构建/测试 Rust 桌面 crate**：

```bash
# 1. 构建并测试前端
npm --prefix web run build
npm --prefix web test

# 2. 格式、静态门禁、单测与 Clippy
cargo fmt --all -- --check
python3 scripts/check-invariants.py --root .
python3 scripts/check-invariants.py --self-test
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace

# 3. 交叉编译核心内核检查（macOS 宿主）
cargo check --locked -p abacus-core --target x86_64-pc-windows-msvc
```

> 若使用独立目录的 Rust 工具链，请显式传入 `RUSTUP_HOME=/Users/mima0000/Documents/develop/rust/rustup`、`CARGO_HOME=/Users/mima0000/Documents/develop/rust/cargo`，并将 `$CARGO_HOME/bin` 加入 `PATH`。

## Windows 打包双轨流程

- **Windows 本机一键打包**：运行 `pwsh scripts/build-windows.ps1`（执行完整门禁 → Release 构建 → 生成 NSIS 安装包与绿色便携 ZIP → 强制断言全部体积硬上限与输出 SHA-256）。
- **GitHub Actions 手动打包**：在 Actions 页面手动触发 `build-windows.yml`（`workflow_dispatch`，绝不自动联网运行）。

## 发布量化硬上限

| 指标 | 硬上限 |
| --- | --- |
| Windows NSIS 安装包（`x86_64`） | `<= 8.0 MB` |
| 主程序 `abacus.exe` | `<= 12.0 MB` |
| 安装后应用自身占盘 | `<= 18.0 MB` |
| 前端未压缩总构建产物（`web/dist`） | `<= 300 KB` |
| 冷启动内存（Rust 核心 / 含 WebView2 总计） | `<= 25 MB` / `<= 110 MB` |
| 静态闲置 CPU / 后台服务 / 网络外连 | `< 0.5%` / `0` / `0` |
