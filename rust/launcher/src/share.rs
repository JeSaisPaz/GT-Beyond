//! Share codes: `GTB1-` and Crockford base32 of a zstd frame holding one
//! `id version sha256` line per mod, in load order. A code is not trusted: it
//! can only name mods, which come from the server with exactly that checksum.

use std::io::{Read, Write};

use gtcore::launch::{BUILTIN_MODS, E_PROFILE_MOD_MISSING, Library, ModPin, ProfileConfig};
use gtcore::manifest::is_release_version;
use gtcore::{CoreError, Manifest, Result, resolve};

use crate::integrity::installed_sha;
use workshop_client::source::{E_MOD_UNAVAILABLE, ModSource, RemoteVersion};
use crate::state::LauncherState;
use crate::update::{
    MAX_MODS, Staging, UpdateCheck, backup, changeable, check_id, check_remote, freeze_pins, is_sha256,
};

pub const E_SHARE_CODE: &str = "E_SHARE_CODE";

const PREFIX: &str = "GTB1-";
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// Longest code accepted and most text it may unpack to; 64 mods need a third.
const MAX_CODE_CHARS: usize = 16 * 1024;
const MAX_TEXT_BYTES: u64 = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SharedMod {
    pub id: String,
    pub version: String,
    pub sha256: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SharePlan {
    /// Every mod of the code, in load order.
    pub mods: Vec<SharedMod>,
    /// What has to be downloaded.
    pub install: Vec<RemoteVersion>,
    /// What cannot be had; nothing is installed while this is not empty.
    pub unavailable: Vec<SharedMod>,
}

fn bad(why: impl std::fmt::Display) -> CoreError {
    CoreError::new(E_SHARE_CODE, format!("not a usable share code: {why}"))
}

fn base32(bytes: &[u8]) -> String {
    let (mut out, mut held, mut bits) = (String::from(PREFIX), 0u32, 0u32);
    for &byte in bytes {
        held = (held << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[(held >> bits) as usize & 31] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[(held << (5 - bits)) as usize & 31] as char);
    }
    out
}

/// Accepts what a person types: any case, dashes, spaces, `I L O` for `1 1 0`.
fn unbase32(code: &str) -> Result<Vec<u8>> {
    let code = code.trim();
    let prefix = code.get(..PREFIX.len()).filter(|p| p.eq_ignore_ascii_case(PREFIX));
    if prefix.is_none() {
        return Err(bad(format!("it does not start with {PREFIX}")));
    }
    let (mut out, mut held, mut bits) = (Vec::new(), 0u32, 0u32);
    for c in code[PREFIX.len()..].bytes() {
        if c == b'-' || c.is_ascii_whitespace() {
            continue;
        }
        let c = match c.to_ascii_uppercase() {
            b'I' | b'L' => b'1',
            b'O' => b'0',
            c => c,
        };
        let value = ALPHABET.iter().position(|&a| a == c).ok_or_else(|| bad("it holds another character"))?;
        held = (held << 5) | value as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
        }
    }
    Ok(out)
}

fn decode(code: &str) -> Result<Vec<SharedMod>> {
    if code.len() > MAX_CODE_CHARS {
        return Err(bad("it is too long"));
    }
    let bytes = unbase32(code)?;
    if bytes.is_empty() {
        return Err(bad("it is empty"));
    }
    let mut text = String::new();
    zstd::stream::read::Decoder::new(bytes.as_slice())
        .and_then(|decoder| decoder.take(MAX_TEXT_BYTES + 1).read_to_string(&mut text))
        .map_err(|_| bad("it is damaged or incomplete"))?;
    if text.len() as u64 > MAX_TEXT_BYTES {
        return Err(bad("it holds too much"));
    }
    let mut mods: Vec<SharedMod> = Vec::new();
    for line in text.lines() {
        let [id, version, sha256] = line.split(' ').collect::<Vec<_>>()[..] else {
            return Err(bad("a line is not 'id version checksum'"));
        };
        check_id(id).map_err(bad)?;
        if !is_release_version(version) || !is_sha256(sha256) {
            return Err(bad(format!("the version or checksum of '{id}' is wrong")));
        }
        if mods.len() == MAX_MODS || mods.iter().any(|m| m.id == id) {
            return Err(bad("it lists too many mods, or one twice"));
        }
        mods.push(SharedMod { id: id.into(), version: version.into(), sha256: sha256.into() });
    }
    Ok(mods)
}

/// The code of a preset: the versions it runs and the checksums of their packages.
pub fn encode_share(profile: &ProfileConfig, library: &Library) -> Result<String> {
    let unordered = profile.enabled.iter().filter(|id| !profile.order.contains(id));
    let mut text = String::new();
    let mut count = 0;
    for id in profile.order.iter().chain(unordered).filter(|id| !BUILTIN_MODS.contains(&id.as_str())) {
        let pin = profile.pins.get(id).map(|p| p.version.as_str());
        let manifest = library.get(id, pin).ok_or_else(|| {
            CoreError::new(E_PROFILE_MOD_MISSING, format!("enabled mod '{id}' is not installed")).with_mod(id)
        })?;
        let sha = installed_sha(manifest).ok_or_else(|| {
            let message = format!("mod '{id}' was installed from a folder and cannot be shared");
            CoreError::new(E_SHARE_CODE, message).with_mod(id)
        })?;
        text.push_str(&format!("{id} {} {sha}\n", manifest.version));
        count += 1;
    }
    if count > MAX_MODS {
        return Err(CoreError::new(E_SHARE_CODE, format!("a code holds at most {MAX_MODS} mods")));
    }
    let frame = zstd::stream::write::Encoder::new(Vec::new(), 19)
        .and_then(|mut encoder| {
            // So that a mistyped code is noticed.
            encoder.include_checksum(true)?;
            encoder.write_all(text.as_bytes())?;
            encoder.finish()
        })
        .map_err(|e| CoreError::new(E_SHARE_CODE, e.to_string()))?;
    Ok(base32(&frame))
}

/// What pasting `code` would do. Installs nothing.
pub fn plan_share(code: &str, src: &dyn ModSource, library: &Library) -> Result<SharePlan> {
    let mods = decode(code)?;
    let (mut install, mut unavailable) = (Vec::new(), Vec::new());
    for m in &mods {
        match library.get(&m.id, Some(&m.version)) {
            Some(installed) if installed_sha(installed).as_ref() == Some(&m.sha256) => {}
            // Another copy under that version is installed; it is left alone.
            Some(_) => unavailable.push(m.clone()),
            None => match src.exact(&m.id, &m.version)? {
                Some(v) if v.sha256 == m.sha256 => {
                    check_remote(&v, &m.id)?;
                    install.push(v);
                }
                _ => unavailable.push(m.clone()),
            },
        }
    }
    Ok(SharePlan { mods, install, unavailable })
}

/// The mods of a share code, those that were missing checked and waiting beside the library.
pub struct Shared {
    check: UpdateCheck,
    mods: Vec<SharedMod>,
    staging: Staging,
    manifests: Vec<Manifest>,
}

/// Downloads what `plan` lacks.
pub fn fetch_share(plan: &SharePlan, src: &dyn ModSource, check: UpdateCheck) -> Result<Shared> {
    if !plan.unavailable.is_empty() {
        let list: Vec<String> = plan.unavailable.iter().map(|m| format!("{} {}", m.id, m.version)).collect();
        return Err(CoreError::new(E_MOD_UNAVAILABLE, format!("not available: {}", list.join(", "))));
    }
    let mut staging = Staging::new(&check.mods_dir)?;
    let mut manifests = Vec::new();
    for m in &plan.mods {
        let manifest = match plan.install.iter().find(|v| v.id == m.id && v.version == m.version) {
            Some(v) if v.sha256 == m.sha256 => {
                let fetched = staging.fetch(src, &m.id, v);
                staging.or_keep(fetched)?
            }
            _ => check
                .library
                .get(&m.id, Some(&m.version))
                .filter(|installed| installed_sha(installed).as_ref() == Some(&m.sha256))
                .cloned()
                .ok_or_else(|| {
                    CoreError::new(E_MOD_UNAVAILABLE, format!("not available: {} {}", m.id, m.version))
                })?,
        };
        manifests.push(manifest);
    }
    // Missing dependencies, cycles and clashes: nothing is installed or saved
    // unless the preset can then be started.
    resolve(&manifests, &[], "")?;
    Ok(Shared { check, mods: plan.mods.clone(), staging, manifests })
}

impl Shared {
    /// Nothing is installed; the server need not send the downloads again.
    pub fn keep(&self) {
        self.staging.keep_all();
    }

    /// Makes the active preset hold exactly these mods. Its save is backed up first. Returns the names of the
    /// downloaded mods that the Workshop's owner has not signed.
    pub fn install(self, state: &mut LauncherState) -> Result<Vec<String>> {
        let Self { check, mods, staging, manifests } = self;
        check.same_library(state).inspect_err(|_| staging.keep_all())?;
        let mut preset = state.active_profile_config()?;
        changeable(&preset)?;
        freeze_pins(state)?;
        let unsigned = manifests.iter().filter(|m| staging.unsigned(m)).map(|m| m.name.clone()).collect();
        staging.commit(state, &manifests)?;
        backup(state, &preset.id)?;
        preset.enabled = mods.iter().map(|m| m.id.clone()).collect();
        preset.order = preset.enabled.clone();
        preset.pins = mods
            .iter()
            .map(|m| (m.id.clone(), ModPin { version: m.version.clone(), sha256: Some(m.sha256.clone()) }))
            .collect();
        state.store.save(&preset)?;
        let added: Vec<_> =
            mods.iter().filter_map(|m| state.library.get(&m.id, Some(&m.version)).cloned()).collect();
        // Stops at the first mod the player has to be asked about.
        let _ = added.iter().all(|m| state.require_permission(m));
        Ok(unsigned)
    }
}

/// [`fetch_share`] and [`Shared::install`] into the active preset.
pub fn apply_share(plan: &SharePlan, src: &dyn ModSource, state: &mut LauncherState) -> Result<Vec<String>> {
    changeable(&state.active_profile_config()?)?;
    fetch_share(plan, src, UpdateCheck::new(state, &state.active_profile)?)?.install(state)
}
