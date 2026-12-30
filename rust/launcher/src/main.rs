//! `gtlauncher`: the headless management and print-launch-plan CLI. The window is `gt-beyond`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gtcore::art::Lang;
use gtcore::job::Job;
use launcher::build::{BuilderCommand, bundled_builder, ensure_build};
use launcher::lock::lock_data_dir;
use launcher::paths;
use launcher::play::{PadCtl, PlayOutcome, WindowCtl};
use launcher::setup::{DiskSpace, Stage, advance, convert_art, copy_disc, setup_files};
use launcher::share::{apply_share, encode_share, plan_share};
use workshop_client::source::{HttpSource, ModSource};
use launcher::state::{LauncherPaths, LauncherState};
use launcher::update::{add_with_dependencies, update_before_play, update_preset};

#[derive(Debug)]
struct Cli {
    state_dir: PathBuf,
    mods_dir: Option<PathBuf>,
    data_root: Option<PathBuf>,
    standard_memstick: Option<PathBuf>,
    executable: Option<String>,
    game_exe: Option<PathBuf>,
    profile: Option<String>,
    build: bool,
    builder: Option<PathBuf>,
    preset_name: Option<String>,
    copy_save_from: Option<String>,
    server: Option<String>,
    setup: Option<PathBuf>,
    commands: Vec<Command>,
}

#[derive(Debug)]
enum Command {
    PrintLaunchPlan,
    Launch,
    InstallMod(PathBuf),
    Grant(String),
    Deny(String),
    EnableMod(String),
    DisableMod(String),
    InstallRecipe { recipe: PathBuf, source: PathBuf, mod_id: String },
    CreatePreset(String),
    DeletePreset(String),
    ImportSaves(PathBuf),
    AddMod(String),
    Update,
    Share,
    Apply(String),
}

fn usage() -> &'static str {
    "usage: gtlauncher [--state-dir DIR] [--mods-dir DIR] [--data-root DIR] [--standard-memstick DIR] [--executable PATH] [--game-exe PATH] [--profile ID] [--setup ISO] [--build [--builder PATH]] [--print-launch-plan|--launch] [--install-mod DIR] [--grant ID] [--deny ID] [--enable-mod ID] [--disable-mod ID] [--install-recipe FILE --source PATH --mod-id ID] [--create-preset ID [--preset-name NAME] [--copy-save-from ID]] [--delete-preset ID] [--import-saves DIR] [--server URL] [--add-mod ID] [--update] [--share] [--apply CODE]"
}

fn parse_args(args: &[String]) -> std::result::Result<Cli, String> {
    let mut cli = Cli {
        state_dir: PathBuf::from("work/launcher"),
        mods_dir: None,
        data_root: None,
        standard_memstick: None,
        executable: None,
        game_exe: None,
        profile: None,
        build: false,
        builder: None,
        preset_name: None,
        copy_save_from: None,
        server: None,
        setup: None,
        commands: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let next = |i: &mut usize, name: &str| -> std::result::Result<String, String> {
            if *i + 1 >= args.len() {
                return Err(format!("{name} requires a value"));
            }
            *i += 1;
            Ok(args[*i].clone())
        };
        match arg.as_str() {
            "--state-dir" => cli.state_dir = PathBuf::from(next(&mut i, arg)?),
            "--mods-dir" => cli.mods_dir = Some(PathBuf::from(next(&mut i, arg)?)),
            "--data-root" => cli.data_root = Some(PathBuf::from(next(&mut i, arg)?)),
            "--standard-memstick" => cli.standard_memstick = Some(PathBuf::from(next(&mut i, arg)?)),
            "--executable" => cli.executable = Some(next(&mut i, arg)?),
            "--game-exe" => cli.game_exe = Some(PathBuf::from(next(&mut i, arg)?)),
            "--profile" => cli.profile = Some(next(&mut i, arg)?),
            "--build" => cli.build = true,
            "--builder" => cli.builder = Some(PathBuf::from(next(&mut i, arg)?)),
            "--preset-name" => cli.preset_name = Some(next(&mut i, arg)?),
            "--copy-save-from" => cli.copy_save_from = Some(next(&mut i, arg)?),
            "--create-preset" => cli.commands.push(Command::CreatePreset(next(&mut i, arg)?)),
            "--delete-preset" => cli.commands.push(Command::DeletePreset(next(&mut i, arg)?)),
            "--import-saves" => cli.commands.push(Command::ImportSaves(PathBuf::from(next(&mut i, arg)?))),
            "--server" => cli.server = Some(next(&mut i, arg)?),
            "--add-mod" => cli.commands.push(Command::AddMod(next(&mut i, arg)?)),
            "--update" => cli.commands.push(Command::Update),
            "--share" => cli.commands.push(Command::Share),
            "--apply" => cli.commands.push(Command::Apply(next(&mut i, arg)?)),
            "--setup" => cli.setup = Some(PathBuf::from(next(&mut i, arg)?)),
            "--print-launch-plan" => cli.commands.push(Command::PrintLaunchPlan),
            "--launch" => cli.commands.push(Command::Launch),
            "--install-mod" => cli.commands.push(Command::InstallMod(PathBuf::from(next(&mut i, arg)?))),
            "--grant" => cli.commands.push(Command::Grant(next(&mut i, arg)?)),
            "--deny" => cli.commands.push(Command::Deny(next(&mut i, arg)?)),
            "--enable-mod" => cli.commands.push(Command::EnableMod(next(&mut i, arg)?)),
            "--disable-mod" => cli.commands.push(Command::DisableMod(next(&mut i, arg)?)),
            "--install-recipe" => {
                let recipe = PathBuf::from(next(&mut i, arg)?);
                let mut value_of = |flag: &str| match next(&mut i, flag)? == flag {
                    true => next(&mut i, flag),
                    false => Err(format!("--install-recipe FILE is followed by --source PATH --mod-id ID, not by '{}'", args[i])),
                };
                let source = PathBuf::from(value_of("--source")?);
                let mod_id = value_of("--mod-id")?;
                cli.commands.push(Command::InstallRecipe { recipe, source, mod_id });
            }
            "-h" | "--help" => return Err(usage().to_string()),
            other => return Err(format!("unknown argument '{other}'\n{}", usage())),
        }
        i += 1;
    }
    Ok(cli)
}

fn run() -> std::result::Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = parse_args(&args)?;
    if let Some(iso) = &cli.setup {
        setup(iso, cli.data_root.clone())?;
    }
    if cli.build {
        build(cli.builder, cli.data_root.clone())?;
    }
    if cli.commands.is_empty() {
        if cli.setup.is_none() && !cli.build {
            println!("{}", usage());
        }
        return Ok(());
    }
    let mut paths = LauncherPaths::new(&cli.state_dir);
    if let Some(mods) = cli.mods_dir {
        paths.mods_dir = mods;
    }
    if let Some(root) = cli.data_root {
        paths.data_root = root;
    }
    if let Some(memstick) = cli.standard_memstick {
        paths.standard_memstick = memstick;
    }
    paths.executable = cli.executable.clone();
    paths.game_exe = cli.game_exe.clone();
    let only_reads =
        cli.commands.iter().all(|c| matches!(c, Command::PrintLaunchPlan | Command::Share));
    let open = if only_reads { LauncherState::open_read_only } else { LauncherState::open };
    let mut state = open(paths, cli.profile).map_err(|e| e.to_string())?;
    // The server given here, else the one of the settings; `--server ""` means none.
    let url = match &cli.server {
        Some(s) if s.is_empty() => None,
        Some(s) => Some(s.clone()),
        None => (!state.server.is_empty()).then(|| state.server.clone()),
    };
    let server = url
        .as_deref()
        .map(|url| HttpSource::new(url, Job::default()))
        .transpose()
        .map_err(|e| e.to_string())?;
    let server = server.as_ref().map(|s| s as &dyn ModSource);
    let need_server = || match cli.server.as_deref() {
        Some(s) if !s.is_empty() => server.ok_or_else(|| "this needs --server URL".to_string()),
        _ => Err("this needs --server URL".to_string()),
    };
    for command in cli.commands {
        match command {
            Command::PrintLaunchPlan => {
                let plan = state.launch_plan().map_err(|e| e.to_string())?;
                print!("{}", plan.to_json());
            }
            Command::Launch => {
                // Mods update before Play; whatever goes wrong, the game starts.
                if let Some(url) = &url {
                    match update_before_play(url, &mut state) {
                        Ok(report) if report.timed_out => {
                            eprintln!("gtlauncher: the mod server took too long; playing with what is installed")
                        }
                        Ok(report) => eprintln!(
                            "gtlauncher: update: {}",
                            serde_json::to_string(&report).map_err(|e| e.to_string())?
                        ),
                        Err(e) => eprintln!("gtlauncher: mods were not updated: {e}"),
                    }
                }
                let outcome = state.play(&NoScreen, &NoScreen).map_err(|e| e.to_string())?;
                println!("{}", serde_json::json!(outcome));
                match outcome {
                    PlayOutcome::Closed | PlayOutcome::Again => {}
                    PlayOutcome::NoGraphics { log } => {
                        return Err(format!("no working graphics driver; log: {}", log.display()));
                    }
                    PlayOutcome::Crashed { status, log, .. } => {
                        return Err(format!("the game stopped ({status}); log: {}", log.display()));
                    }
                }
            }
            Command::InstallMod(path) => {
                let result = state.install_from_dir(&path).map_err(|e| e.to_string())?;
                let text = serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?;
                println!("{text}");
            }
            Command::Grant(id) => {
                let grant = state.respond_permission_prompt(&id, true).map_err(|e| e.to_string())?;
                let text = serde_json::to_string_pretty(&grant).map_err(|e| e.to_string())?;
                println!("{text}");
            }
            Command::Deny(id) => {
                let grant = state.respond_permission_prompt(&id, false).map_err(|e| e.to_string())?;
                let text = serde_json::to_string_pretty(&grant).map_err(|e| e.to_string())?;
                println!("{text}");
            }
            Command::EnableMod(id) => {
                let profile = state.enable_mod(&id).map_err(|e| e.to_string())?;
                println!("{}", profile.to_json());
            }
            Command::DisableMod(id) => {
                let profile = state.disable_mod(&id).map_err(|e| e.to_string())?;
                println!("{}", profile.to_json());
            }
            Command::InstallRecipe { recipe, source, mod_id } => {
                let report = state.install_recipe(&recipe, &source, &mod_id).map_err(|e| e.to_string())?;
                let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
                println!("{text}");
            }
            Command::CreatePreset(id) => {
                let name = cli.preset_name.as_deref().unwrap_or(&id);
                let profile = state
                    .create_preset(&id, name, cli.copy_save_from.as_deref())
                    .map_err(|e| e.to_string())?;
                print!("{}", profile.to_json());
            }
            Command::DeletePreset(id) => state.delete_preset(&id).map_err(|e| e.to_string())?,
            Command::ImportSaves(dir) => {
                let imported = state.import_saves(&dir).map_err(|e| e.to_string())?;
                println!("{}", serde_json::json!({ "imported": imported }));
            }
            Command::AddMod(id) => {
                let installed =
                    add_with_dependencies(need_server()?, &mut state, &id).map_err(|e| e.to_string())?;
                let text = serde_json::to_string_pretty(&installed).map_err(|e| e.to_string())?;
                println!("{text}");
            }
            Command::Update => {
                let preset = state.active_profile.clone();
                let report = update_preset(server, &mut state, &preset).map_err(|e| e.to_string())?;
                let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
                println!("{text}");
            }
            Command::Share => {
                let preset = state.active_profile_config().map_err(|e| e.to_string())?;
                println!("{}", encode_share(&preset, &state.library).map_err(|e| e.to_string())?);
            }
            Command::Apply(code) => {
                let src = need_server()?;
                let plan = plan_share(&code, src, &state.library).map_err(|e| e.to_string())?;
                // Listed before anything is installed.
                let text = serde_json::to_string_pretty(&plan).map_err(|e| e.to_string())?;
                println!("{text}");
                for name in apply_share(&plan, src, &mut state).map_err(|e| e.to_string())? {
                    eprintln!("not signed by GT Beyond: {name}");
                }
            }
        }
    }
    Ok(())
}

/// The command line has no window to hide and no pads to mute.
struct NoScreen;

impl PadCtl for NoScreen {
    fn set_active(&self, _on: bool) {}
}

impl WindowCtl for NoScreen {
    fn hide(&self) {}
    fn show(&self) {}
}

/// Copy the disc's data into `data`, or the default data folder, and convert its art.
fn setup(iso: &std::path::Path, data: Option<PathBuf>) -> std::result::Result<(), String> {
    let data = data.map_or_else(paths::data_dir, Ok).map_err(|e| e.to_string())?;
    // Released on return, before the profile commands open the launcher with its own lock.
    let _lock = lock_data_dir(&data).map_err(|e| e.to_string())?;
    let job = |what: &'static str| {
        let shown = AtomicU64::new(u64::MAX);
        Job::new(move |done, total| {
            let tens = done * 10 / total.max(1);
            if shown.swap(tens, Ordering::Relaxed) != tens {
                eprintln!("{what}: {} %", tens * 10);
            }
        })
    };
    copy_disc(iso, &data, &setup_files(), &DiskSpace, &job("copying")).map_err(|e| e.to_string())?;
    convert_art(&data, Lang::En, &job("converting art")).map_err(|e| e.to_string())?;
    println!("disc data ready in {}", data.display());
    Ok(())
}

/// Build the game in `data`, or the default data folder, unless the current build stands.
fn build(builder: Option<PathBuf>, data: Option<PathBuf>) -> std::result::Result<(), String> {
    let data = data.map_or_else(paths::data_dir, Ok).map_err(|e| e.to_string())?;
    let _lock = lock_data_dir(&data).map_err(|e| e.to_string())?;
    let program = match builder {
        Some(program) => program,
        None => bundled_builder().map_err(|e| e.to_string())?,
    };
    // Ctrl+C ends this process, which closes the builder's stdin and so ends it.
    let manifest = ensure_build(&BuilderCommand::new(program, &data), &Job::default(), &mut |message| {
        println!("{}", serde_json::json!(message));
    })
    .map_err(|e| e.to_string())?;
    advance(&data, Stage::Build, Stage::Done).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    println!("{text}");
    Ok(())
}

fn main() {
    if std::env::args_os().nth(1).is_some_and(|mode| mode == carpaint::LAY_OUT) {
        std::process::exit(carpaint::lay_out_for_another());
    }
    if let Err(error) = run() {
        eprintln!("gtlauncher: {error}");
        std::process::exit(1);
    }
}
