# Windows

This page covers installing Trunk Recorder Pro on Windows, getting the RTL-SDR driver in place,
and where it keeps its files. It runs on 64-bit Windows 10 and 11 on Intel/AMD processors.

## Install the RTL-SDR driver (once)

Windows doesn't let programs talk to an RTL-SDR directly until it has the WinUSB driver. Every
RTL-SDR program needs this, so if SDR# or SDR++ already works with your dongle, skip this step.

1. Plug in the dongle.
2. Download and run [Zadig](https://zadig.akeo.ie).
3. In **Options**, tick **List All Devices**.
4. Pick **Bulk-In, Interface (Interface 0)** from the list. (Don't pick a device you don't
   recognise: Zadig will replace the driver of whatever you choose.)
5. Make sure the driver on the right is **WinUSB** and click **Replace Driver** (or
   **Install Driver**).

Do this once for each dongle, and again if you plug a dongle into a different USB port and it
isn't found.

## Install Trunk Recorder Pro

1. Download `trunk-pro-<version>-windows-x86_64.zip` from the
   [releases page](https://github.com/TrunkRecorder/trunk-recorder-pro/releases).
2. Unzip it somewhere permanent that's yours, such as `C:\Users\<you>\Trunk Recorder Pro\`. There is no
   installer. Keep the files together: the launcher starts the `trunk-pro.exe` beside it. (In
   `C:\Program Files` it runs too, but can't [update itself](#updating): only an administrator can change
   files there.)
3. Double-click `trunk-pro-launcher.exe`.

| File | What it's for |
|---|---|
| `trunk-pro-launcher.exe` | Everyday use: runs the recorder with an icon by the clock and no console window |
| `trunk-pro.exe` | The recorder itself, for a command prompt or a script: its log prints in the console |

Windows SmartScreen may say it protected your PC from an unrecognised app. Click **More info**,
then **Run anyway**.

## Running it

`trunk-pro-launcher.exe` opens your browser at `http://localhost:8080` and puts an icon by the clock,
at the right end of the taskbar. Windows may keep it behind the **^** there: drag it out to see it all the time.
The icon is grey when it isn't recording, with a red dot when something is wrong.

- **Click** it to open the interface.
- **Right-click** it for how the recording is, **Start Recording** or **Stop Recording**, and **Quit**.

Closing the browser tab doesn't stop recording. Opening the launcher while the recorder is
already running opens the running one in your browser.

To stop it, use **Quit** in the icon's menu or in the top bar of the interface. Recording stops
first, so calls in progress are saved, as they are when you sign out or shut down. Windows gives a
closing program about 5 seconds, which is plenty for a normal stop.

With no console there's nowhere to see the log: to keep it, turn on **To files** in
**Setup → Recording → Log**, or run `trunk-pro.exe` from a command prompt.

Now go to [Getting started](../getting-started.md) to set up your system.

### From a command prompt or a script

`trunk-pro.exe` runs in the console it's started from, with its log there and no icon, and takes the
same commands and options as on every other platform. Press Ctrl-C to stop it; closing the console
window stops it too. Double-clicked, it opens a console window of its own. From the folder you
unzipped it into:

```bat
trunk-pro.exe --help
trunk-pro.exe devices
trunk-pro.exe --no-open --start
```

`--no-open` starts it without opening a browser and `--start` begins recording at once. The log is
on standard error, so `trunk-pro.exe --no-open --start 2> log.txt` keeps it in a file. The launcher
takes the same options, but doesn't wait for the recorder: a script that should wait runs `trunk-pro.exe`.
[Command line](../command-line.md) lists every option.

### Recording unattended

Turn on **Record when the app starts** in **Setup → Recording**, so that recording resumes
whenever Trunk Recorder Pro is started. It doesn't install a Windows service or a
startup entry; to start it at logon, put a shortcut to `trunk-pro-launcher.exe` in your Startup folder
(press Win+R and type `shell:startup`). Set Windows not to sleep while it records.

## Updating

`trunk-pro.exe update`, from a command prompt in the folder you unzipped, installs the latest release: both
programs are replaced, together. A recorder that's running goes on recording until the new version is ready, and
again once it has started, with its icon back by the clock. If the new version doesn't work, the one before is put
back and records again. Settings, recordings and any files of your own in the folder stay as they are.
[Command line](../command-line.md#update) has its options.

- **In a folder you can't write to**, such as one in `C:\Program Files`, it changes nothing and says so. Quit the
  recorder, move its folder to one of your own, and start it from there.
- **Started without the launcher** (from a command prompt, a script, Task Scheduler or a service wrapper such as NSSM or
  WinSW), the first `trunk-pro.exe` stays, idle, until the new version ends, and ends with the same exit code. So a prompt
  doesn't come back in the middle of the log, Ctrl-C still stops the recorder, and nothing starts a second one. Task Manager
  shows two `trunk-pro.exe` until then.
- **A folder `.trunk-pro-update-…`** beside the programs has the version before. It goes once the new one is known to
  work; what Windows still had in use then goes at a later start.
- **If the power goes while the programs are being replaced**, start `trunk-pro-launcher.exe`: it finds the version before if
  there's no `trunk-pro.exe`. A script or a service that starts `trunk-pro.exe` itself can't, until the launcher was
  opened once. This is only so if it went between two renames that follow each other at once.

To update by hand, quit the recorder and put the new release's files in place of the old ones.

## Where things are kept

| What | Where |
|---|---|
| Settings (`config.json`) | `%APPDATA%\trunk-pro\` (usually `C:\Users\<you>\AppData\Roaming\trunk-pro\`) |
| The store (`trunk-pro.sqlite`: talkgroups, band plans, talker aliases, history), plugins | The same folder, beside `config.json` ([what each file is](../configuration/README.md#files-kept-beside-the-config)) |
| Log files (when **To files** is on in **Setup → Recording → Log**) | `logs\` in the same folder |
| Recordings | `%USERPROFILE%\TrunkRecorderPro\` (change it in **Setup → Recording → Recordings folder**) |

Paste `%APPDATA%\trunk-pro` into the File Explorer address bar to open the settings folder.

## M4A files

Plugins that upload compressed audio (OpenMHz, Broadcastify and others) need M4A files, which
Trunk Recorder Pro makes with `ffmpeg`. Install it and make sure `ffmpeg.exe` is on your `PATH`
(for example `winget install ffmpeg`, then open a new console). Without it, calls are saved as WAV
only and plugins are told so.

## Other radios

Airspy R2 / Minis and HydraSDR RFOnes work with nothing else installed (each installs its own WinUSB driver: no Zadig, no DLLs). USRPs (with Ettus's UHD installer) and SoapySDR
devices (PothosSDR) work too. See [Other radios](other-radios.md).

## Uninstalling

Delete the folder you unzipped. Your settings and recordings are kept; delete
`%APPDATA%\trunk-pro\` and `%USERPROFILE%\TrunkRecorderPro\` too if you want them gone.

## Problems

- **The dongle isn't listed, or says it can't be opened.** Check the WinUSB driver (above), and
  close any other SDR program: only one program can use a dongle at a time. Then click
  **Refresh** next to the dongle in **Setup → Radios**.
- **"Port 8080 is in use by another program."** Start it from a command prompt on another port:
  `trunk-pro-launcher.exe --port 8081`.
- **`trunk-pro.exe`'s console window flashes and disappears.** Open `trunk-pro-launcher.exe`, which
  shows the error in a window, or run `trunk-pro.exe` from a command prompt to read
  the error. The usual reason is a `config.json` that isn't valid JSON after a hand edit.

More in [Troubleshooting](../troubleshooting.md).
