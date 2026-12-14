<div align="center">

<img src="docs/logo.png" width="96" alt="">

# Vector

**Keeps your Windows PC smooth.**

Finds what slows your PC down, fixes it with one button, and keeps it that way. Everything can be undone.

<a href="https://github.com/blanco16management-svg/vector/releases/latest/download/Vector-Setup.exe"><img src="docs/download.svg" height="46" alt="Download for Windows"></a>

[Website](https://blanco16management-svg.github.io/vector/) · [Portable version](https://github.com/blanco16management-svg/vector/releases/latest/download/Vector.exe) · [All releases](https://github.com/blanco16management-svg/vector/releases)

Free and open source. Windows 10 and 11, 64-bit. 12 MB.

<img src="docs/home.png" alt="Vector's home page with one Optimize button and live processor, memory and graphics">

</div>

## What it does

- **One button.** Vector checks your PC and turns on the improvements that fit it. Pick Safe, Balanced or Maximum, or switch single things yourself.
- **The feel of Windows.** File Explorer and big folders open faster, your screen runs at its highest refresh rate, scans and data gathering stay out of the way, and shutting down really shuts down.
- **Your browser.** Brave, Chrome, Edge and Vivaldi stop when you close them, put unused tabs to sleep, and lose the extras you don't use.
- **A quiet engine.** The app you're using goes first and busy background apps get less. It used about 4 MB of memory when we measured it at rest. Set it to always, only while gaming, or off.
- **Games.** Finds your games from Steam, Epic, Xbox, GOG, Battle.net, EA, Ubisoft, Riot and Roblox. Each can have its own settings, and they go back when you stop playing.
- **Overlay.** Frame rate, lows and temperatures in a small pill. It stays hidden in games with anti-cheat unless you turn it on.
- **Monitor, network, startup apps, clean-up and app removal**, all in the same window.

| | |
|---|---|
| ![Improvements](docs/improvements.png) | ![Monitor](docs/monitor.png) |
| ![Engine settings](docs/engine.png) | ![Overlay settings](docs/overlay.png) |

> [!NOTE]
> Vector 2.0 is a beta. It was just rewritten from scratch and has been tested on few PCs. If something goes wrong, [tell us](https://github.com/blanco16management-svg/vector/issues).

## Install

1. Download [**Vector-Setup.exe**](https://github.com/blanco16management-svg/vector/releases/latest/download/Vector-Setup.exe) and open it.
2. Windows may say it protected your PC, because Vector isn't code-signed yet. Choose **More info**, then **Run anyway**.
3. Choose **Install**, and follow the short setup.

Vector needs administrator rights, because most of what it improves are Windows settings. To remove it, use Windows Settings, Apps. It offers to put Windows back the way it was.

## Good to know

- Vector doesn't inject anything into games, read their memory or install drivers.
- Everything in the window works with the keyboard too. The shortcuts are under Settings, Look and feel.
- The frame rate cap needs an NVIDIA card. Everything that doesn't fit your PC is hidden.
- Browsers are set through their official policies, so their menu says "Managed by your organization" while one of those switches is on. Your secure DNS choice is kept, and your browser's own files are never changed.
- The only thing it fetches by itself is the latest version number from GitHub, and you can turn that off. It has no account, ads or tracking.
- Changed settings are saved in `C:\ProgramData\Vector` so they can be undone.

## Build it yourself

You need [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```powershell
.\build.ps1
```

`crates/core` holds the Windows work and the engine, and `crates/vector` the window, made with [GPUI](https://www.gpui.rs).

[MIT License](LICENSE) · [Fonts, icons and libraries](THIRD-PARTY.md)
