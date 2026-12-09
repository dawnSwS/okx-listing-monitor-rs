# OKX 新币打新监控（纯 Rust 安卓 APK）

基于纯 Rust（`egui` / `eframe` + `reqwest (rustls)` + `cargo-apk2`）构建的轻量安卓应用，全程通过 WAF 保护的 Cloudflare Workers 中转抓取 OKX 公开公告，自动解析详细上市时间并屏蔽已上市项目。

## 架构特点

- **单一稳定中转**：统一走 `https://okx-relay.xkmcr.indevs.in`（Cloudflare Workers）中转 `https://www.okx.com` 公开路径，免去失效镜像站超时。
- **Cloudflare WAF 保护**：已关闭 `*.workers.dev` 入口，WAF Custom Rule 在请求进入 Worker 前校验 `x-okx-relay-key` 请求头，拦截扫描器保护免费额度；密钥通过 GitHub Actions Secrets 注入编译。
- **详细上市时间解析与屏蔽**：自动解析新币与 Jumpstart 正文中的开盘/上线时间，待上市项目置顶并实时倒计时，已上市项目默认屏蔽；支持按近 3 天 / 7 天 / 30 天 / 全部及「屏蔽无开盘时间」一键过滤。
- **最新依赖与纯 Rust 打包**：`Cargo.toml` 全部采用 `*` 最新依赖版本，通过 Clippy 检查并由 GitHub Actions 自动编译可安装 `arm64-v8a` APK。
