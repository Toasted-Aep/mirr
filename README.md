# Mirr

Your iPhone's screen in a small window on your PC, and its music on your PC's speakers.

There's no cable, and nothing to install on the phone. Open Screen Mirroring, pick Mirr, and the phone is on your desktop.

![A trail map on an iPhone, shown in a small window next to a weekend plan on the PC](docs/images/mirr.jpg)

*The phone screens, songs and documents in these pictures are examples made for this page.*

## Get Mirr

You need a 64-bit PC with Windows 11.

1. Download the installer from [the latest release](https://github.com/Toasted-Aep/mirr/releases/latest) and open it. Mirr isn't signed, so Windows may say that it doesn't know the publisher. Choose **More info**, then **Run anyway**.
2. For the iPhone's screen, install [UxPlay](https://github.com/FDH2/UxPlay) 1.72 too, then start Mirr again. Music works without it.

   ```powershell
   winget install --id leapbtw.uxplay -e --version 1.72.1.3
   ```

   Mirr can also use UxPlay 2, but that's new and hasn't been tried with a real iPhone. If you have both, Mirr takes 1.72.

3. When Windows asks about the firewall, allow Mirr and UxPlay on private networks.

## Start

![Mirr's waiting window in light and in dark, with the name to pick on the phone](docs/images/waiting.jpg)

1. On your iPhone, open Control Centre and tap **Screen Mirroring**.
2. Pick **Mirr**.

Both need to be on the same network. After that you can close the window: Mirr waits by the clock, opens by itself when your phone connects, and goes away again when it leaves. To quit, right-click its icon by the clock.

## Just the screen

![The same window turned sideways, with a photo of a lake filling it](docs/images/sideways.jpg)

- The window has the shape of your phone, and turns when you turn it.
- Volume, keep on top and full screen are in the bar. Everything else is behind the dots.
- Zoom in up to 300% with `+` and `-`. Press `0` to go back.
- In full screen (`F11`, or a double click on the bar), move the mouse to the top edge for the bar. `Esc` takes you out.

## Music

![Three views of a song playing in Mirr: its cover, the next songs, and the lyrics with the current line lit](docs/images/music.jpg)

In a music app, tap AirPlay and pick the Mirr with something after its name, like **Mirr Audio** or **Mirr (Dolby Atmos)**. Your PC plays the song and shows its cover.

- **Play, pause, skip and move within the song** from the PC, when the app on the phone allows it.
- **Next songs:** click the list icon beside the buttons to see what's coming. It works with Apple Music. Other apps may not share their list.
- **Lyrics:** click the speech bubble, and the line being sung lights up.
- **Full screen:** press `F11`, double click the top of the window, or pick it behind the dots. The cover is large there, with the lyrics or the next songs beside it.
- **Speakers:** choose where the sound comes from in the settings.

## Behind the dots

- **Send a file:** to any device with [LocalSend](https://localsend.org) open, or drop it on the window. Files you receive go to `Downloads\Mirr`.
- **Play this PC's sound on a speaker:** any Google Cast speaker at home.
- **Mirror an Android phone:** by cable or Wi-Fi, if you have [scrcpy](https://github.com/Genymobile/scrcpy).
- **Settings:** the name on your phone, the picture, the sound and what closing the window does.

<img src="docs/images/settings.jpg" alt="Mirr's settings on one page" width="380">

## Good to know before you start

- **Lyrics come from the internet.** Only when you open them, Mirr sends the song's title, artist, album and length to [LRCLIB](https://lrclib.net), a free lyrics library. It saves nothing on your PC.
- **You can only watch the iPhone.** Taps and typing stay on the phone.
- **There's no password.** Anyone on your network can pick Mirr, or send it a file without you being asked, so use it on a network you trust.
- **Files aren't encrypted on the way.** To send one from the PC, first switch off Encryption in LocalSend's settings on the other device.
- **Android phones** need USB or Wireless debugging switched on.

## Build it yourself

You need [Rust](https://rustup.rs) and Microsoft's C++ Build Tools, and UxPlay for the screen.

```powershell
git clone https://github.com/Toasted-Aep/mirr.git
cd mirr
& ".\Start Mirr.bat"
```

The first start builds Mirr, which takes a few minutes. After that it opens straight away.

`scripts\setup-windows.ps1` can install all three and set up the firewall for you. Run it as an administrator, and expect a download of several GB. To make the installer, you also need [Node.js](https://nodejs.org): run `npm install`, then `npm run build`.

## Inside

Mirr is written in Rust with Tauri 2, and its window is plain HTML, CSS and JavaScript.

| Where | What |
|---|---|
| `src` | The window and the settings |
| `src-tauri/src/engines.rs`, `embed.rs` | Running UxPlay, and fitting its picture into the window |
| `src-tauri/src/airplay2` | Receiving music |
| `src-tauri/vendor/openairplay2` | The AirPlay 2 receiver, with the phone's controls and next songs added |
| `src-tauri/vendor/mdns-sd` | The library that finds devices and announces Mirr, with a crash and its way of asking fixed |
| `src-tauri/src/aircast` | Google Cast speakers and Android phones |
| `src-tauri/src/localsend.rs` | Sending and receiving files |

`cargo test --manifest-path src-tauri\Cargo.toml` runs the tests.

## Licence

Mirr is [MIT-licensed](LICENSE). It isn't made or approved by Apple.

- The AirPlay 2 receiver is a changed copy of [openairplay2](https://github.com/st3fan/openairplay2) by Stefan Arentz, also MIT. It holds a few tables of data that come from Apple's FairPlay, which the MIT licence doesn't cover. [Its notice](src-tauri/vendor/openairplay2/NOTICE.md) says more.
- The library that finds devices is a changed copy of [mdns-sd](https://github.com/keepsimple1/mdns-sd), MIT or Apache 2.0.
- The glass on the music screen, the menu and the settings is [liquid-glass](https://github.com/This-is-NOREAL/liquid-glass), also MIT. [Its licence](src/glass/LICENSE) lies beside it.
- The other parts inside Mirr, and their licences, are in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
- UxPlay and GStreamer are GPL. They aren't part of Mirr or its installer, and run as separate programs.

Found a problem or have an idea? [Open an issue](https://github.com/Toasted-Aep/mirr/issues).
