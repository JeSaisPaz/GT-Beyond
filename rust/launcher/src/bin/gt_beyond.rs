//! `gt-beyond`: the launcher window. It only shows what `gtcore` and the launcher library do.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[path = "../ipc/mod.rs"]
mod ipc;

use std::path::{Path, PathBuf};

use gtcore::job::Job;
use ipc::play::GameExe;
use launcher::build::{builder_version, bundled_builder};
use launcher::setup::{SetupState, Stage};
use tauri::{Manager, RunEvent, WebviewUrl, WindowEvent};

fn main() {
    let mut game = GameExe(None);
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            // For a blank window on Linux: WebKit draws on the processor, so it is slower.
            // SAFETY: nothing else runs yet, so no other thread reads the environment.
            Some("--safe-graphics") => unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") },
            // Not for people: the painting of cars starts this program once more for each model of a stranger.
            Some(carpaint::LAY_OUT) => std::process::exit(carpaint::lay_out_for_another()),
            // Removes what GT Beyond made on this computer, saves excepted. The Windows uninstaller calls it.
            Some("--uninstall") => uninstall(),
            // Developer: play today's gt_native, with the files of the checkout around it.
            Some("--game-exe") => match args.next() {
                Some(path) => game.0 = Some(PathBuf::from(path)),
                None => usage("--game-exe needs a path"),
            },
            _ => usage(&format!("unknown argument '{}'", arg.to_string_lossy())),
        }
    }
    // Without one the window starts on the first screen, which tells why.
    let data = launcher::paths::data_dir().ok();
    let mut context = tauri::generate_context!();
    // A forced data folder holds the web view's files too, else they are in the system's place.
    // Tauri's configuration takes no absolute folder, so that window is made in `setup`.
    let own_folder = launcher::paths::forced_data_dir().map(|home| home.join("webview"));
    if let (Some(_), Some(window)) = (&own_folder, context.config_mut().app.windows.first_mut()) {
        window.create = false;
    }
    let launcher = ipc::setup::Launcher::default();
    // A newer release than the one that built the game: the window starts on the build.
    if let Some(data) = data.as_deref().filter(|data| game.0.is_none() && set_up(data, &game)) {
        if let Err(error) = rebuild_after_update(data) {
            eprintln!("gt-beyond: the old build stays: {error}");
        }
    }
    // The disc's art of an older release, where this one converts it differently.
    if let Some(data) = data.as_deref().filter(|data| data.join("art/art.json").is_file()) {
        if let Err(error) = update_art(data) {
            eprintln!("gt-beyond: the old art stays: {error}");
        }
    }
    // Set-up players start on the home screen, with the data folder locked. The others, and a
    // second window, which the first screen tells why, start there.
    if data.as_deref().is_some_and(|data| set_up(data, &game) && launcher.open(data).is_ok()) {
        if let Some(window) = context.config_mut().app.windows.first_mut() {
            window.url = WebviewUrl::App("home.html".into());
        }
    }
    let built = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(ipc::setup::Jobs::default())
        .manage(launcher)
        .manage(game)
        .manage(ipc::play::Playing::default())
        .manage(ipc::workshop::Account::default())
        .manage(ipc::cars::Cars::default())
        .manage(ipc::self_update::SelfUpdate::default())
        .register_asynchronous_uri_scheme_protocol("modicon", ipc::mods::serve_icon)
        .register_asynchronous_uri_scheme_protocol("car", ipc::cars::serve_car)
        .setup(move |app| {
            if let Some(folder) = own_folder {
                let window = app.config().app.windows[0].clone();
                tauri::WebviewWindowBuilder::from_config(app, &window)?.data_directory(folder).build()?;
            }
            fill_small_screens(app);
            app.manage(ipc::shell::Shell::start(app.handle().clone(), data));
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::Focused(on) = event {
                if let Some(shell) = window.try_state::<ipc::shell::Shell>() {
                    shell.set_active(*on);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            ipc::setup::list_dir,
            ipc::setup::check_disc,
            ipc::setup::cancel_job,
            ipc::setup::setup_state,
            ipc::setup::reopen_data,
            ipc::setup::copy_disc,
            ipc::setup::convert_art,
            ipc::mods::list_mods,
            ipc::mods::set_enabled,
            ipc::mods::move_mod,
            ipc::mods::answer_permission,
            ipc::mods::list_presets,
            ipc::mods::create_preset,
            ipc::mods::select_preset,
            ipc::mods::delete_preset,
            ipc::mods::share_code,
            ipc::mods::preview_code,
            ipc::mods::apply_code,
            ipc::mods::clashes,
            ipc::mods::find_saves,
            ipc::mods::import_saves,
            ipc::mods::finish_save_import,
            ipc::setup::start_build,
            ipc::setup::check_builder,
            ipc::setup::show_cars,
            ipc::setup::art_picture,
            ipc::shell::shell_info,
            ipc::shell::click,
            ipc::shell::home_music,
            ipc::shell::report,
            ipc::shell::hd_pack_page,
            ipc::shell::update_page,
            ipc::shell::discord_page,
            ipc::shell::website_page,
            ipc::shell::quit,
            ipc::self_update::update_look,
            ipc::self_update::update_install,
            ipc::options::options_info,
            ipc::options::graphics_cards,
            ipc::options::set_option,
            ipc::options::set_server,
            ipc::options::set_volumes,
            ipc::options::bind_control,
            ipc::options::reset_controls,
            ipc::options::capture_pad,
            ipc::options::open_folder,
            ipc::options::delete_converted,
            ipc::options::move_target,
            ipc::options::move_data,
            ipc::hd_tracks::hd_tracks_info,
            ipc::hd_tracks::hd_tracks_install,
            ipc::hd_tracks::hd_tracks_remove,
            ipc::hd_tracks::hd_tracks_refuse,
            ipc::hd_tracks::intro_channel,
            ipc::cars::cars,
            ipc::cars::home_car,
            ipc::cars::choose_car,
            ipc::play::play,
            ipc::play::open_log,
            ipc::learn::test_lesson,
            ipc::learn::lesson_medals,
            ipc::learn::award_medal,
            ipc::workshop::workshop_search,
            ipc::workshop::workshop_mod,
            ipc::workshop::workshop_icon,
            ipc::workshop::workshop_plan,
            ipc::workshop::workshop_install,
            ipc::workshop::workshop_prompt,
            ipc::workshop::workshop_install_file,
            ipc::workshop::workshop_file_plan,
            ipc::workshop::workshop_update,
            ipc::workshop::workshop_account,
            ipc::workshop::workshop_sign_in,
            ipc::workshop::workshop_publish,
            ipc::workshop::workshop_mine
        ])
        .build(context);
    match built {
        Ok(app) => app.run(|app, event| {
            if let RunEvent::Exit = event {
                // For good: the process ends next.
                std::mem::forget(app.state::<ipc::cars::Cars>().pause());
            }
        }),
        Err(error) => {
            eprintln!("gt-beyond: {error}");
            std::process::exit(1);
        }
    }
}

fn uninstall() -> ! {
    // Of a data folder that is not there now only the note of its place goes.
    let data = launcher::paths::data_dir().ok().or_else(launcher::paths::moved);
    let moved = data.is_some() && data == launcher::paths::moved();
    let done = match &data {
        Some(data) => launcher::uninstall::uninstall(
            data,
            launcher::paths::pointer().as_deref(),
            &launcher::paths::web_view_dirs(),
        ),
        None => Ok(()),
    };
    match done {
        Ok(()) => {
            match data {
                Some(data) if data.is_dir() => {
                    println!("GT Beyond's files are gone. Your saves are in {}", data.display());
                }
                Some(data) if !data.exists() && moved => {
                    println!("{} is not there now: it keeps your saves and the game's files", data.display());
                }
                _ => {}
            }
            std::process::exit(0);
        }
        Err(error) => {
            eprintln!("gt-beyond: {error}");
            std::process::exit(1);
        }
    }
}

fn rebuild_after_update(data: &Path) -> gtcore::Result<()> {
    // Not while another window or a running game uses the folder: the build replaces its files.
    let _window = launcher::lock::lock_data_dir(data)?;
    let _game = launcher::lock::lock_game(&data.join("logs"))?;
    let version = builder_version(&bundled_builder()?, &Job::default())?;
    launcher::setup::rebuild_after_update(data, &version)
}

fn update_art(data: &Path) -> gtcore::Result<()> {
    let _window = launcher::lock::lock_data_dir(data)?;
    launcher::portrait::sweep(data);
    gtcore::art::update_art(&data.join("disc"), &data.join("art")).map(|_| ())
}

/// On a screen of 1280x800 or smaller the window takes all of it.
fn fill_small_screens(app: &tauri::App) {
    let Some(window) = app.get_webview_window("main") else { return };
    if let Ok(Some(monitor)) = window.primary_monitor() {
        let size = monitor.size().to_logical::<f64>(monitor.scale_factor());
        if size.width <= 1280.0 && size.height <= 800.0 {
            // A window that stays small is no reason to stop.
            let _ = window.maximize();
        }
    }
}

fn usage(problem: &str) -> ! {
    eprintln!("gt-beyond: {problem}\nusage: gt-beyond [--safe-graphics] [--uninstall] [--game-exe PATH]");
    std::process::exit(2);
}

/// Whether the first start is over.
fn set_up(data: &Path, game: &GameExe) -> bool {
    matches!(SetupState::load(data), Ok(Some(state)) if game.stage(state.stage) == Stage::Done)
}
