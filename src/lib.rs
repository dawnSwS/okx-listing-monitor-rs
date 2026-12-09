#![allow(clippy::wildcard_dependencies)]

pub mod app;
pub mod fetcher;

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("okx_monitor"),
    );

    log::info!("Starting OKX Listing Monitor (pure Rust Android)");

    let options = eframe::NativeOptions {
        android_app: Some(app),
        ..Default::default()
    };

    if let Err(err) = eframe::run_native(
        "OKX 新币监控",
        options,
        Box::new(|cc| Ok(Box::new(app::OkxMonitorApp::new(cc)))),
    ) {
        log::error!("eframe exited with error: {err:?}");
    }
}
