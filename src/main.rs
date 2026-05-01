#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
#![allow(unexpected_cfgs)]

mod api;
mod app_view;
mod downloader;
mod history_db;
mod macos_bridge;
mod models;
mod platform;
mod settings;
mod wx_backend;

#[cfg(target_os = "windows")]
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let message = format!("VideoUnbox 启动失败：\n\n{info}");
        let escaped = message.replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName PresentationFramework; [System.Windows.MessageBox]::Show('{escaped}', 'VideoUnbox') | Out-Null"
        );
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .spawn();
    }));
}

#[cfg(not(target_os = "windows"))]
fn install_panic_hook() {}

fn main() {
    install_panic_hook();

    let app = gpui_platform::application().with_assets(gpui_component_assets::Assets);
    app.on_reopen(|cx| {
        app_view::handle_reopen(cx);
    });

    app.run(|cx| {
        gpui_component::init(cx);
        cx.defer(|_| macos_bridge::install());
        app_view::open_main_window(cx);
    });
}
