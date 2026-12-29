use std::fs;
use std::path::{Path, PathBuf};

use launcher::state::{E_PERMISSION_DENIED, E_UNDECLARED_PERMISSION, LauncherPaths, LauncherState};
use workshop_client::DEFAULT_SERVER;
use gtcore::launch::E_PROFILE_LOCKED;
use launcher::lock::E_SETUP_BUSY;
use gtcore::settings::{BuildTarget, RendererMode, Settings};

fn temp_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("gtlauncher-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn test_paths(root: &Path) -> LauncherPaths {
    let state_dir = root.join("state");
    LauncherPaths {
        mods_dir: state_dir.join("mods"),
        data_root: root.join("data"),
        standard_memstick: root.join("memstick"),
        executable: Some("gt_play".to_string()),
        game_exe: None,
        state_dir,
    }
}

fn write_mod(root: &Path, id: &str, extra_toml: &str, script: &str) -> PathBuf {
    let dir = root.join(format!("src-{id}"));
    fs::create_dir_all(dir.join("scripts")).unwrap();
    let toml = format!(
        "id = \"{id}\"\nname = \"{id} name\"\nversion = \"0.1.0\"\nauthor = \"test\"\ngame = \"{}\"\napi = \"^1\"\n{extra_toml}",
        gtcore::GAME_ID
    );
    fs::write(dir.join("mod.toml"), toml).unwrap();
    fs::write(dir.join("scripts/main.ts"), script).unwrap();
    dir
}

fn install_and_enable_sample(state: &mut LauncherState, id: &str) {
    let dir = if id == "sample-championship" { "championship" } else { id };
    let source = repo_root().join("mods/samples").join(dir);
    let installed = state.install_from_dir(&source).unwrap();
    assert_eq!(installed.mod_id, id);
    assert!(!installed.requires_permission_prompt);
    state.enable_mod(id).unwrap();
}

#[test]
fn installs_and_enables_all_samples_and_launches_stub() {
    let root = temp_root("samples");
    let mut state = LauncherState::open(test_paths(&root), Some("samples".to_string())).unwrap();
    state.create_preset("samples", "Samples", None).unwrap();
    state.select_profile("samples").unwrap();

    for id in ["car-price-spec", "custom-menu-page", "gameplay-tweak", "dev-overlay", "sample-championship"] {
        install_and_enable_sample(&mut state, id);
    }
    let profile = state.active_profile_config().unwrap();
    assert_eq!(profile.enabled.len(), 5);
    for id in &profile.enabled {
        assert!(state.library.mods.contains_key(id));
    }
    let plan = state.launch_plan().unwrap();
    assert_eq!(plan.profile_id, "samples");
    assert!(plan.mods_enabled);
    assert_eq!(plan.argv[0], "gt_play");
    assert!(plan.argv.iter().any(|a| a == "--mods-enabled"));
    assert_eq!(plan.settings.renderer, RendererMode::Gpu);
    assert!(Path::new(&plan.profile_resolved_path).is_file());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn permission_prompt_grant_deny_and_launch_blocking() {
    let root = temp_root("permissions");
    let mut state = LauncherState::open(test_paths(&root), Some("samples".to_string())).unwrap();
    state.create_preset("samples", "Samples", None).unwrap();
    state.select_profile("samples").unwrap();
    let script = "import { readText } from \"gtts:unsafe/fs\";\nexport function main(): void {}\n";
    let source = write_mod(&root, "perm-mod", "unsafe = true\npermissions = [\"fs\"]\n", script);
    let installed = state.install_from_dir(&source).unwrap();
    assert!(installed.requires_permission_prompt);
    assert_eq!(installed.permissions, ["fs"]);
    assert!(installed.is_unsafe);
    let prompt = state.pending_prompt.clone().unwrap();
    assert_eq!(prompt.mod_id, "perm-mod");
    assert_eq!(prompt.permissions, ["fs"]);

    // Undecided/denied permissions block enabling and launching.
    let denied_enable = state.enable_mod("perm-mod").unwrap_err();
    assert_eq!(denied_enable.code, E_PERMISSION_DENIED);
    let grant = state.respond_permission_prompt("perm-mod", true).unwrap();
    assert!(grant.granted);
    assert!(state.pending_prompt.is_none());
    state.enable_mod("perm-mod").unwrap();
    assert!(state.launch_plan().is_ok());

    // Reinstall clears the grant and produces a new prompt; denying blocks
    // launch while the mod is still enabled in the profile.
    let reinstalled = state.install_from_dir(&source).unwrap();
    assert!(reinstalled.requires_permission_prompt);
    let denied = state.respond_permission_prompt("perm-mod", false).unwrap();
    assert!(!denied.granted);
    let blocked = state.launch_plan().unwrap_err();
    assert_eq!(blocked.code, E_PERMISSION_DENIED);
    let blocked_enable = state.enable_mod("perm-mod").unwrap_err();
    assert_eq!(blocked_enable.code, E_PERMISSION_DENIED);
    assert!(root.join("state/grants.json").is_file());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn undeclared_unsafe_import_is_refused_at_install() {
    let root = temp_root("undeclared");
    let mut state = LauncherState::open(test_paths(&root), Some("samples".to_string())).unwrap();
    state.create_preset("samples", "Samples", None).unwrap();
    state.select_profile("samples").unwrap();
    let script = "import { readText } from \"gtts:unsafe/fs\";\nexport function main(): void {}\n";
    let source = write_mod(&root, "bad-mod", "", script);
    let error = state.install_from_dir(&source).unwrap_err();
    assert_eq!(error.code, E_UNDECLARED_PERMISSION);
    assert!(!state.library.mods.contains_key("bad-mod"));
    assert!(!state.paths.mods_dir.join("bad-mod").exists());

    // Declared permission without unsafe is also refused.
    let source2 = write_mod(&root, "bad-mod2", "permissions = [\"fs\"]\n", script);
    let error = state.install_from_dir(&source2).unwrap_err();
    assert_eq!(error.code, E_UNDECLARED_PERMISSION);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn settings_persist_profiles_order_and_recipe_install() {
    let root = temp_root("settings-recipe");
    let mut state = LauncherState::open(test_paths(&root), Some("main".to_string())).unwrap();
    state.create_preset("main", "Main", None).unwrap();
    state.select_profile("main").unwrap();
    let mut settings = Settings::default();
    settings.renderer = RendererMode::Gpu;
    settings.resolution = 1080;
    settings.enhancements = true;
    settings.ram_mb = 128;
    settings.build_target = BuildTarget::Recompiled;
    state.save_settings(settings.clone()).unwrap();

    // Reopen: settings and profile survive.
    drop(state);
    let paths = test_paths(&root);
    let mut reopened = LauncherState::open(paths.clone(), Some("main".to_string())).unwrap();
    assert_eq!(reopened.settings, settings);
    assert!(reopened.store.load("main").is_ok());

    let a = write_mod(&root, "mod-a", "", "export function main(): void {}\n");
    let b = write_mod(&root, "mod-b", "", "export function main(): void {}\n");
    reopened.install_from_dir(&a).unwrap();
    reopened.install_from_dir(&b).unwrap();
    reopened.enable_mod("mod-a").unwrap();
    reopened.enable_mod("mod-b").unwrap();
    reopened.move_mod("mod-b", -1).unwrap();
    let plan = reopened.launch_plan().unwrap();
    let ids: Vec<&str> = plan.badge_ids_for_test();
    assert_eq!(ids, ["mod-b", "mod-a"]);

    // Recipe install through launcher state (extracted-dir source).
    let source = root.join("recipe-source");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("sample.txt"), b"hello recipe").unwrap();
    let digest = gtcore::converters::source_digest(&source, gtcore::recipe::SourceFormat::ExtractedDir).unwrap();
    let recipe = serde_json::json!({
        "schema": "gt.recipe.v1",
        "id": "sample_extract",
        "title": "Sample extract",
        "source": { "format": "extracted-dir", "sha256": digest },
        "steps": [
            { "op": "extract", "input": "sample.txt", "output": "raw" },
            { "op": "convert", "converter": "strip-utf8-bom", "input": "raw", "output": "clean" }
        ],
        "outputs": [{ "artifact": "clean", "path": "sample.txt" }]
    });
    let recipe_path = root.join("recipe.json");
    fs::write(&recipe_path, serde_json::to_string_pretty(&recipe).unwrap()).unwrap();
    let report = reopened.install_recipe(&recipe_path, &source, "recipe-mod").unwrap();
    assert!(!report.cache_hit);
    assert_eq!(report.converters_run, 2);
    assert_eq!(
        fs::read(root.join("data/profiles/main/data/recipe-mod/sample.txt")).unwrap(),
        b"hello recipe"
    );
    let again = reopened.install_recipe(&recipe_path, &source, "recipe-mod").unwrap();
    assert!(again.cache_hit);
    assert_eq!(again.converters_run, 0);

    // The same from the command line.
    drop(reopened);
    ok(gtlauncher(&root, &[
        "--profile", "main", "--install-recipe", recipe_path.to_str().unwrap(),
        "--source", source.to_str().unwrap(), "--mod-id", "cli-recipe",
    ]));
    assert_eq!(fs::read(root.join("data/profiles/main/data/cli-recipe/sample.txt")).unwrap(), b"hello recipe");
    let _ = fs::remove_dir_all(root);
}

fn save_file(memstick: &Path) -> PathBuf {
    memstick.join("PSP/SAVEDATA/UCES01245-GAMEDAT/GAME.DAT")
}

fn write_save(memstick: &Path, data: &str) {
    let file = save_file(memstick);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, data).unwrap();
}

#[test]
fn a_copied_preset_save_is_independent_and_survives_delete() {
    let root = temp_root("presets");
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    assert_eq!(state.active_profile, "vanilla");
    write_save(&root.join("memstick"), "vanilla progress");

    state.create_preset("race", "Race", Some("vanilla")).unwrap();
    let copy = state.save_root("race").unwrap();
    assert_ne!(copy, root.join("memstick"));
    assert_eq!(fs::read_to_string(save_file(&copy)).unwrap(), "vanilla progress");
    write_save(&copy, "raced more");
    assert_eq!(fs::read_to_string(save_file(&root.join("memstick"))).unwrap(), "vanilla progress");

    // An existing preset is not created again, so its save is not touched.
    let error = state.create_preset("race", "Race", Some("vanilla")).unwrap_err();
    assert_eq!(error.code, gtcore::launch::E_PROFILE_EXISTS);
    assert_eq!(fs::read_to_string(save_file(&copy)).unwrap(), "raced more");

    state.select_profile("race").unwrap();
    state.delete_preset("race").unwrap();
    assert_eq!(state.active_profile, "vanilla");
    let ids: Vec<String> = state.list_profiles().into_iter().map(|p| p.id).collect();
    assert_eq!(ids, ["vanilla"]);
    assert_eq!(fs::read_to_string(save_file(&copy)).unwrap(), "raced more");

    // A reused id never gets the deleted preset's save; that one is backed up.
    state.create_preset("race", "Race", None).unwrap();
    assert!(!save_file(&copy).exists());
    let backups = state.backup_dir("race");
    let backup = |n: &str| save_file(&backups.join(n));
    assert_eq!(fs::read_to_string(backup("000001")).unwrap(), "raced more");

    // The same with "copy from" a preset that has no save.
    write_save(&copy, "second life");
    state.create_preset("empty", "Empty", None).unwrap();
    state.delete_preset("race").unwrap();
    state.create_preset("race", "Race", Some("empty")).unwrap();
    assert!(!save_file(&copy).exists());
    assert_eq!(fs::read_to_string(backup("000002")).unwrap(), "second life");

    // And with one that has a save.
    write_save(&copy, "third life");
    state.delete_preset("race").unwrap();
    state.create_preset("race", "Race", Some("vanilla")).unwrap();
    assert_eq!(fs::read_to_string(save_file(&copy)).unwrap(), "vanilla progress");
    assert_eq!(fs::read_to_string(backup("000003")).unwrap(), "third life");

    // A deleted preset does not come back by being used.
    state.select_profile("race").unwrap();
    state.delete_preset("race").unwrap();
    drop(state);
    let mut state = LauncherState::open(test_paths(&root), Some("race".to_string())).unwrap();
    assert_eq!(state.launch_plan().unwrap_err().code, gtcore::launch::E_PROFILE_IO);
    state.select_profile("vanilla").unwrap();

    assert_eq!(state.delete_preset("vanilla").unwrap_err().code, E_PROFILE_LOCKED);
    let source = write_mod(&root, "any-mod", "", "export function main(): void {}\n");
    state.install_from_dir(&source).unwrap();
    assert_eq!(state.enable_mod("any-mod").unwrap_err().code, E_PROFILE_LOCKED);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_raw_hook_mod_without_permissions_is_blocked_until_granted() {
    let root = temp_root("raw-hook");
    let mut state = LauncherState::open(test_paths(&root), Some("hooks".to_string())).unwrap();
    state.create_preset("hooks", "Hooks", None).unwrap();
    let hook = "[[raw_hooks]]\nfunction = \"0x1000\"\nmode = \"before\"\nscript = \"scripts/main.ts\"\nexport = \"main\"\n";
    let source = write_mod(&root, "hook-mod", hook, "export function main(): void {}\n");
    // What an older launcher granted on its own does not cover a raw hook.
    state.grants.grants.insert(
        "hook-mod".to_string(),
        serde_json::from_str(r#"{"granted":true,"permissions":[]}"#).unwrap(),
    );
    state.save_grants().unwrap();
    let installed = state.install_from_dir(&source).unwrap();
    assert!(installed.requires_permission_prompt);
    assert!(installed.installed_path.ends_with("mods/hook-mod/0.1.0"));
    assert_eq!(state.enable_mod("hook-mod").unwrap_err().code, E_PERMISSION_DENIED);

    // A preset that already has it, in a new session, cannot launch and asks.
    let mut profile = state.store.load("hooks").unwrap();
    profile.enable("hook-mod");
    state.store.save(&profile).unwrap();
    drop(state);
    let mut state = LauncherState::open(test_paths(&root), Some("hooks".to_string())).unwrap();
    assert_eq!(state.launch_plan().unwrap_err().code, E_PERMISSION_DENIED);
    assert!(state.pending_prompt.as_ref().unwrap().is_unsafe);
    state.respond_permission_prompt("hook-mod", true).unwrap();
    assert!(state.launch_plan().is_ok());
    assert_eq!(state.enable_mod("hook-mod").unwrap().pins["hook-mod"].version, "0.1.0");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn after_a_crash_the_preset_plays_without_its_mods_and_with_its_save() {
    let root = temp_root("without-mods");
    let mut state = LauncherState::open(test_paths(&root), Some("modded".to_string())).unwrap();
    state.create_preset("modded", "Modded", None).unwrap();
    let source = write_mod(&root, "any-mod", "", "export function main(): void {}\n");
    state.install_from_dir(&source).unwrap();
    state.enable_mod("any-mod").unwrap();

    let with = state.prepare_play().unwrap();
    let without = state.prepare_play_without_mods().unwrap();
    assert!(without.badges.mods.is_empty(), "{:?}", without.badges.mods);
    assert_eq!(without.save_dir, with.save_dir);
    let _ = fs::remove_dir_all(root);
}

/// A file of the mod that is open somewhere, or a full disk, must not cost the version that is installed.
#[cfg(unix)] // where a folder can refuse a new name
#[test]
fn a_replacement_that_fails_keeps_the_mod_as_it_was() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp_root("replace");
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    let folder = state.paths.mods_dir.join("m");
    let script = folder.join("0.1.0/scripts/main.ts");
    let first = write_mod(&root, "m", "", "export function main(): void {}\n");
    state.install_from_dir(&first).unwrap();
    let second = write_mod(&root, "m", "", "export function main(): void { /* new */ }\n");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let refused = state.install_from_dir(&second);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(refused.is_err());
    assert_eq!(fs::read_to_string(&script).unwrap(), "export function main(): void {}\n");
    state.install_from_dir(&second).unwrap();
    assert!(fs::read_to_string(&script).unwrap().contains("new"));
    assert_eq!(fs::read_dir(&state.paths.mods_dir).unwrap().count(), 1, "leftovers");
    let _ = fs::remove_dir_all(root);
}

/// The checksum of a package's 1.0.0+x lies in `1.0.0+x.sha256` beside its folder.
#[test]
fn a_mod_folder_may_not_be_named_like_a_checksum_file() {
    let root = temp_root("checksum-name");
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    // Windows takes both for one name.
    for version in ["1.0.0+x.sha256", "1.0.0+x.SHA256"] {
        assert!(state.install_from_dir(&write_versioned(&root, version, "")).is_err(), "{version}");
    }
    state.install_from_dir(&write_versioned(&root, "1.0.0+x", "")).unwrap();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_recipe_command_in_another_order_is_refused_not_misread() {
    let root = temp_root("recipe-order");
    let output = gtlauncher(&root, &["--install-recipe", "r.json", "--mod-id", "m", "--source", "s"]);
    let error = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(!output.status.success() && error.contains("--source"), "{error}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn print_launch_plan_cli_matches_golden() {
    let repo = repo_root();
    let work = repo.join("work/launcher-golden");
    let _ = fs::remove_dir_all(&work);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gtlauncher"))
        .current_dir(&repo)
        // The settings' language follows the locale.
        .env("LC_ALL", "C")
        .args([
            "--print-launch-plan",
            "--state-dir",
            "rust/launcher/tests/fixtures/state",
            "--mods-dir",
            "mods/samples",
            "--data-root",
            "work/launcher-golden",
            "--standard-memstick",
            "work/recomp/memstick",
            "--profile",
            "samples",
        ])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&work);
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let golden = fs::read_to_string(repo.join("rust/launcher/tests/golden/print_launch_plan.json")).unwrap();
    assert_eq!(stdout, golden, "gtlauncher --print-launch-plan drifted from golden");
}

fn write_versioned(root: &Path, version: &str, extra_toml: &str) -> PathBuf {
    let dir = write_mod(root, "pinned", extra_toml, "export function main(): void {}\n");
    let toml = fs::read_to_string(dir.join("mod.toml")).unwrap();
    fs::write(dir.join("mod.toml"), toml.replace("0.1.0", version)).unwrap();
    dir
}

#[test]
fn a_grant_from_before_the_unsafe_flag_does_not_cover_a_raw_hook() {
    let root = temp_root("old-grant");
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    state.create_preset("hooks", "Hooks", None).unwrap();
    state.select_profile("hooks").unwrap();
    let hook = "[[raw_hooks]]\nfunction = \"0x1000\"\nmode = \"before\"\nscript = \"scripts/main.ts\"\nexport = \"main\"\n";
    state.install_from_dir(&write_mod(&root, "hook-mod", hook, "export function main(): void {}\n")).unwrap();
    let mut profile = state.store.load("hooks").unwrap();
    profile.enable("hook-mod");
    state.store.save(&profile).unwrap();
    // What the previous launcher wrote on its own for a mod without permissions.
    fs::write(
        root.join("state/grants.json"),
        r#"{"grants":{"hook-mod":{"granted":true,"permissions":[]}}}"#,
    )
    .unwrap();
    drop(state);
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    assert_eq!(state.launch_plan().unwrap_err().code, E_PERMISSION_DENIED);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn play_finishes_an_interrupted_save_swap_first() {
    let root = temp_root("play-recovers");
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    // Killed between the two renames: the old save is set aside, nothing is in its place.
    let psp = root.join("memstick/PSP");
    write_save(&root.join("memstick"), "progress");
    fs::rename(psp.join("SAVEDATA"), psp.join(".gt-old")).unwrap();
    state.launch_plan().unwrap();
    assert_eq!(fs::read_to_string(save_file(&root.join("memstick"))).unwrap(), "progress");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn an_enabled_mod_shows_and_runs_its_pinned_version() {
    let root = temp_root("pinned");
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    state.create_preset("race", "Race", None).unwrap();
    state.select_profile("race").unwrap();
    state.install_from_dir(&write_versioned(&root, "1.0.0", "")).unwrap();
    state.enable_mod("pinned").unwrap();
    let newer = write_versioned(&root, "2.0.0", "unsafe = true\npermissions = [\"fs\"]\n");
    state.install_from_dir(&newer).unwrap();

    let plan = state.launch_plan().unwrap();
    assert_eq!(plan.badges.mods[0].version, "1.0.0");
    assert!(plan.badges.mods[0].permissions.is_empty());
    let shown = state.shown_mods().unwrap();
    assert_eq!((shown[0].version.as_str(), shown[0].permissions.len()), ("1.0.0", 0));
    // A preset that does not have the mod shows what enabling it would take.
    state.select_profile("vanilla").unwrap();
    let shown = state.shown_mods().unwrap();
    assert_eq!((shown[0].version.as_str(), shown[0].permissions.len()), ("2.0.0", 1));
    let _ = fs::remove_dir_all(root);
}

fn gtlauncher(root: &Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_gtlauncher"))
        .arg("--state-dir")
        .arg(root.join("state"))
        .arg("--data-root")
        .arg(root.join("data"))
        .arg("--standard-memstick")
        .arg(root.join("memstick"))
        .args(args)
        .output()
        .unwrap()
}

fn ok(output: std::process::Output) -> String {
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn a_second_launcher_may_only_read() {
    let root = temp_root("second");
    let state = LauncherState::open(test_paths(&root), None).unwrap();
    let error = LauncherState::open(test_paths(&root), None).err().unwrap();
    assert_eq!(error.code, E_SETUP_BUSY);
    assert!(error.message.contains("already running"), "{}", error.message);

    // A change being made by the first launcher is left alone by a reader.
    let half_made = root.join("memstick/PSP/.gt-new");
    fs::create_dir_all(&half_made).unwrap();
    assert!(ok(gtlauncher(&root, &["--print-launch-plan"])).contains("gt.launch_plan.v2"));
    assert!(half_made.is_dir());

    for args in [&["--create-preset", "x"][..], &["--launch"], &["--print-launch-plan", "--delete-preset", "x"]] {
        let output = gtlauncher(&root, args);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(E_SETUP_BUSY), "{args:?}");
    }
    assert!(!root.join("state/profiles/x").exists());
    drop(state);
    LauncherState::open(test_paths(&root), None).unwrap();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn presets_are_created_filled_and_deleted_from_the_command_line() {
    let root = temp_root("cli-presets");
    write_save(&root.join("memstick"), "vanilla progress");
    let preset = root.join("data/profiles/race/memstick");
    ok(gtlauncher(&root, &["--create-preset", "race", "--preset-name", "Race day", "--copy-save-from", "vanilla"]));
    assert_eq!(fs::read_to_string(save_file(&preset)).unwrap(), "vanilla progress");
    assert!(fs::read_to_string(root.join("state/profiles/race/profile.json")).unwrap().contains("Race day"));

    let psp = root.join("psp");
    write_save(&psp, "from the psp");
    fs::write(psp.join("PSP/SAVEDATA/UCES01245-GAMEDAT/PARAM.SFO"), "sfo").unwrap();
    let out = ok(gtlauncher(&root, &["--profile", "race", "--import-saves", psp.to_str().unwrap()]));
    assert_eq!(out, "{\"imported\":1}\n");
    assert_eq!(fs::read_to_string(save_file(&preset)).unwrap(), "from the psp");

    ok(gtlauncher(&root, &["--delete-preset", "race"]));
    assert!(!root.join("state/profiles/race/profile.json").exists());
    let _ = fs::remove_dir_all(root);
}

// Small helper trait used only by the test to inspect resolved badge order from
// a LaunchPlan without depending on private fields.
trait BadgeIds {
    fn badge_ids_for_test(&self) -> Vec<&str>;
}

impl BadgeIds for gtcore::launch::LaunchPlan {
    fn badge_ids_for_test(&self) -> Vec<&str> {
        self.badges.mods.iter().map(|m| m.id.as_str()).collect()
    }
}

#[test]
fn a_launch_reads_what_the_game_wrote() {
    let root = temp_root("game-wrote");
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    state.launch_plan().unwrap();
    // The game's Options screen saves while the launcher is open.
    let mut written = Settings::default();
    written.renderer = RendererMode::Gpu;
    written.resolution = 1080;
    written.save_atomic(&root.join("state/settings.json")).unwrap();
    assert_eq!(state.launch_plan().unwrap().settings.resolution, 1080);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn the_mod_server_is_kept_only_when_it_may_be_asked() {
    let root = temp_root("server");
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    assert_eq!(state.server, DEFAULT_SERVER);
    for refused in ["http://example.com", "https://user:pw@example.com", "ftp://example.com"] {
        assert!(state.set_server(refused).is_err(), "{refused}");
    }
    assert_eq!(state.server, DEFAULT_SERVER);
    state.set_server("  https://gt.example.net ").unwrap();
    drop(state);
    let state = LauncherState::open(test_paths(&root), None).unwrap();
    assert_eq!(state.server, "https://gt.example.net");
    drop(state);
    // Cleared by the player: it stays cleared.
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    state.set_server("").unwrap();
    drop(state);
    let state = LauncherState::open(test_paths(&root), None).unwrap();
    assert_eq!(state.server, "");
    drop(state);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn the_volumes_and_the_car_are_kept_and_a_damaged_value_counts_as_none() {
    let root = temp_root("sound");
    let file = test_paths(&root).state_dir.join("launcher.json");
    let read = |text: &str| {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, text).unwrap();
        let state = LauncherState::open(test_paths(&root), None).unwrap();
        (state.music_volume, state.menu_volume, state.car.clone(), state.server.clone())
    };
    // As 0.1.0 wrote it.
    let old = r#"{ "schema": "gt.launcher.v1", "active_profile": "vanilla", "server": "https://gt.example.net" "#;
    assert_eq!(read(&format!("{old}}}")), (100, 100, String::new(), "https://gt.example.net".into()));
    for damaged in ["-1", "101", "1e9", "2.5", "\"loud\"", "null", "[7]", "300"] {
        let text = format!("{old}, \"car\": 5, \"music_volume\": {damaged}, \"menu_volume\": 0 }}");
        assert_eq!(read(&text), (100, 0, String::new(), "https://gt.example.net".into()), "{damaged}");
    }

    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    state.set_volumes(30, 250).unwrap();
    state.set_car("nsx_r_02").unwrap();
    // Another choice writes the same file.
    state.set_server("").unwrap();
    drop(state);
    let state = LauncherState::open(test_paths(&root), None).unwrap();
    assert_eq!((state.music_volume, state.menu_volume, state.car.as_str()), (30, 100, "nsx_r_02"));
    // The game reads settings.json: nothing of this is in it.
    assert!(!test_paths(&root).state_dir.join("settings.json").exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn settings_that_cannot_be_read_are_set_aside_and_the_launcher_opens() {
    let root = temp_root("bad-settings");
    drop(LauncherState::open(test_paths(&root), None).unwrap());
    let (path, bad) = (root.join("state/settings.json"), root.join("state/settings.json.bad"));
    // A power cut leaves an empty file, zeros or anything; a newer release leaves members this one does not know.
    let newer = br#"{"schema":"gt.settings.v3","of_a_newer_release":1}"#;
    for bytes in [&b""[..], &[0; 4], &[0xff, 0xfe], newer] {
        fs::write(&path, bytes).unwrap();
        // A command that only reads leaves the file to the launcher that has the folder.
        let state = LauncherState::open_read_only(test_paths(&root), None).unwrap();
        assert_eq!((state.settings, fs::read(&path).unwrap().as_slice()), (Settings::default(), bytes));
        let mut state = LauncherState::open(test_paths(&root), None).unwrap();
        assert_eq!(state.settings, Settings::default());
        assert_eq!((path.exists(), fs::read(&bad).unwrap().as_slice()), (false, bytes));
        // The game may leave one while the launcher is open.
        fs::write(&path, bytes).unwrap();
        state.launch_plan().unwrap();
        assert!(!path.exists());
    }
    let _ = fs::remove_dir_all(root);
}

/// The window does not wait for the game: another preset may be chosen in it meanwhile.
#[test]
fn what_the_player_switched_in_the_game_goes_to_the_preset_that_was_played() {
    let root = temp_root("switched");
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    let source = write_mod(&root, "small", "", "export function main(): void {}\n");
    state.install_from_dir(&source).unwrap();
    for id in ["played", "chosen"] {
        state.create_preset(id, id, None).unwrap();
    }
    state.select_profile("played").unwrap();
    let plan = state.prepare_play().unwrap();
    state.select_profile("chosen").unwrap();
    fs::write(root.join("data/profiles/played/mods.wanted.json"), r#"{"small":true}"#).unwrap();
    state.after_play("played");
    assert!(state.store.load("played").unwrap().enabled == ["small"]);
    assert!(state.store.load("chosen").unwrap().enabled.is_empty());
    // The game asked to start again: with the preset it had, and with the mod.
    let again = state.prepare_play_of("played").unwrap();
    assert_eq!((again.profile_id.as_str(), again.save_dir), ("played", plan.save_dir));
    assert_eq!((plan.badges.mods.len(), again.badges.mods.len()), (0, 1));
    assert_eq!(state.active_profile, "chosen");
    let _ = fs::remove_dir_all(root);
}

/// The disk is full just when the approvals are written.
#[test]
fn an_unsafe_mod_is_not_replaced_while_its_approval_cannot_be_taken_back() {
    let root = temp_root("old-yes");
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    state.create_preset("p", "P", None).unwrap();
    state.select_profile("p").unwrap();
    let source = write_mod(&root, "raw", "unsafe = true\n", "// asked about\n");
    state.install_from_dir(&source).unwrap();
    state.respond_permission_prompt("raw", true).unwrap();
    state.enable_mod("raw").unwrap();
    fs::write(source.join("scripts/main.ts"), "// never asked about\n").unwrap();
    let in_the_way = root.join("state").join(format!("grants.tmp-{}", std::process::id()));
    fs::create_dir(&in_the_way).unwrap();
    assert!(state.install_from_dir(&source).is_err());
    drop(state);
    fs::remove_dir(in_the_way).unwrap();
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    let installed = fs::read_to_string(root.join("state/mods/raw/0.1.0/scripts/main.ts")).unwrap();
    assert!(state.launch_plan().is_err() || installed == "// asked about\n", "{installed}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn one_damaged_preset_does_not_hide_the_others() {
    let root = temp_root("bad-preset");
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    for id in ["a", "b", "c"] {
        state.create_preset(id, id, None).unwrap();
    }
    fs::write(root.join("state/profiles/b/profile.json"), "").unwrap();
    let ids: Vec<String> = state.list_profiles().into_iter().map(|p| p.id).collect();
    assert_eq!(ids, ["vanilla", "a", "c"]);
    assert_eq!(state.broken_presets(), ["b"]);
    // Also when it is the one in use: the player can choose another or delete it.
    assert!(state.select_profile("b").is_err());
    state.active_profile = "b".to_string();
    assert!(state.launch_plan().is_err());
    state.delete_preset("b").unwrap();
    assert_eq!((state.broken_presets().len(), state.active_profile.as_str()), (0, "vanilla"));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn two_mods_with_one_car_id_cannot_both_be_on() {
    let root = temp_root("same-car");
    let mut state = LauncherState::open(test_paths(&root), None).unwrap();
    state.create_preset("p", "P", None).unwrap();
    state.select_profile("p").unwrap();
    for (id, car) in [("one", "twin"), ("two", "twin"), ("other", "single")] {
        let dir = write_mod(&root, id, "", "export function main(): void {}\n");
        fs::create_dir_all(dir.join("patches")).unwrap();
        let patch = format!(
            r#"{{"format":"gt.content.v1","table":"car","ops":[{{"op":"upsert","row":"{car}","fields":{{"name":"X","like":"x"}}}}]}}"#
        );
        fs::write(dir.join("patches/cars.json"), patch).unwrap();
        state.install_from_dir(&dir).unwrap();
    }
    state.enable_mod("one").unwrap();
    let refused = state.enable_mod("two").unwrap_err();
    assert_eq!(refused.code, gtcore::E_CAR_ID);
    assert!(refused.message.contains("'one name' and 'two name'") && refused.message.contains("'twin'"), "{refused}");
    state.enable_mod("other").unwrap();
    // A brand is for everybody: two mods with the same new one are both on.
    for id in ["porsche_a", "porsche_b"] {
        let dir = write_mod(&root, id, "", "export function main(): void {}\n");
        fs::create_dir_all(dir.join("patches")).unwrap();
        let patch = r#"{"format":"gt.content.v1","table":"maker","ops":[{"op":"upsert","row":"porsche","fields":{"name":"Porsche","country":"DE","logo":"l.png"}}]}"#;
        fs::write(dir.join("patches/cars.json"), patch).unwrap();
        state.install_from_dir(&dir).unwrap();
        state.enable_mod(id).unwrap();
    }
    state.launch_plan().unwrap();
    assert_eq!(state.active_profile_config().unwrap().enabled, ["one", "other", "porsche_a", "porsche_b"]);
    // A preset that has both all the same (an update of a mod, a file edited by hand) is not started, and says so.
    let mut preset = state.active_profile_config().unwrap();
    preset.enable("two");
    state.store.save(&preset).unwrap();
    assert_eq!(state.launch_plan().unwrap_err().code, gtcore::E_CAR_ID);
    let _ = fs::remove_dir_all(root);
}
