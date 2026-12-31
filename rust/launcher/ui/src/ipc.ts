// The window's only way to the Rust side (src/ipc/).

import type { Lang } from "./i18n.js";

import type { NavEvent } from "./nav.js";

export interface DiscInfo {
  disc_id: string;
  version: string;
  title: string;
}

export type DiscCheck =
  | ({ result: "ok" } & DiscInfo)
  | ({ result: "wrong_disc" } & DiscInfo)
  | { result: "not_psp" }
  | { result: "damaged"; file: string };

export interface Entry {
  name: string;
  path: string;
  kind: "up" | "dir" | "file";
  size: number;
}

export interface Listing {
  /** The folder listed: what "" stood for, too. */
  path: string;
  entries: Entry[];
}

export interface CoreError {
  code: string;
  message: string;
}

export interface Progress {
  done: number;
  total: number;
}

/** `<data>/setup.json`: how far the first start is. */
export interface SetupState {
  schema: string;
  stage: "copy" | "art" | "build" | "save_import" | "done";
  iso: string | null;
  /** The first start was over and a newer release is building the game again. */
  updating: boolean;
}

export interface ShellInfo {
  version: string;
  /** The language the player set, else this computer's. */
  lang: Lang;
}

interface Tauri {
  core: {
    invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
    convertFileSrc(path: string, protocol: string): string;
  };
  event: { listen<T>(event: string, handler: (event: { payload: T }) => void): Promise<() => void> };
}

declare global {
  interface Window {
    __TAURI__: Tauri;
  }
}

/** The folders and disc images in `path`; the home folder for "". */
/** The folders and the disc images, or with `pack` the zip files, with `mods` the mod packages, with `video` mp4/mkv films. */
export const listDir = (path: string, pack = false, mods = false, video = false): Promise<Listing> =>
  window.__TAURI__.core.invoke("list_dir", video ? { path, pack, video } : mods ? { path, pack, mods } : { path, pack });

export const checkDisc = (path: string): Promise<DiscCheck> => window.__TAURI__.core.invoke("check_disc", { path });

export const setupState = (): Promise<SetupState | null> => window.__TAURI__.core.invoke("setup_state");

/**
 * For data moved to a folder that is not there (`E_DATA_MISSING`): looks again, or starts `anew`. The launcher
 * starts again, so this settles only when it is still missing.
 */
export const reopenData = (anew: boolean): Promise<void> => window.__TAURI__.core.invoke("reopen_data", { anew });

export const copyDisc = (path: string): Promise<void> => window.__TAURI__.core.invoke("copy_disc", { path });

/** Unpacks what the build reads and converts the disc's art, with its texts in `lang`. */
export const convertArt = (lang: Lang): Promise<void> => window.__TAURI__.core.invoke("convert_art", { lang });

export const cancelJob = (): Promise<void> => window.__TAURI__.core.invoke("cancel_job");

export const onProgress = (handler: (progress: Progress) => void): Promise<() => void> =>
  window.__TAURI__.event.listen<Progress>("job-progress", (event) => handler(event.payload));

/** What the progress that follows is about while a game is being started. */
export const onPreparing = (handler: (what: "cars" | "tracks") => void): Promise<() => void> =>
  window.__TAURI__.event.listen<"cars" | "tracks">("play-preparing", (event) => handler(event.payload));

/** A car of the show: its picture's art key, and what the disc says about it. */
export interface Slide {
  key: string;
  name: string | null;
  fact: string | null;
}

export interface BuildProgress {
  phase: string;
  fraction: number;
  /** Seconds still to go, once that can be told. */
  left: number | null;
}

/** Build the game, unless the current build stands. `cancelJob` stops it. */
export const startBuild = (): Promise<void> => window.__TAURI__.core.invoke("start_build");

export const checkBuilder = (): Promise<void> => window.__TAURI__.core.invoke("check_builder");

export const showCars = (): Promise<Slide[]> => window.__TAURI__.core.invoke("show_cars");

/** A car of the game, named as in the player's language. */
export interface Car {
  code: string;
  name: string;
  /** As the game's garage names it. */
  maker: string;
}

/** Every car of the game, by maker and name. */
export const cars = (): Promise<Car[]> => window.__TAURI__.core.invoke("cars");

/** The disc's small picture of a car, or the game's own drawing of it. */
export const carPictureUrl = (code: string, big = false): string =>
  window.__TAURI__.core.convertFileSrc(big ? `${code}.big` : code, "car");

/** The car on the home screen; `drawn` when the game's drawing of it is there, else `onCarDrawn` tells. */
export const homeCar = (): Promise<Car & { drawn: boolean }> => window.__TAURI__.core.invoke("home_car");

/** "" for the default car. */
export const chooseCar = (code: string): Promise<void> => window.__TAURI__.core.invoke("choose_car", { code });

/** The game has drawn the car `code`. */
export const onCarDrawn = (handler: (code: string) => void): Promise<() => void> =>
  window.__TAURI__.event.listen<string>("car-drawn", (event) => handler(event.payload));

export const artPicture = (key: string): Promise<ArrayBuffer> => window.__TAURI__.core.invoke("art_picture", { key });

export const onBuild = (handler: (progress: BuildProgress) => void): Promise<() => void> =>
  window.__TAURI__.event.listen<BuildProgress>("build-progress", (event) => handler(event.payload));

export const shellInfo = (): Promise<ShellInfo> => window.__TAURI__.core.invoke("shell_info");

/** What the update before a game did: mod ids, and the held update to ask about. */
export interface UpdateReport {
  updated: string[];
  kept_old: [string, unknown][];
  failed: [string, unknown][];
  ask: PermissionPrompt | null;
  /** Mods switched off because the server took their version back. */
  pulled?: string[];
  /** Mods brought in by the updates that the Workshop's owner has not signed. */
  unsigned?: string[];
  offline: boolean;
  /** Updates waiting for a yes: they change more than the version in use. */
  widened?: Widening[];
}

/** A mod and what it would change, or newly change. The names of areas are Rust's (`gtcore::areas`). */
export interface Widening {
  id: string;
  name: string;
  version: string;
  areas: string[];
  /** The Workshop's owner has not signed it. */
  unsigned?: boolean;
}

/** A mod of the preset that will not be in the game. */
export type LeftOut = { mod_id: string; name: string } & (
  | { why: "not_installed" | "newer_api" | "older_api" }
  | { why: "needs"; other: string }
  | { why: "no_disc"; game: string }
  | { why: "unknown_disc"; title: string; region: string; version: string; knows: string[] }
  | { why: "convert"; code: string; message: string }
  | { why: "disk_full"; need: number; free: number }
  | { why: "convert_cancelled" }
);

/** A mod needs the image of a disc: the game starts after the player has answered. */
export interface DiscQuestion {
  game: string;
  /** The disc's game as the mod names it. */
  name: string;
  mods: string[];
  /** Megabytes the conversions may write. */
  space: number;
  /** Why the image named before would not do: an `E_DISC_*` code. */
  problem: string | null;
}

/** What the player has answered since he pressed Play. */
export interface DiscAnswers {
  /** The image he picked for a game. */
  picked: Record<string, string>;
  /** Games he plays without. */
  without: string[];
  /** Mods that are to be tried again. */
  retry: LeftOut[];
}

/** How a run of the game ended; with `without` it has not begun: `play` waits to be told that the player knows these mods. */
export type GameEnd =
  | { result: "without"; mods: LeftOut[] }
  | ({ result: "disc" } & DiscQuestion)
  | { result: "closed" }
  | { result: "no_graphics"; log: string }
  | { result: "crashed"; status: string; message: string | null; log: string; mods: string[] };

/** A livery whose car was not in the game; `livery` is null when none of the mod's can be read. */
export interface LiveryProblem {
  mod_id: string;
  name: string;
  livery: string | null;
  id: string | null;
  code: string;
  message: string;
}

/** A track that was not in the game; `track` has its names by language, and is null when its file cannot be read. */
export interface TrackProblem {
  mod_id: string;
  name: string;
  id: string;
  track: Record<string, string> | null;
  code: string;
  message: string;
  /** Bytes on the disk, when there was no room. */
  room: { need: number; free: number } | null;
}

export type PlayOutcome = GameEnd & {
  update: UpdateReport | null;
  liveries: LiveryProblem[];
  tracks: TrackProblem[];
  /** Mods not in the game because the player chose so just now. */
  chosen: LeftOut[];
};

export const onDiscProgress = (handler: (progress: Progress & { name: string }) => void): Promise<() => void> =>
  window.__TAURI__.event.listen<Progress & { name: string }>("disc-progress", (event) => handler(event.payload));

/**
 * Start the game; resolves once it has ended and the window is back. Before that it converts what mods need from a
 * disc image (`onDiscProgress` tells how far, `cancelJob` leaves the mod out), paints the cars of mods' liveries and makes
 * the game's files of mods' tracks: `onPreparing` tells which, `onProgress` how many, `cancelJob` stops it.
 */
export const play = (withoutMods = false, without: LeftOut[] = [], discs: DiscAnswers = { picked: {}, without: [], retry: [] }): Promise<PlayOutcome> =>
  window.__TAURI__.core.invoke("play", { withoutMods, without, discs });

export const openLog = (): Promise<void> => window.__TAURI__.core.invoke("open_log");

export const click = (name: string): Promise<void> => window.__TAURI__.core.invoke("click", { name });

export const homeMusic = (): Promise<void> => window.__TAURI__.core.invoke("home_music");

export const report = (screen: string, key: string, lang: string): Promise<void> =>
  window.__TAURI__.core.invoke("report", { screen, key, lang });

export const quit = (): Promise<void> => window.__TAURI__.core.invoke("quit");

/** A GT Beyond newer than this one. */
export interface Newer {
  version: string;
  /** The first lines of what is new, in English. */
  notes: string | null;
}

/** Null when there is none, or none can be told of now. The look itself is made once a start. */
export const updateLook = (): Promise<Newer | null> => window.__TAURI__.core.invoke("update_look");

/** Downloads and installs it, then starts it: settles only when that fails. `cancelJob` stops it. */
export const updateInstall = (): Promise<void> => window.__TAURI__.core.invoke("update_install");

export const hdPackPage = (): Promise<void> => window.__TAURI__.core.invoke("hd_pack_page");
export const discordPage = (): Promise<void> => window.__TAURI__.core.invoke("discord_page");
export const websitePage = (): Promise<void> => window.__TAURI__.core.invoke("website_page");

export const onNav = (handler: (nav: NavEvent) => void): Promise<() => void> =>
  window.__TAURI__.event.listen<NavEvent>("nav", (event) => handler(event.payload));

/** A controller arrived; its name. */
export const onPad = (handler: (name: string) => void): Promise<() => void> =>
  window.__TAURI__.event.listen<string>("pad", (event) => handler(event.payload));

export interface Source {
  name: string;
  /** A menu key: it stays where it is. */
  fixed: boolean;
}

export interface Binding {
  button: string;
  keys: Source[];
  pads: Source[];
}

export type ScreenMode = "windowed" | "borderless" | "fullscreen";

/** How much of a mod's race track is drawn. */
export type TrackDetail = "full" | "lower";

/** The light on the game's own cars; those of mods always have "modern". */
export type CarLighting = "original" | "modern";

/** What the Options page shows: settings.json, controls.ini and the folders. */
export interface Options {
  enhanced: boolean;
  /** Height of the picture on screen, 0 for the monitor's. */
  resolution: number;
  screen_mode: ScreenMode;
  anisotropy: number;
  fps: number;
  upscale_textures: number;
  clear_air: boolean;
  antialiasing: number;
  colour_grade: number;
  bloom: number;
  vignette: number;
  track_detail: TrackDetail;
  car_lighting: CarLighting;
  /** Part of the name of the card to draw on, "" for the fastest. */
  graphics_card: string;
  pad_deadzone: number;
  steer_sensitivity: number;
  pedal_full_at: number;
  mouse_menu: boolean;
  hd_art: boolean;
  /** An HD texture pack, "" for none. */
  hd_textures: string;
  /** Our own sharper track textures. */
  hd_tracks: boolean;
  /** The player's own intro film, "" for the disc's own. */
  intro_file: string;
  language: Lang;
  controls: Binding[];
  controls_problem: string | null;
  data: string;
  disc: string;
  saves: string;
  converted: string;
  /** Megabytes of files converted from disc images. */
  converted_mb: number;
  /** The mod server, "" for none. */
  server: string;
  /** The launcher's own sound, in per cent. */
  music_volume: number;
  menu_volume: number;
  movable: boolean;
}

export type Change =
  | { setting: "enhanced"; value: boolean }
  | { setting: "resolution"; value: number }
  | { setting: "screen_mode"; value: ScreenMode }
  | { setting: "anisotropy"; value: number }
  | { setting: "fps"; value: number }
  | { setting: "upscale_textures"; value: number }
  | { setting: "clear_air" | "mouse_menu"; value: boolean }
  | { setting: "antialiasing" | "colour_grade" | "bloom" | "vignette"; value: number }
  | { setting: "pad_deadzone" | "steer_sensitivity" | "pedal_full_at"; value: number }
  | { setting: "graphics_card" | "hd_textures"; value: string }
  | { setting: "hd_art" | "hd_tracks"; value: boolean }
  | { setting: "intro_file"; value: string }
  | { setting: "track_detail"; value: TrackDetail }
  | { setting: "car_lighting"; value: CarLighting }
  | { setting: "language"; value: Lang };

export type Bound = { result: "set"; lost: string[] } | { result: "fixed" } | { result: "unknown" };

export type Folder = "data" | "disc" | "saves" | "converted";

export const optionsInfo = (): Promise<Options> => window.__TAURI__.core.invoke("options_info");

/** The names of the graphics cards the game can draw on. */
export const graphicsCards = (): Promise<string[]> => window.__TAURI__.core.invoke("graphics_cards");

export const setOption = (change: Change): Promise<void> => window.__TAURI__.core.invoke("set_option", { change });

/** The launcher's own sound, in per cent, heard at once; `keep` stores it. */
export const setVolumes = (music: number, menu: number, keep: boolean): Promise<void> =>
  window.__TAURI__.core.invoke("set_volumes", { music, menu, keep });

/** HD tracks: what the download and the store are like. */
export interface HdTracksInfo {
  state: "none" | "refused" | "partly" | "downloaded" | "ready" | "newer";
  /** Bytes of a part download that broke off. */
  bytes?: number;
  /** The pinned download number, its size and the room joining needs. */
  number: number;
  size: number;
  room: number;
  /** The pack the store holds, if any. */
  installed: number | null;
  enabled: boolean;
  enhanced: boolean;
  bc7: boolean;
  built: boolean;
}

export const hdTracksInfo = (): Promise<HdTracksInfo> => window.__TAURI__.core.invoke("hd_tracks_info");

/** Downloads (going on from a part) and joins the pinned pack with the disc; `cancelJob` stops it. */
export const hdTracksInstall = (): Promise<void> => window.__TAURI__.core.invoke("hd_tracks_install");

export const hdTracksRemove = (): Promise<void> => window.__TAURI__.core.invoke("hd_tracks_remove");

/** "No thanks": the home card stays away; Options still offers it. */
export const hdTracksRefuse = (): Promise<void> => window.__TAURI__.core.invoke("hd_tracks_refuse");

/** The intro film's channel, TheSuperjohn501. */
export const introChannel = (): Promise<void> => window.__TAURI__.core.invoke("intro_channel");

export const bindControl = (button: string, source: string): Promise<Bound> =>
  window.__TAURI__.core.invoke("bind_control", { button, source });

export const resetControls = (): Promise<void> => window.__TAURI__.core.invoke("reset_controls");

export const capturePad = (on: boolean): Promise<void> => window.__TAURI__.core.invoke("capture_pad", { on });

export const onPadButton = (handler: (source: string) => void): Promise<() => void> =>
  window.__TAURI__.event.listen<string>("pad-button", (event) => handler(event.payload));

export const deleteConverted = (): Promise<void> => window.__TAURI__.core.invoke("delete_converted");

export const openFolder = (which: Folder): Promise<void> => window.__TAURI__.core.invoke("open_folder", { which });

export const moveTarget = (chosen: string): Promise<string> => window.__TAURI__.core.invoke("move_target", { chosen });

/** Moves the data folder and starts the launcher again; `cancelJob` stops it. */
export const moveData = (chosen: string): Promise<void> => window.__TAURI__.core.invoke("move_data", { chosen });

export interface Warning {
  /** A locale key; `other` is its `{other}`. */
  key: string;
  other: string | null;
}

export interface ModCard {
  id: string;
  name: string;
  version: string;
  icon: boolean;
  enabled: boolean;
  unsafe: boolean;
  enhancement: boolean;
  permissions: string[];
  areas: string[];
  warnings: Warning[];
}

export interface PermissionPrompt {
  mod_id: string;
  name: string;
  permissions: string[];
  unsafe: boolean;
  enhancement: boolean;
  areas?: string[];
}

export interface Toggle {
  /** Names of the mods turned on with it. */
  also: string[];
  /** Set when nothing changed because the player has to answer first. */
  prompt: PermissionPrompt | null;
}

export interface PresetCard {
  id: string;
  name: string;
  locked: boolean;
  mods: number;
  /** Its file cannot be read: it can be deleted while in use, nothing else. */
  broken?: boolean;
}

export interface Presets {
  active: string;
  presets: PresetCard[];
}

export interface SharedCard {
  id: string;
  name: string;
  version: string;
  /** What it changes; empty when nobody can tell. */
  areas: string[];
  download: boolean;
  available: boolean;
}

export interface Named {
  id: string;
  name: string;
}

export interface ClashCard {
  first: Named;
  second: Named;
  /** "picture", "sound", "model" and "engine": both replace the same, `second` wins and the game starts all the same. */
  kind: "declared" | "script" | "row" | "file" | "picture" | "sound" | "model" | "engine";
  what: string;
}

export const modIconUrl = (id: string): string => window.__TAURI__.core.convertFileSrc(id, "modicon");

export const listMods = (preset: string): Promise<ModCard[]> => window.__TAURI__.core.invoke("list_mods", { preset });

export const setEnabled = (id: string, enabled: boolean): Promise<Toggle> =>
  window.__TAURI__.core.invoke("set_enabled", { id, enabled });

export const moveMod = (id: string, delta: number): Promise<void> =>
  window.__TAURI__.core.invoke("move_mod", { id, delta });

export const answerPermission = (id: string, accept: boolean): Promise<void> =>
  window.__TAURI__.core.invoke("answer_permission", { id, accept });

export const listPresets = (): Promise<Presets> => window.__TAURI__.core.invoke("list_presets");

export const createPreset = (name: string, copyFrom: string | null): Promise<string> =>
  window.__TAURI__.core.invoke("create_preset", { name, copyFrom });

export const selectPreset = (id: string): Promise<void> => window.__TAURI__.core.invoke("select_preset", { id });

export const deletePreset = (id: string): Promise<void> => window.__TAURI__.core.invoke("delete_preset", { id });

export const shareCode = (preset: string): Promise<string> => window.__TAURI__.core.invoke("share_code", { preset });

export const previewCode = (code: string): Promise<SharedCard[]> =>
  window.__TAURI__.core.invoke("preview_code", { code });

/** The new preset, and the names of its mods that the Workshop's owner has not signed. */
export const applyCode = (code: string, name: string, copyFrom: string | null): Promise<{ id: string; unsigned: string[] }> =>
  window.__TAURI__.core.invoke("apply_code", { code, name, copyFrom });

export const clashes = (preset: string): Promise<ClashCard[]> => window.__TAURI__.core.invoke("clashes", { preset });

/** The names of the game's save folders in `dir`. */
export const findSaves = (dir: string): Promise<string[]> => window.__TAURI__.core.invoke("find_saves", { dir });

export const importSaves = (dir: string): Promise<number> => window.__TAURI__.core.invoke("import_saves", { dir });

/** The save step of the first start is over, imported or skipped. */
export const finishSaveImport = (): Promise<void> => window.__TAURI__.core.invoke("finish_save_import");

export const setServer = (url: string): Promise<void> => window.__TAURI__.core.invoke("set_server", { url });

export interface LessonRun {
  /** The game's `[gtts]` lines: what the script did. */
  trace: string[];
  /** Why the game did not load the script, if it did not. */
  skipped: string | null;
  outcome: GameEnd;
}

/** Best medal of each passed lesson: 1 bronze, 2 silver, 3 gold. */
export type Medals = Record<string, number>;

/** Runs the game with this compiled script alone; resolves when the game is closed. */
export const testLesson = (source: string, adc: number[]): Promise<LessonRun> =>
  window.__TAURI__.core.invoke("test_lesson", { source, adc });
export const lessonMedals = (): Promise<Medals> => window.__TAURI__.core.invoke("lesson_medals");
export const awardMedal = (lesson: string, medal: number): Promise<Medals> =>
  window.__TAURI__.core.invoke("award_medal", { lesson, medal });

/** A mod of the server, beside what the preset in use has of it. */
export interface RemoteCard {
  id: string;
  name: string;
  author: string;
  summary: string;
  latest_version: string;
  unsafe: boolean;
  enhancement: boolean;
  permissions: string[];
  /** From the server's scan; missing from a server older than the list. */
  areas?: string[] | null;
  /** The account that sent it; missing from an older server. */
  publisher?: string | null;
  /** Where the mod says its models and pictures come from. */
  source?: string | null;
  /** The mods it needs; missing in a list of mods and from an older server. One without a name is not in the Workshop. */
  needs?: { id: string; name: string | null; author: string | null }[] | null;
  /** The version the preset runs. */
  installed: string | null;
  update: boolean;
}

export interface WorkshopPage {
  mods: RemoteCard[];
  page: number;
  per_page: number;
  total: number;
}

export interface Added {
  added: Named[];
  prompt: PermissionPrompt | null;
}

export type ReviewState = "pending" | "approved" | "rejected";

export interface Published {
  id: string;
  version: string;
  review_state: ReviewState;
  review_reason: string | null;
}

export interface Submission extends Published {
  name: string;
  pulled: boolean;
}

export const workshopSearch = (query: string, page: number): Promise<WorkshopPage> =>
  window.__TAURI__.core.invoke("workshop_search", { query, page });
export const workshopMod = (id: string): Promise<RemoteCard> => window.__TAURI__.core.invoke("workshop_mod", { id });
export const workshopIcon = (id: string, version: string): Promise<ArrayBuffer> =>
  window.__TAURI__.core.invoke("workshop_icon", { id, version });
export const workshopInstall = (id: string): Promise<Added> => window.__TAURI__.core.invoke("workshop_install", { id });
export const workshopPrompt = (ids: string[]): Promise<PermissionPrompt | null> =>
  window.__TAURI__.core.invoke("workshop_prompt", { ids });
export const workshopInstallFile = (path: string): Promise<Named> =>
  window.__TAURI__.core.invoke("workshop_install_file", { path });
/** What installing the package file would add to the preset; installs nothing. */
export const workshopFilePlan = (path: string): Promise<Widening[]> =>
  window.__TAURI__.core.invoke("workshop_file_plan", { path });
/** `accept`: the updates that change more which the player said yes to. */
export const workshopUpdate = (accept: Widening[] = []): Promise<UpdateReport> =>
  window.__TAURI__.core.invoke("workshop_update", { accept: accept.map(({ id, version }) => [id, version]) });
/** What installing a mod would add to the preset; downloads it, installs nothing. */
export const workshopPlan = (id: string): Promise<Widening[]> => window.__TAURI__.core.invoke("workshop_plan", { id });
/** Opens the page where a newer GT Beyond is had. */
export const updatePage = (): Promise<void> => window.__TAURI__.core.invoke("update_page");
export const workshopAccount = (): Promise<string | null> => window.__TAURI__.core.invoke("workshop_account");
export const workshopSignIn = (): Promise<string> => window.__TAURI__.core.invoke("workshop_sign_in");
export const workshopPublish = (folder: string): Promise<Published> =>
  window.__TAURI__.core.invoke("workshop_publish", { folder });
export const workshopMine = (): Promise<Submission[]> => window.__TAURI__.core.invoke("workshop_mine");
