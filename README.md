# GT Beyond

Gran Turismo PSP as a native PC game for Windows and Linux. No emulator: the launcher builds the
game on your own computer from your own disc image, and adds sharper graphics, controller and mouse
support, mods and presets.

**[Website](https://gtbeyond.android-dev-network.win) · [Discord](https://discord.gg/bjzzBpYZb8) · [Download](https://github.com/JeSaisPaz/GT-Beyond/releases) · [Make mods with GT Beyond Studio](https://github.com/JeSaisPaz/GT-Beyond-Studio)**

**This is a public beta.** Expect faults, and keep a copy of saves you care about.

**You need your own disc: Gran Turismo PSP, EU, UCES01245, version 2.00. No game data is included or can be provided.** The UMD and the PlayStation Store releases of that version all work.

A free fan project. It is not made, endorsed or supported by Sony Interactive Entertainment or
Polyphony Digital. Gran Turismo and all car, maker and sponsor names and logos belong to their owners.

## What is in it

- **The whole single player game:** races, time and drift trials, Driving Challenges, dealers, garage,
  replays. Saves of a PSP or PPSSPP can be imported.
- **Two looks.** Enhanced, what you start with, draws on your graphics card: higher resolution, more than 60
  pictures a second, anti-aliasing, sharper textures, less haze ("Clear air"). Original draws every pixel as
  the PSP did; a PC without a suitable graphics driver shows it and says so.
- **HD art:** menus, logos, gauges and text redrawn as vector drawings, as sharp as your screen.
- **HD textures:** use your own copy of the texture pack by Hanz0. It is not included.
- **Controls:** keyboard, Xbox and PlayStation controllers with analogue pedals on R2 and L2, mouse in
  the menus. Everything can be changed in the launcher, most of it in the game too, also during a race.
- **More pages in the main menu:** a music player with the game's tracks and your own files, a photo mode for
  races, replays and the cars of your garage, a benchmark that also finds the best settings for your PC, and the
  list of your mods with their switches.
- **Mods:** the Workshop installs mods other players made. A preset keeps a set of mods with its own
  save, and a share code gives it to a friend.
- **Learn GTTS:** short lessons in the scripting language mods are written in, tested in your game.
- The launcher speaks English, Spanish, French and Chinese. Any car of the game can stand on its home screen.

## Known problems

- **Untested:** Intel graphics cards, and Linux on a real desktop (so far only Ubuntu 22.04 in a
  container and Debian under Windows). Tested: Windows with an NVIDIA and a built-in AMD card.
- Playing together (Ad hoc) is not there yet; the game says so.
- Not every one of the over 800 cars, and not every challenge, has been played to the end.
- Photos, car paint and tracks stay as on the PSP without an HD texture pack.
- A mod that breaks the game's own data can still end the game. "Play without mods" starts it again.
- The programs are not signed, so Windows warns at the first start.

Newer ones are in the [issues](https://github.com/JeSaisPaz/GT-Beyond/issues) and in the notes of each
release.

## What you need

- An `.iso` image of your disc. Other formats (CSO and others) are refused.

| | Minimum: 720p | Recommended: 1080p to 4K |
|---|---|---|
| Graphics, with Vulkan | about the speed of the AMD graphics built into a Ryzen 7000 desktop processor | a card of its own: GTX 1060 or as fast for 1080p, RTX 2070 SUPER or as fast for 4K |
| Processor, 64-bit | 2 cores | 4 cores |
| Memory | 4 GB | 8 GB |
| Free disk space | 4 GB | 4 GB, on an SSD |
| 64-bit system | Windows 10, or Linux as new as Ubuntu 22.04 | Windows 11, or Linux as new as Ubuntu 22.04 |

Measured in a race with 0.6.0: the graphics built into a Ryzen 7 7800X3D reach full speed in 720p and about 65 % in
1080p, an RTX 2070 SUPER reaches full speed in 4K with room to spare. The game used less than 1 GB of memory. The other
values are estimates. A PC without Vulkan plays with the look "Original".

## Install

Download the file for your system from the Releases page, and compare its checksum with
`SHA256SUMS`.

- **Windows:** run the installer. It is not signed, so Windows SmartScreen warns about it: choose
  "More info", then "Run anyway". If WebView2 is missing, the installer downloads it.
- **Linux:** make the AppImage executable (`chmod +x GT-Beyond*.AppImage`) and run it.

If the window stays blank on Linux, start the launcher with `--safe-graphics`.

At each start GT Beyond looks on GitHub for a newer version and offers it on the home screen; nothing is installed
until you choose "Update now". The setting `GT_BEYOND_NO_UPDATE=1` in the environment switches this off.

## First start

1. Choose your `.iso`. The launcher checks that it is the right disc and undamaged; if it is not,
   it says why and writes nothing.
2. It copies the data it needs. The image is not needed afterwards.
3. It builds the game from that data, once. This takes a few minutes, on an older processor much
   longer. The computer stays usable, and closing the window is safe: the next start continues.
4. You can import a PSP or PPSSPP save.

## Where your data is

- Windows: `%LOCALAPPDATA%\GT Beyond\data`
- Linux: `~/.local/share/GT Beyond`

The folder can be changed on the first screen, or with the `GT_BEYOND_HOME` environment variable.
It holds the copied disc data, the built game, your mods, presets and saves. Deleting it removes
all of them.

## Removing GT Beyond

Your saves stay (the `SAVEDATA` folders, their backups and what mods stored); everything else
GT Beyond made is removed.

- **Windows:** uninstall GT Beyond in Settings > Apps and tick "Delete the application data".
- **Linux:** close GT Beyond, run `"./GT Beyond"*.AppImage --uninstall`, then delete the AppImage.

## Report a problem

Open an [issue](https://github.com/JeSaisPaz/GT-Beyond/issues/new) and say:

1. what you did, what happened, and what you expected;
2. the version (on the home screen), your system and your graphics card;
3. whether it also happens without mods, and with the look Original.

Add `play.log` from the `logs` folder of your data folder (`build.log` if the build failed). Never
attach the disc image, files from it, or anything from the `disc` and `build` folders.

A wrong translation: "Report a wrong text" in the launcher, or an issue.

## Building the launcher

Rust 1.99 or newer, Node.js, and on Linux `libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev`.

```sh
npm ci --prefix rust/launcher/ui
cargo run --manifest-path rust/Cargo.toml -p launcher --bin gt-beyond
third_party/build_ffmpeg.sh    # the music decoder
```

This starts the launcher alone. To build the game it also needs the game source, which every release
carries and which is made from the other repository,
[GT-PSP-Decomp](https://github.com/JeSaisPaz/GT-PSP-Decomp): the decompiled game, the runtime, and the
[guide to writing mods](https://github.com/JeSaisPaz/GT-PSP-Decomp/blob/main/docs/modding.md).
The tests: `npm test --prefix rust/launcher/ui` and `cargo test --manifest-path rust/Cargo.toml`.

## Licence

MITNC-1.0, "MIT + NO CLAUDE" (see [LICENSE](LICENSE)). Third-party parts keep their own
licences: [THIRD_PARTY.md](THIRD_PARTY.md).
