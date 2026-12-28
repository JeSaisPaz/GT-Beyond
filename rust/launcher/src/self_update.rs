//! GT Beyond's own update: which program it replaces, and how the new one takes its place. The window looks for it,
//! downloads it and checks its signature (`ipc::self_update`). [`crate::update`] is about mods.

use std::env;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use gtcore::{CoreError, Result};

use crate::data_move::{sync_file, sync_folder};
use crate::setup::SpaceProbe;

/// The folder of the program cannot be written. The message is its path alone.
pub const E_UPDATE_FOLDER: &str = "E_UPDATE_FOLDER";
pub const E_UPDATE_SPACE: &str = "E_UPDATE_SPACE";
/// What arrived is not signed by us, or not for the version announced.
pub const E_UPDATE_SIGNATURE: &str = "E_UPDATE_SIGNATURE";
pub const E_UPDATE_DOWNLOAD: &str = "E_UPDATE_DOWNLOAD";
pub const E_UPDATE_IO: &str = "E_UPDATE_IO";

/// Free space a setup needs: it unpacks about 700 MB, once into the temporary folder and once over the old program,
/// and a setup that runs out of it leaves a broken one.
const SETUP_ROOM: u64 = 1 << 30;

/// What this program was started as.
#[derive(Debug, Clone, Default)]
pub struct Started {
    /// It comes out of a setup or an AppImage of a release.
    pub released: bool,
    pub exe: PathBuf,
    /// `GT_BEYOND_NO_UPDATE`: for packagers, and for our tests.
    pub no_update: Option<OsString>,
    /// What an AppImage tells the program in it: its own file, and where its content is.
    pub appimage: Option<OsString>,
    pub appdir: Option<OsString>,
}

impl Started {
    pub fn now(released: bool) -> Self {
        Self {
            released,
            exe: env::current_exe().unwrap_or_default(),
            no_update: env::var_os("GT_BEYOND_NO_UPDATE"),
            appimage: env::var_os("APPIMAGE"),
            appdir: env::var_os("APPDIR"),
        }
    }

    /// The program an update replaces: the AppImage, or the installed one. `None` where GT Beyond does not look for
    /// updates: switched off, a development build, or a copy that neither came out of an AppImage nor was installed.
    pub fn replaceable(&self) -> Option<PathBuf> {
        if !self.released || self.no_update.as_ref().is_some_and(|v| !v.is_empty()) {
            return None;
        }
        self.own_file()
    }

    #[cfg(not(windows))]
    fn own_file(&self) -> Option<PathBuf> {
        // Another AppImage, a terminal say, leaves its own two to what is started from it.
        let inside = fs::canonicalize(self.appdir.as_ref()?).ok()?;
        fs::canonicalize(&self.exe).ok().filter(|exe| exe.starts_with(inside))?;
        // The file itself: a link to it stays one.
        fs::canonicalize(self.appimage.as_ref()?).ok().filter(|file| file.is_file())
    }

    /// The setup goes where Windows says GT Beyond is installed, so a copy elsewhere must not start it.
    #[cfg(windows)]
    fn own_file(&self) -> Option<PathBuf> {
        let exe = fs::canonicalize(&self.exe).ok()?;
        let installed = fs::canonicalize(installed_folder()?).ok()?;
        (exe.parent() == Some(&installed)).then_some(exe)
    }
}

/// Where the setup installed GT Beyond, read as the next setup does (`GetPreviousInstallLocation`).
#[cfg(windows)]
fn installed_folder() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows_sys::w;

    let mut text = [0u16; 1024];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: the buffer is as long as said, and both names are constants that end in 0.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\GT Beyond"),
            w!("UninstallString"),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return None;
    }
    let length = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    let quoted = OsString::from_wide(&text[..length]).into_string().ok()?;
    Path::new(quoted.trim_matches('"')).parent().map(Path::to_path_buf)
}

/// Before anything is downloaded: whether the new program could take the place of `program`.
pub fn check_place(program: &Path, space: &dyn SpaceProbe) -> Result<()> {
    let folder = program.parent().unwrap_or(program);
    let room = |dir: &Path, need: u64| match space.free(dir)? {
        free if free < need => {
            let message = format!("{}: {} MB free, {} MB needed", dir.display(), free >> 20, need >> 20);
            Err(CoreError::new(E_UPDATE_SPACE, message))
        }
        _ => Ok(()),
    };
    if cfg!(windows) {
        room(&env::temp_dir(), SETUP_ROOM)?;
        return room(folder, SETUP_ROOM);
    }
    let part = part_of(program);
    File::create(&part).and_then(|_| fs::remove_file(&part)).map_err(|e| io_error(program, e))?;
    room(folder, fs::metadata(program).map_err(|e| io_error(program, e))?.len())
}

/// Puts the new AppImage in the place of `program`: written beside it and through to the disk first, so that a full
/// disk or a power cut leaves the one or the other whole.
pub fn replace(program: &Path, new: &[u8]) -> Result<()> {
    // The feed is not signed: it could name our setup for Windows here.
    if !new.starts_with(b"\x7fELF") {
        return Err(CoreError::new(E_UPDATE_SIGNATURE, "the update is not an AppImage"));
    }
    let part = part_of(program);
    let write = || -> io::Result<()> {
        let mut file = File::create(&part)?;
        file.write_all(new)?;
        file.set_permissions(fs::metadata(program)?.permissions())?;
        sync_file(&file, &part)?;
        fs::rename(&part, program)
    };
    write().map_err(|e| {
        let _ = fs::remove_file(&part);
        io_error(program, e)
    })?;
    // The new program is there whether or not its name is on the disk yet.
    let _ = program.parent().map(sync_folder);
    Ok(())
}

fn part_of(program: &Path) -> PathBuf {
    let mut name = program.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

/// What a failed write beside `program` means to the player.
fn io_error(program: &Path, e: io::Error) -> CoreError {
    let folder = program.parent().unwrap_or(program).display().to_string();
    match e.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => CoreError::new(E_UPDATE_SPACE, format!("{folder}: {e}")),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => CoreError::new(E_UPDATE_FOLDER, folder),
        _ => CoreError::new(E_UPDATE_IO, format!("{folder}: {e}")),
    }
}
