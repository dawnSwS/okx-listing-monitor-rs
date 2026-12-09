# OKX 新币打新监控（纯 Rust 安卓 APK）

基于纯 Rust（`egui` / `eframe` + `reqwest (rustls)` + `cargo-apk2`）构建的轻量安卓应用，无需 Gradle / Kotlin 工程，通过 GitHub Actions 自动编译并产出可安装的 `arm64-v8a` APK。

## 架构决策

- **UI 与打包**：`eframe`（`android-native-activity` + `glow`）搭配 `cargo-apk2`，纯 Rust 源码直出 APK；CI 构建时自动内嵌 `wqy-microhei.ttc` 中文字体，解决原生 GPU 渲染中文缺字问题。
- **数据来源**：跳过存在分类阉割的官方 API，直接抓取 OKX 帮助中心公开路径：
  - 新币上线：`https://www.okx.com/zh-hans/help/section/announcements-new-listings`
  - Jumpstart 打新：`https://www.okx.com/zh-hans/help/section/announcements-jumpstart`
  - 最新公告：`https://www.okx.com/zh-hans/help/section/announcements-latest-announcements`
- **解析与容错**：优先提取 SSR 内嵌 JSON（`appState` / `__NEXT_DATA__`），失败时自动回退到 HTML 链接解析；内置地域跳转检测，若当前网络被重定向至 `/en-us/` 会在顶部提示切换节点。
- **TLS 与网络**：使用 `reqwest` + `rustls-tls`（内置 Mozilla 根证书），零 OpenSSL 交叉编译依赖。

## 获取编译好的 APK

1. 打开本仓库的 **Actions** 页面。
2. 点击最新的 **Build Android APK (Pure Rust)** 运行记录。
3. 在页面底部的 **Artifacts** 中下载 `okx-listing-monitor-apk`，解压即可安装到安卓手机。
