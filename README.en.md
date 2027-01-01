<p align="center"><img src="assets/eklypse.png" width="150" alt=""></p>
<h1 align="center">Eklypse</h1>
<p align="center">Keeps the last seconds of your game, and stays out of its way.</p>
<p align="center"><a href="README.md">Español</a></p>

![Eklypse's home page while a game is being captured](docs/capturas/inicio-en.png)

Eklypse recognizes the game you open and keeps its last seconds in memory. When something good happens, press **Alt+F8** and the clip is yours. It's written in Rust for Windows 10 and 11.


## What it does

- **Finds games on its own.** It reads what you installed with Steam, Epic, GOG, Xbox and other stores, and recognizes the rest by their engine. You can also add them yourself.
- **Dresses up as each game.** It takes the colors from the cover and tints the window with them. If you'd rather use your own, there are eight fixed pairs and you can pick any other.
- **Clips and long recordings.** From 5 seconds to 10 minutes back, or an open-ended recording with **Alt+F7**.
- **Screenshots.** Press **Alt+F6** over the game. If you want the shortcut always at hand, turn it on outside games too.
- **Clips you can find.** Give them titles, sort them into folders and search by game, date, length or type. One key takes you back to the last one you watched.
- **A comfortable viewer.** Go from clip to clip without returning to the list, in full screen if you like, with a slider that never touches the trim.
- **Your controls on the video.** Keyboard, mouse or controller, drawn in a corner and lighting up as you use them. If you like, the same clip is saved without them too.
- **You choose what's heard.** Out of the box you hear everything that plays, calls included. The game, your voice and every program, such as your calls or your music, each with its own switch and volume. What's on is heard and what's off isn't, even if it's playing. You can change it mid-game, and each one can also have its own track for editing later.
- **The game or the whole desktop.** To record something else, switch to the full screen. When you quit Eklypse it goes back to games, unless you ask it to stay that way.
- **Lossless trimming.** The editor cuts the video without encoding it again. Save the change to the same clip or to a copy.
- **Trimmed too much? Go back.** The full clip is kept for 7 days and comes back from the trim itself. You can change how long, or turn it off.
- **Change the sound of a finished clip.** As a whole or, if you recorded everything on its own track, track by track: the game, your voice, the call.
- **Leaving the game doesn't cut the recording.** Its last frame stays with a notice on top, the sound goes on and your other windows don't show.
- **Local profiles.** Each one keeps its quality, shortcuts, look and folder, and has an emblem you draw. A game can switch to its own when it opens.
- **Motion your way.** Turn animations off by group, speed them up, or follow what Windows says.
- **Nothing leaves your computer.** No accounts, no telemetry. There are only two possible connections: asking Steam for missing covers and checking GitHub for a new version. You can turn both off.
- **It updates itself, if you want.** It tells you, shows how much it has downloaded, and keeps your clips, profiles and settings.

| | |
| --- | --- |
| ![Clips](docs/capturas/clips.png) | ![Editor](docs/capturas/editor.png) |
| ![Games](docs/capturas/juegos.png) | ![Profiles](docs/capturas/perfiles.png) |
| ![Controls on the clip](docs/capturas/controles.png) | ![Recording the desktop](docs/capturas/escritorio.png) |
| ![Sound settings](docs/capturas/sonido.png) | ![Look settings](docs/capturas/ajustes.png) |

The games in the pictures don't exist: they come from demo mode (`eklypse --demo`).

## What it costs

Measured on a four-core laptop from 2017 with Windows 10, capturing a real game at 1080p and 60 with 30-second clips. The percentage is of the whole processor.

| | Memory | Processor |
| --- | --- | --- |
| Waiting for a game | 6 MB | 0.0% |
| Capturing the game, your voice and another program | 6 + 177 MB | 1 to 2% |
| Window open and idle | 51 MB more | under 0.1% |

These come from one computer. Of the 177 MB, 55 are the 30 seconds of video at medium quality, and almost all the rest is what the graphics driver asks for. Drawing the controls hardly changes them. Saving each clip both with and without them does: that's two videos at once, so those 55 MB become 110 and the processor works about half as hard again. The program is 10 MB and needs nothing else installed.

## How it gets there

- **The graphics card does the work.** Capture, color conversion and compression happen on the GPU, with the video encoder it already has.
- **Everything lives just long enough.** The resident process loads nothing graphical. The recorder is born and dies with the game, and the window only exists while you look at it.
- **It waits instead of asking.** Windows tells it when the active window changes; there's no loop watching processes.
- **Saving is copying.** The seconds are already compressed in memory, so a clip is written right away.
- **It doesn't touch games.** It injects no code and reads none of their memory.

Details are in [docs/ARQUITECTURA.md](docs/ARQUITECTURA.md) (in Spanish).

## Install

Download the installer, `Eklypse-…-Setup.exe`, from [Releases](https://github.com/Xarvx/Eklypse/releases) and open it. It doesn't ask for administrator rights. It adds shortcuts to the desktop and the Start menu, and you can remove it from Windows' apps without touching your clips.

If you'd rather not install anything, there's a zip in the same place: unzip it anywhere and open `eklypse.exe`.

It isn't signed yet, so Windows may warn you the first time. Each file has its SHA-256 hash next to it, so you can check it's the original, and you can build it yourself if you prefer.

### Coming from 0.2.0

Quit Eklypse and open the installer. It finds your profiles, settings and clips, and saves a copy in `%APPDATA%\Eklypse\backups` before changing anything. If you kept clips in a folder that's no longer in your profile, add it in Settings, under Saving.

### Build

You need [Rust](https://rustup.rs) and Visual Studio's C++ tools.

```powershell
git clone https://github.com/Xarvx/Eklypse
cd Eklypse
cargo build --profile dist
.\target\dist\eklypse.exe
```

## Known limits

- With the game in the background you get its last frame, not what happens in it. On Windows 10 it captures the screen, and otherwise the clip would show your other windows. If that's what you want, choose the whole desktop.
- Without a long recording running, that still frame takes up half the clip at most. That way your last plays are still there when you come back.
- The volume of each track can only be changed in clips recorded with "Each source on its own track", which is off by default. In the rest you change the whole clip.
- Recording the desktop covers the main screen only. Any others are left out.
- The controls also light up with what you type inside the game, such as chat. They stay dark in games opened as administrator, because Windows won't tell other programs about them.
- The controller has to be Xbox-compatible. A PlayStation one only shows if a program like DS4Windows makes it look like one.
- Choosing single programs needs Windows 10 version 2004 or later. Older versions record everything that plays.
- Windows won't let anyone listen to calls on their own, so Eklypse takes them from what your speakers play. It needs about a second to notice that one has started. If there are two at once on the same speakers, you'll hear both; and if those speakers don't run at 48 kHz, everything they play.
- If a game brings its own voice chat, it may be missing from the clip for the same reason.
- With Bluetooth headphones, Windows lowers the quality of what you hear while their microphone is in use. You can pick another one or turn your voice off.
- It needs a hardware video encoder. Almost every graphics card from the last decade has one.
- To play HEVC clips inside Eklypse, Windows needs its HEVC video extension.
- Linux is planned, but it can't capture yet.

## Credits and license

Created by **iXarvox, with help from Claude**. The libraries and resources used are listed in [CREDITS.md](CREDITS.md).

[MIT](LICENSE) license.
