//! The car on the home screen: the game's cars with their names and small pictures, read from the
//! player's disc as they are asked for, and the game's own drawing of the one chosen.

use std::fs;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use gtcore::art::{ListedCar, Vol, car_list, car_picture, picture_png};
use gtcore::settings::{Settings, system_language};
use gtcore::{CoreError, Result};
use launcher::portrait::{Pause, Portraits, portrait_file, shown_car};
use serde::Serialize;
use tauri::http::{Request, Response, StatusCode, header};
use tauri::{AppHandle, Emitter, Manager, UriSchemeContext, UriSchemeResponder, Wry};

use super::setup::{Launcher, data_dir};

const E_CAR: &str = "E_CAR";
const E_JOB: &str = "E_JOB";

/// The disc's volume, opened at the first question, and the drawing in hand.
#[derive(Default)]
pub struct Cars {
    vol: Mutex<Option<Vol>>,
    portraits: Portraits,
}

impl Cars {
    fn with<T>(&self, data: &Path, work: impl FnOnce(&mut Vol) -> Result<T>) -> Result<T> {
        let mut vol = self.vol.lock().unwrap_or_else(PoisonError::into_inner);
        if vol.is_none() {
            *vol = Some(Vol::open(&data.join("disc/PSP_GAME/USRDIR/GT.VOL"))?);
        }
        work(vol.as_mut().expect("opened above"))
    }

    fn list(&self, data: &Path) -> Result<Vec<ListedCar>> {
        let lang = Settings::load(&data.join("settings.json")).map_or_else(|_| system_language(), |s| s.language);
        self.with(data, |vol| car_list(vol, lang))
    }

    /// Ends the drawing in hand; none starts while the pause lives.
    pub fn pause(&self) -> Pause<'_> {
        self.portraits.pause()
    }

    /// Closes the disc's volume (to move the data folder).
    pub fn close(&self) {
        *self.vol.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

#[derive(Serialize)]
pub struct HomeCar {
    #[serde(flatten)]
    car: ListedCar,
    /// The game's drawing is there; else `car-drawn` tells when it is.
    drawn: bool,
}

async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|e| CoreError::new(E_JOB, e.to_string()))?
}

/// Every car of the game, by maker and name.
#[tauri::command]
pub async fn cars(app: AppHandle) -> Result<Vec<ListedCar>> {
    off_thread(move || app.state::<Cars>().list(&data_dir()?)).await
}

/// The car on the home screen. Has the game draw it when it is not drawn yet: `car-drawn` names it then.
#[tauri::command]
pub async fn home_car(app: AppHandle) -> Result<HomeCar> {
    off_thread(move || {
        let data = data_dir()?;
        let chosen = app.state::<Launcher>().with(&data, |state| Ok(state.car.clone()))?;
        let list = app.state::<Cars>().list(&data)?;
        let car = shown_car(&list, &chosen).ok_or_else(|| CoreError::new(E_CAR, "the disc has no cars"))?.clone();
        let drawn = portrait_file(&data, &car.code).is_file();
        if !drawn {
            let code = car.code.clone();
            std::thread::spawn(move || {
                if app.state::<Cars>().portraits.draw(&data, &code) {
                    // The window being gone is not the drawing's problem.
                    let _ = app.emit("car-drawn", code);
                }
            });
        }
        Ok(HomeCar { car, drawn })
    })
    .await
}

/// Puts a car on the home screen; "" for the default one.
#[tauri::command]
pub async fn choose_car(app: AppHandle, code: String) -> Result<()> {
    off_thread(move || app.state::<Launcher>().with(&data_dir()?, |state| state.set_car(&code))).await
}

/// `car://localhost/<code>`: the disc's small picture of a car; `<code>.big`: the game's drawing of it.
pub fn serve_car(context: UriSchemeContext<'_, Wry>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    let app = context.app_handle().clone();
    let name = request.uri().path().trim_start_matches('/').to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let picture = || {
            let data = data_dir().ok()?;
            let (code, big) = name.strip_suffix(".big").map_or((name.as_str(), false), |code| (code, true));
            // Codes become file names.
            if !code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return None;
            }
            if big {
                fs::read(portrait_file(&data, code)).ok()
            } else {
                // Converted outside the lock: a page of the list asks for many at once.
                let read = app.state::<Cars>().with(&data, |vol| vol.read(&car_picture(code)));
                read.and_then(|bytes| picture_png(&bytes)).ok()
            }
        };
        let response = match picture() {
            Some(bytes) => Response::builder()
                .header(header::CONTENT_TYPE, "image/png")
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(bytes),
            None => Response::builder().status(StatusCode::NOT_FOUND).body(Vec::new()),
        };
        responder.respond(response.expect("static headers"));
    });
}
