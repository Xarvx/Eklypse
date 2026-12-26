<p align="center"><img src="assets/eklypse.png" width="150" alt=""></p>
<h1 align="center">Eklypse</h1>
<p align="center">Keeps the last seconds of your game, and stays out of its way.</p>
<p align="center"><a href="README.md">Español</a></p>

![Eklypse's home page while a game is being captured](docs/capturas/inicio-en.png)

Eklypse recognizes the game you open and keeps its last seconds in memory. When something good happens, press **Alt+F8** and the clip is yours. It's written in Rust for Windows 10 and 11.

> This is a first version. It works end to end, but it has only been tested on one computer.

## What it does

- **Finds games on its own.** It reads what you installed with Steam, Epic, GOG, Xbox and other stores, and recognizes the rest by their engine. You can also add them yourself.
- **Dresses up as each game.** It takes the colors from the cover and tints the window with them. If you'd rather use your own, there are eight fixed pairs and you can pick any other.
- **Clips and long recordings.** From 5 seconds to 10 minutes back, or an open-ended recording with **Alt+F7**.
- **Your voice, apart.** Game sound is recorded without anything else playing on the computer, and the microphone can have its own track.
- **Lossless trimming.** The editor cuts the video without encoding it again.
- **Local profiles.** Each one keeps its quality, shortcuts, look and folder, and has an emblem you draw. A game can switch to its own when it opens.
- **Motion your way.** Turn animations off by group, speed them up, or follow what Windows says.
- **Nothing leaves your computer.** No accounts, no telemetry. The only possible connection is asking Steam for missing covers, and you can turn it off.

| | |
| --- | --- |
| ![Clips](docs/capturas/clips.png) | ![Editor](docs/capturas/editor.png) |
| ![Games](docs/capturas/juegos.png) | ![Profiles](docs/capturas/perfiles.png) |

The games in the pictures don't exist: they come from demo mode (`eklypse --demo`).

## What it costs

Measured on a four-core laptop from 2017 with Windows 10, capturing 1080p at 60 with 30-second clips. The percentage is of the whole processor.

| | Memory | Processor |
| --- | --- | --- |
| Waiting for a game | 6 MB | 0.0% |
| Capturing | 6 + 114 MB | 2.1% |
| Window open and idle | 51 MB more | under 0.1% |

These come from one computer with a test window, not a real game. The 114 MB include the 30 seconds of video and what the graphics driver asks for; busier images take more room, around 55 MB of video at medium quality. The program is 9 MB and needs nothing else installed.

## How it gets there

- **The graphics card does the work.** Capture, color conversion and compression happen on the GPU, with the video encoder it already has.
- **Everything lives just long enough.** The resident process loads nothing graphical. The recorder is born and dies with the game, and the window only exists while you look at it.
- **It waits instead of asking.** Windows tells it when the active window changes; there's no loop watching processes.
- **Saving is copying.** The seconds are already compressed in memory, so a clip is written right away.
- **It doesn't touch games.** It injects no code and reads none of their memory.

Details are in [docs/ARQUITECTURA.md](docs/ARQUITECTURA.md) (in Spanish).

## Install

Download the zip from [Releases](https://github.com/Xarvx/Eklypse/releases), unzip it anywhere and open `eklypse.exe`. It stays by the clock.

It isn't signed yet, so Windows may warn you the first time. If there's no published version yet, you can build it.

### Build

You need [Rust](https://rustup.rs) and Visual Studio's C++ tools.

```powershell
git clone https://github.com/Xarvx/Eklypse
cd Eklypse
cargo build --profile dist
.\target\dist\eklypse.exe
```

## Known limits

- On Windows 10 it captures the screen, so it stops while the game is in the background. That's on purpose: otherwise the clip would show your other windows.
- It needs a hardware video encoder. Almost every graphics card from the last decade has one.
- To play HEVC clips inside Eklypse, Windows needs its HEVC video extension.
- Linux is planned, but it can't capture yet.

## Credits and license

Created by **iXarvox, with help from Claude**. The libraries and resources used are listed in [CREDITS.md](CREDITS.md).

[MIT](LICENSE) license.
