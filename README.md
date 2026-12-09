# OKX 新币打新监控（纯 Rust 安卓 APK）

基于纯 Rust（`egui` / `eframe` + `reqwest (rustls)` + `cargo-apk2`）构建的轻量安卓应用，针对中国内地网络环境做了**镜像站优先 + Cloudflare Workers 中转兜底 + WAF 防刷拦截**双线路架构，并通过 GitHub Actions 自动编译可安装的 `arm64-v8a` APK。

## 架构与网络设计

- **主数据源（速度优先）**：直连 OKX 镜像站 `https://www.ouchyi.support`，在中国内地网络下响应最快。
- **备用中转（稳定性兜底）**：当镜像站超时、不可达或解析为空时，自动切换至部署在 `https://okx-relay.xkmcr.indevs.in` 的 Cloudflare Worker 中转 `https://www.okx.com` 官方公开路径。
- **Cloudflare WAF 防扫额度保护**：
  - Worker 已关闭默认 `*.workers.dev` 入口，仅通过自定义域名 `okx-relay.xkmcr.indevs.in` 暴露。
  - Zone 级 WAF Custom Rule 在请求到达 Worker 之前校验自定义请求头 `x-okx-relay-key`，未携带正确密钥的扫描器请求直接返回 `403` 拦截，不消耗 Workers 免费额度；Worker 内部同时做了二次校验。
  - 密钥保存在 GitHub Actions Encrypted Secrets（`OKX_RELAY_KEY`）中，编译阶段通过 `option_env!` 写入二进制，不出现在公开源码里。
- **纯 Rust 零 Gradle 打包**：`eframe`（`android-native-activity` + `glow`）+ `cargo-apk2`，CI 编译时自动嵌入 `wqy-microhei.ttc` 中文字体。

## 获取最新 APK

1. 打开本仓库的 **Actions** 页面。
2. 点击最新的 **Build Android APK (Pure Rust)** 运行记录。
3. 在页面底部 **Artifacts** 中下载 `okx-listing-monitor-apk`，解压即可安装。
