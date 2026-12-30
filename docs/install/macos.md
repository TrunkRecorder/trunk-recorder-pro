# macOS

This page covers installing Trunk Recorder Pro on a Mac, running it, and where it keeps its files.
It runs on macOS 11 (Big Sur) or newer, on Apple silicon and Intel Macs.

## Install the app

1. Download `trunk-pro-<version>-macos.dmg` from the
   [releases page](https://github.com/TrunkRecorder/trunk-recorder-pro/releases).
2. Open it and drag **Trunk Recorder Pro** to **Applications**, as the window that opens shows.
3. Open **Trunk Recorder Pro** from Applications.

If the release isn't signed with an Apple Developer ID, macOS blocks the first launch and says it
can't check the app. Open it once, then go to **System Settings → Privacy & Security**, scroll
down to the message about Trunk Recorder Pro and click **Open Anyway**. You only have to do this
once per version.

RTL-SDR dongles need no driver on macOS. Plug one in before or after you start the app.

## Running it

The app runs in the background and opens its interface in your default browser at
`http://localhost:8080`. While it runs, its icon is in the menu bar: grey when it isn't recording, with
a dot when something is wrong. Its menu says how many calls are on the air, and has **Open**,
**Start Recording** / **Stop Recording** and **Quit**.

To have the icon in the Dock instead, in both or in neither, choose it in **Setup → Recording → Mac app**. It
changes at once.

- If you close the browser tab, the app keeps running and recording. Open **Trunk Recorder Pro**
  again and it brings up the running one in your browser instead of starting a second copy.
- To stop it, choose **Quit** in the icon's menu, or click it in the top bar of the interface. Calls in
  progress are saved before it exits.

Now go to [Getting started](../getting-started.md) to set up your system.

### More than one recorder

Opening the app again shows the one that's running. To run another beside it, give it a config file and a
port of its own, from Terminal:

```bash
open -n -a "Trunk Recorder Pro" --args --config ~/county/config.json --port 8081
```

Each has its own icon, whose menu controls that recorder alone. While there is more than one, each icon has
its recorder's name in small letters under it (**Name** in **Setup → Access**), or its port if it has no name.
A name of more than six letters is cut to its initials there (**DC Fire** is **DCF**); the menu starts with it in
full. A recorder started from Terminal or as a service has no icon.

### Recording unattended

To have a Mac record by itself after a restart:

1. Turn on **Record when the app starts** in **Setup → Recording**. Without it the app
   starts but waits for you to press **Start**.
2. Add **Trunk Recorder Pro** to **System Settings → General → Login Items** so it starts when you
   log in.
3. Stop the Mac from sleeping while it records (in **System Settings → Energy**, or **Battery** on
   a laptop). A sleeping Mac stops reading the dongle.

## The command-line version

The program inside the app is the full command-line tool. You can run it from Terminal, where it shows no icon:

```bash
"/Applications/Trunk Recorder Pro.app/Contents/MacOS/trunk-pro" --help
```

If you would rather not use the app (on a Mac used as a server, say), download
`trunk-pro-<version>-macos-universal.tar.gz` instead. It holds the same `trunk-pro` binary on its
own:

```bash
tar xzf trunk-pro-<version>-macos-universal.tar.gz
sudo cp trunk-pro-<version>-macos-universal/trunk-pro /usr/local/bin/
trunk-pro                  # opens http://localhost:8080
```

Run from Terminal, the log is printed in the window, and Ctrl-C stops it (calls in progress are
saved first). `trunk-pro --no-open` starts it without opening a browser, `--start` begins recording
at once, and `--bind 0.0.0.0` makes the interface reachable from other machines (only on a network you
trust, with [signing in](../guides/remote-access.md#signing-in) on). [Command line](../command-line.md) lists every
option.

## Updating

The app can replace itself with the latest release. From Terminal, while it runs:

```bash
"/Applications/Trunk Recorder Pro.app/Contents/MacOS/trunk-pro" update
```

It goes on recording while it downloads the new version, checks it and tries it with your settings. Then it saves the calls
in progress, starts again on the new version and goes on recording. If the new version doesn't work here, the one before is
put back. [`update --check`](../command-line.md#update) only says what there is.

- **It takes only an app from the same makers**: signed with the same Developer ID as the one you have, and notarized by
  Apple. The Mac has to be able to reach Apple for that. A copy that isn't signed with a Developer ID can't tell, so it
  doesn't replace itself.
- **Run by launchd or in Terminal**, the app's program goes on in the same process, so what started it still has it.
- **It has to be the app, in a folder you can write to.** One you opened from Downloads may be run by macOS from a temporary
  copy: drag it to Applications first. If another user of the Mac installed it, that user has to update it.
- **The command-line version** (the `.tar.gz`) is replaced by hand: download the new one and copy it over the old one as above,
  then start it again.
- **"macOS didn't let the recorder replace…"**: macOS 13 and newer can stop programs from changing apps. Nothing was
  changed. Allow **Trunk Recorder Pro** (or Terminal, if you started it there) in **System Settings → Privacy & Security →
  App Management** and try again, or install the new version by hand.

To update by hand, quit the app, then drag the new one to Applications and choose **Replace**. Settings and recordings stay.

## Where things are kept

| What | Where |
|---|---|
| Settings (`config.json`) | `~/Library/Application Support/trunk-pro/` |
| The store (`trunk-pro.sqlite`: talkgroups, band plans, talker aliases, history), plugins | The same folder, beside `config.json` ([what each file is](../configuration/README.md#files-kept-beside-the-config)) |
| Log files (when **To files** is on in **Setup → Recording → Log**) | `logs/` in the same folder |
| Recordings | `~/TrunkRecorderPro/` (change it in **Setup → Recording → Recordings folder**) |

`~/Library` is hidden in Finder; use **Go → Go to Folder...** and paste the path.

## M4A files

Plugins that upload compressed audio (OpenMHz, Broadcastify and others) need M4A files. On macOS
Trunk Recorder Pro makes them with `afconvert`, which is built into macOS, so there is nothing to
install. If `ffmpeg` is installed (for example with `brew install ffmpeg`), it is used instead.

## Other radios

HackRF Ones, Airspy R2 / Minis and HydraSDR RFOnes work with nothing else installed. USRPs and SoapySDR devices work once their drivers are installed with Homebrew
(`brew install uhd`, `brew install soapysdr`). See
[Other radios](other-radios.md).

## Uninstalling

Quit the app, then drag **Trunk Recorder Pro** from Applications to the Trash. Your settings and
recordings stay where they are; delete `~/Library/Application Support/trunk-pro/` and
`~/TrunkRecorderPro/` if you want them gone too.

## Problems

- **The dongle isn't listed.** Quit any other SDR program (SDR++, GQRX, CubicSDR, `rtl_tcp`):
  only one program can use a dongle at a time. Then click **Refresh** next to the dongle in
  **Setup → Radios**.
- **"Port 8080 is in use by another program."** Something else is using the port. Start with
  another one from Terminal: `trunk-pro --port 8081`.
- **The app starts and immediately shows an alert.** The alert says why it couldn't start; the
  usual reason is a `config.json` that isn't valid JSON after a hand edit.

More in [Troubleshooting](../troubleshooting.md).
