<div align="center">

<img src="assets/icon.svg" width="112" alt="">

# IConnect

**See and control your iPhone from Linux and Windows.**

[![Build](https://github.com/AjaxFNC-YT/IConnect/actions/workflows/build.yml/badge.svg)](https://github.com/AjaxFNC-YT/IConnect/actions/workflows/build.yml)
[![License: GPL v3](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)

[Install](#installing) · [First connection](#first-connection) · [Controls](#using-it) · [Problems](#when-something-doesnt-work) · [Build it](#building)

<img src="docs/portrait.png" width="250" alt="An iPhone's calculator in the IConnect window, with the toolbar beside it">
&nbsp;&nbsp;
<img src="docs/settings.png" width="250" alt="The settings, shown in place of the phone's screen">

<img src="docs/landscape.png" width="600" alt="The same calculator with the iPhone turned sideways">

</div>

IConnect shows your iPhone's screen in a window and passes on your mouse and keyboard. It's a native program written in
Rust. There is nothing to install on the iPhone, no jailbreak and no account.

> [!NOTE]
> This is an early version. It has been tested with an iPhone 16 on iOS 27.2 and Arch Linux. The Windows version has only
> been run in Wine with a test video so far, not yet with an iPhone.

## What it does

- **Live screen** at up to 60 pictures a second, decoded on the graphics card
- **Full control** with mouse, wheel, keyboard or touchscreen, including pinch to zoom
- **Cable or Wi-Fi,** including the first time
- **Turns the phone** sideways and back, and the window turns with it
- **Sound** from the iPhone on your computer
- **Shared clipboard** for text and images, both ways
- **Dark mode and text size** of the phone, changed from the computer
- **Screenshots** in the phone's full resolution
- **Reconnects by itself**, and says what it's waiting for when it can't

## What you need

- An iPhone with **iOS 27 or newer**. Older versions don't let a computer control the screen this way.
- To use a cable on **Linux:** the `usbmuxd` service, which most distributions have as a package of that name.
- To use a cable on **Windows:** [Apple Devices](https://apps.microsoft.com/detail/9np83lwlpz9k) from the Microsoft Store, or iTunes.
- Internet the first time, to download Apple's developer image (about 20 MB) and have Apple sign it for your phone.
  The signing repeats after the phone restarts.

## Installing

Get the file for your system from the [latest release](https://github.com/AjaxFNC-YT/IConnect/releases/latest).

**Windows:** run `IConnect-VERSION-setup.exe`. It installs for your user only and doesn't need an administrator. The setup
isn't signed, so Windows may warn about an unknown publisher. Uninstall it from Windows' settings like any other app.

**Debian, Ubuntu, Mint:**

```sh
sudo apt install ./iconnect_VERSION_amd64.deb
```

**Other Linux distributions:** unpack the `.tar.gz` and run the installer. It only touches `~/.local`. Running it with
`--remove` uninstalls.

```sh
tar xf IConnect-VERSION-linux-x86_64.tar.gz
IConnect-VERSION-linux-x86_64/install.sh
```

**Arch:** in a checkout of this repository:

```sh
cd packaging/arch && makepkg -si
```

The `.deb` and `.tar.gz` bring their own FFmpeg and run on Ubuntu 22.04, Debian 12 and anything newer.
Everything is for 64-bit Intel and AMD computers.

## First connection

1. Plug the iPhone in, unlock it, and start IConnect.
2. Tap **Trust** on the phone and enter the passcode.
3. Turn on **Settings > Privacy & Security > Developer Mode**. The phone restarts.

IConnect walks you through these and carries on by itself after each one.

A phone that was connected by cable once also works over Wi-Fi from then on. With the cable plugged in, IConnect always
uses the cable, which is the smoother of the two.

### Without any cable

The iPhone and the computer have to be on the same network.

1. In IConnect, choose **Connect without a cable**, or **Pair over Wi-Fi** in the settings.
2. On the iPhone, open **Settings > Privacy & Security > Developer Mode** and tap this computer under **Other Devices**.
3. Type the code from IConnect into the iPhone.
4. Turn on **Developer Mode** in the same place, if it isn't on yet. The phone restarts.

If nothing happens after tapping the computer, a firewall may be in the way. On Windows, allow IConnect when asked. On
Linux, open the port that phones use for pairing:

```sh
sudo ufw allow 27127/tcp                                                           # Ubuntu, Mint, CachyOS
sudo firewall-cmd --add-port=27127/tcp --permanent && sudo firewall-cmd --reload   # Fedora
```

It's only needed for pairing, so you can close it again afterwards. If the computer isn't listed at all, check that the
network lets devices see each other. Guest and office networks often don't.

## Using it

| Do this | To get this |
| --- | --- |
| Click, drag | Tap, swipe |
| Right click | Touch and hold |
| Wheel, Ctrl + wheel | Scroll, zoom |
| Middle click, mouse back button | Home, go back |
| Drag the bezel, drag a corner | Move, resize the window |
| Ctrl + C, V, A, ... | Command + C, V, A, ... on the phone |

| Key | | Key | |
| --- | --- | --- | --- |
| F1 | Home | F7 | Search |
| F2 | Open apps | F8 | Notifications |
| F3 | Control Center | F9 | Show or hide the toolbar |
| F4 | Lock or wake | F10 | Turn the phone |
| F5 | Reconnect | F11 | Full screen |
| F6 | On-screen keyboard | F12 | Screenshot |

**Settings** open from the toolbar or with Ctrl + comma: turning, dark mode and text size of the phone, sound and volume,
scroll speed and direction, what Ctrl does, clipboard sharing, keeping the window on top, and the Wi-Fi pairings.

Whether the picture turns is up to the app on the phone. The home screen, for one, stays upright.

Typing goes by key position, so set the iPhone's hardware keyboard layout to match yours
(Settings > General > Keyboard > Hardware Keyboard).

## Good to know

- iOS stops sharing the screen during calls and hides some things from it, such as passcode entry and protected video.
- Developer Mode lowers the phone's protection a little. Only trust computers you own.
- Everything runs between your computer and your phone. The exceptions are downloading the developer image from GitHub
  and asking Apple to sign it, which sends Apple the phone's chip identifiers.

## When something doesn't work

Close IConnect and run `iconnect doctor`. It connects step by step and prints how far it gets.

| Problem | Try this |
| --- | --- |
| It keeps looking for the phone | Use a cable that carries data, and unlock the phone. On Linux, check that `usbmuxd` is installed. On Windows, open Apple Devices once. |
| Wrong letters when typing | Match the iPhone's hardware keyboard layout to yours, see [Controls](#using-it) |
| Glitches or a black picture | Turn off *Decode on the graphics card* in the settings |
| Wi-Fi stopped working | *Forget Wi-Fi phones* in the settings, then connect by cable or pair again |

Still stuck? [Open an issue](https://github.com/AjaxFNC-YT/IConnect/issues/new/choose) with what `iconnect doctor` prints.

## Building

Install [Rust](https://rustup.rs), then the libraries:

```sh
sudo pacman -S --needed base-devel clang ffmpeg alsa-lib usbmuxd          # Arch
sudo apt install build-essential clang pkg-config libasound2-dev usbmuxd  # Debian, Ubuntu
```

IConnect is built against FFmpeg 9.1. If your system has another version, or none, download a shared 9.1 build from
[FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds/releases) and set `FFMPEG_DIR` to its folder. On Windows, do that
too, and add its `bin` folder to the `PATH`.

```sh
git clone https://github.com/AjaxFNC-YT/IConnect
cd IConnect
cargo run --release
```

The packages come from [package.sh](packaging/linux/package.sh) and [installer.nsi](packaging/windows/installer.nsi).
The [build workflow](.github/workflows/build.yml) shows how they are called. Every push to `main` that passes its checks
replaces the [latest build](https://github.com/AjaxFNC-YT/IConnect/releases/latest) on the releases page.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for how the code is laid out and how to work on it without an iPhone. Report
security problems as described in [SECURITY.md](SECURITY.md).

## Credits

- [iDesktop](https://github.com/realxhabib/iDesktop), the project this one set out to rebuild
- [idevice](https://github.com/jkcoxson/idevice), which speaks Apple's protocols
- [pymobiledevice3](https://github.com/doronz88/pymobiledevice3) and
  [DeveloperDiskImage](https://github.com/doronz88/DeveloperDiskImage)
- [FFmpeg](https://ffmpeg.org), [wgpu](https://wgpu.rs), [egui](https://egui.rs) and [winit](https://github.com/rust-windowing/winit)

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). Not affiliated with or endorsed by Apple. iPhone is a trademark of Apple Inc.
