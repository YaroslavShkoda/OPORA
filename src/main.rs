#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assistant;
mod terminal;
mod theme;

use eframe::egui;

/// Intel-драйвер Vulkan на Windows-машине (igvk64.dll 30.0.101.1003) падает с
/// access violation при инициализации wgpu, поэтому там Vulkan отключён явно.
/// На Linux ограничение не нужно: wgpu сам выбирает доступный бэкенд.
fn wgpu_options() -> eframe::WgpuConfiguration {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut config = eframe::WgpuConfiguration::default();
    #[cfg(windows)]
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup {
        setup.instance_descriptor.backends = eframe::wgpu::Backends::DX12;
    }
    config
}

fn main() -> anyhow::Result<()> {
    let conn = opora::db::open_default()?;

    // Разворот на весь экран делает App: на скрытом окне with_maximized
    // уводит окно за экран, поэтому здесь только стартовый размер.
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size([900.0, 640.0])
        .with_min_inner_size([720.0, 520.0])
        .with_title("OPORA");
    // На Linux заголовок рисует GNOME и не даёт его перекрасить, поэтому окно
    // идёт без декораций, а шапку в цвет темы рисует title_bar в app.rs.
    #[cfg(not(windows))]
    let viewport = viewport.with_decorations(false);

    let options = eframe::NativeOptions {
        viewport,
        wgpu_options: wgpu_options(),
        ..Default::default()
    };

    eframe::run_native(
        "OPORA",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(conn, &cc.egui_ctx)))),
    )?;
    Ok(())
}
