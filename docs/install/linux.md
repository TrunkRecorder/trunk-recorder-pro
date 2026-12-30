# Linux

This page covers installing Trunk Recorder Pro on Linux, giving your user access to the dongles,
running it as a background service on a headless machine, and reaching its interface from another
computer. A Raspberry Pi has its own page, [Raspberry Pi](raspberry-pi.md), which builds on this
one.

## What you need

- A 64-bit PC or server: **x86-64** or **ARM64** (aarch64). There is no 32-bit build.
- A distribution from about 2019 on: the binary needs **glibc 2.28** or newer. Debian 10, Ubuntu
  20.04, RHEL/Rocky/Alma 8, Raspberry Pi OS (64-bit) and anything newer are fine. Distributions
  built on musl (Alpine) can't run it; use [Docker](docker.md) there.

Nothing else is needed for RTL-SDRs, HackRF Ones, Airspy R2 / Minis and HydraSDR RFOnes. The binary is not static only so that it can load the
optional USRP, bladeRF and SoapySDR drivers if you install them ([Other radios](other-radios.md)).

## Install

Download the tarball for your machine from the
[releases page](https://github.com/TrunkRecorder/trunk-recorder-pro/releases):
`trunk-pro-<version>-linux-x86_64.tar.gz` for Intel/AMD, `trunk-pro-<version>-linux-aarch64.tar.gz`
for ARM. Then:

```bash
tar xzf trunk-pro-<version>-linux-x86_64.tar.gz
cd trunk-pro-<version>-linux-x86_64
sudo ./install.sh
```

`install.sh` does three things:

- copies `trunk-pro` to `/usr/local/bin/`;
- installs a udev rule, `/etc/udev/rules.d/60-trunk-pro-rtlsdr.rules`, so that you can open the
  dongles without root (see below), and reloads udev;
- adds a **Trunk Recorder Pro** entry to your desktop's application menu.

It prints the installed version when it's done. Unplug the dongles and plug them back in so the
new rule applies to them, then start it:

```bash
trunk-pro
```

On a desktop this opens `http://localhost:8080` in your browser. On a machine without a desktop,
see [Running it headless](#running-it-headless) below. Then go to
[Getting started](../getting-started.md).

To install somewhere other than `/usr/local`, set `PREFIX`: `sudo PREFIX=/opt/trunk-pro ./install.sh`
(the udev rule always goes in `/etc/udev/rules.d/`).

### Updating

Your settings and recordings are kept by any of these. `trunk-pro update --check` says whether there's a newer version, and
which of them this copy takes.

**Installed with `install.sh`:**

```bash
sudo trunk-pro update
```

It downloads the latest release, checks it against the release's checksums, runs the new package's own `install.sh` (with the
`PREFIX` you gave), and moves each recorder that runs from that program over to the new version, whoever runs it and
however: from a terminal, a user service or a system service. The recorder goes on recording while the new version is tried with its
settings, then saves the calls in progress and is recording again a second or so later. There's nothing to restart.

If the new version doesn't work for one of them (it doesn't start, doesn't record, or its web interface doesn't answer within
3 minutes), the version before is put back for all of them, and the command says why. Wait for the command to end: once it has
said `stopping`, Ctrl-C and a lost connection no longer stop it.

**Unpacked in a folder of your own**, without `install.sh`: `trunk-pro update`, without `sudo`. It does the same, for the
recorder on your settings. Only the program is replaced: the README, `install.sh` and the udev rule beside it stay as they
were. If the new version has radios the old one hadn't, take its udev rule from the package.

**By hand**, as for an older version that has no `trunk-pro update`: download the new tarball, run its
`install.sh` the same way, and restart the recorder (`systemctl --user restart trunk-pro` for the service).

What `trunk-pro update` doesn't do:

- **A recorder that isn't running** isn't tried with the new version, and has nothing to go back to by itself if it then
  doesn't start: install the version before by hand.
- **A recorder started by an older version**, or by a program that was replaced by hand since, goes on as it is. The command
  names it: restart it yourself. So does one whose service you shut off from the rest of the system
  (`RestrictAddressFamilies=` without `AF_UNIX`, say).
- **Going back leaves the udev rule and the menu entry** of the new version. The older one works with them.
- **If the command itself is killed** (not by Ctrl-C) or the power goes in the middle, recorders look after themselves:
  a new version that works stays, and one that doesn't runs the version before from where it was kept, at every start, until
  you install another version. What was kept (a `.trunk-pro-update-…` folder beside the program) is removed by a later
  `sudo trunk-pro update`.
- **A program installed by a package manager** (in `/usr/bin`, say) is left to that. So is one in a container: see
  [Docker](docker.md). An LXC container is like any other Linux machine.
- **`setcap`**: with `sudo trunk-pro update` the program keeps what you gave it
  ([Dropped samples](../troubleshooting.md#dropped-samples)). `trunk-pro update` without `sudo` can't give that to the new
  program, and says so before it goes on.

### Uninstalling

```bash
sudo ./install.sh --uninstall
```

This removes the binary, the udev rule and the menu entry. Your settings (`~/.config/trunk-pro`)
and recordings are kept.

## Dongle access (udev)

On Linux a USB device belongs to root unless a udev rule says otherwise. The rule `install.sh`
adds gives the `plugdev` group, and whoever is logged in at the machine's screen, access to:

- RTL-SDRs (USB IDs `0bda:2832` and `0bda:2838`);
- HackRF One (`1d50:6089` and `604b`);
- Airspy R2 / Mini (`1d50:60a1`), and the HydraSDR RFOne (`38af:0001` with updated firmware, v1.0.2; the Airspy's ID with the v1.0.0-rc2 it shipped with);
- USRP B200 / B210 / B200mini / B206mini (Ettus `2500:0020`–`0023`, NI `3923:7813` and `7814`).

For a service or an SSH session (nobody "at the screen"), your user must be in `plugdev`.
`install.sh` takes care of it: it creates the `plugdev` group if your distribution doesn't have one
(Fedora and Arch don't) and adds the user who ran `sudo ./install.sh` to it. Log out and back in
afterwards for the group to take effect. To check, or to add another user:

```bash
groups                              # is plugdev listed?
sudo usermod -aG plugdev "$USER"    # if not; then log out and back in
```

**You don't need to blacklist the DVB driver.** Linux has a TV-tuner driver (`dvb_usb_rtl28xxu`)
that grabs RTL-SDR dongles when they are plugged in. Trunk Recorder Pro detaches it from the
dongle itself when it opens it. It won't take a dongle away from another program, though: if
SDR++, GQRX or `rtl_tcp` has it open, quit that first.

If **Setup → Radios** says a dongle can't be opened with "no permission to open it", the udev rule
isn't applying: check the group, and replug the dongle.

## Running it from a terminal

```bash
trunk-pro                       # start, open the interface in a browser
trunk-pro --no-open             # start without opening a browser
trunk-pro --start               # start recording at once with the saved settings
trunk-pro devices               # list the radios it can see, and which drivers it found
trunk-pro --help                # every command
```

The log is printed to the terminal (stderr). Ctrl-C stops it; calls in progress are saved before
it exits. [Command line](../command-line.md) lists every option.

## Running it headless

On a machine you don't sit at (a server, a Pi in a closet) you want Trunk Recorder Pro to start
at boot, restart if it stops, and resume recording by itself. The tarball includes
`trunk-pro.service` for that: a **systemd user service**, which runs as your user, so it uses
the same settings and recordings folder as when you run `trunk-pro` yourself.

1. Set it up once. Either run `trunk-pro` on the machine and configure it in the browser, or do
   step 4 first and configure it through the tunnel. Turn on **Record when the app starts** in **Setup → Recording**, so that recording resumes after every restart.

2. Install and start the service. From the folder you unpacked:

   ```bash
   mkdir -p ~/.config/systemd/user
   cp trunk-pro.service ~/.config/systemd/user/
   systemctl --user daemon-reload
   systemctl --user enable --now trunk-pro
   ```

3. Keep it running when you're logged out. A user service normally starts when you log in and
   stops when you log out. "Lingering" makes systemd start your services at boot and keep them
   running without a login:

   ```bash
   sudo loginctl enable-linger "$USER"
   ```

   The service keeps the RAM spool in its own runtime folder (`RuntimeDirectory=trunk-pro`, in
   RAM under `/run`). Run `trunk-pro` some other way that outlives your login (tmux, screen,
   nohup), and the spool is in `/dev/shm` instead, where systemd deletes your files as your last
   login session ends (`RemoveIPC`): set `RemoveIPC=no` in /etc/systemd/logind.conf.

4. Reach the interface from another computer: see [Remote access](#remote-access).

The service runs `/usr/local/bin/trunk-pro serve --no-open` and restarts it 5 seconds after it
exits with an error. Useful commands:

```bash
systemctl --user status trunk-pro         # running? since when?
journalctl --user -u trunk-pro -f         # follow the log
systemctl --user restart trunk-pro        # after a hand edit of config.json, or installing a version by hand
systemctl --user stop trunk-pro
```

The log goes to the journal, because the service's console output goes there. If you also want
log files, turn on **To files** in **Setup → Recording → Log**.

Stopping the service (or `sudo systemctl reboot`) sends SIGTERM, and Trunk Recorder Pro saves the
calls in progress before it exits.

If you prefer to start recording from the service file rather than the setting, add `--start` to
its `ExecStart` line. If you installed with a different `PREFIX`, change the path in `ExecStart`
to match.

### As a system service, under an account of its own

You can run it as a system service instead (`/etc/systemd/system/trunk-pro.service`, started
with `sudo systemctl enable --now trunk-pro`), as an account kept for it (`User=` and `Group=`).
The settings and recordings are then that account's (`~/.config/trunk-pro`, `~/TrunkRecorderPro`
in its home). Add the account to `plugdev` for the dongles (see [Dongle access](#dongle-access-udev)).

Give it a runtime folder, as the user service has:

```ini
[Service]
User=truser
Group=truser
ExecStart=/usr/local/bin/trunk-pro serve --no-open
Restart=on-failure
RestartSec=5
RuntimeDirectory=trunk-pro
RuntimeDirectoryPreserve=yes
```

Without one the RAM spool is in `/dev/shm`, and a system service isn't a login session: whenever
someone logs in as that account (SSH, `su`, `sudo -iu`) and out again, systemd's `RemoveIPC`
deletes its files there, the spool with the calls waiting in it for their uploads, while the
service runs on. The app makes the spool again, and the dashboard says what happened.

## Remote access

By default the interface only listens on `localhost`. From your own computer, an SSH tunnel needs
nothing changed on the server: `ssh -L 8080:localhost:8080 you@recorder-host`, then open
`http://localhost:8080`. To listen on the network instead, for the service edit
`~/.config/systemd/user/trunk-pro.service` so the line reads
`ExecStart=/usr/local/bin/trunk-pro serve --no-open --bind 0.0.0.0`, then
`systemctl --user daemon-reload && systemctl --user restart trunk-pro`, and browse to
`http://<machine's address>:8080`.

Turn on signing in first, from the server if there's no browser at hand:
`trunk-pro access add me` (an Admin; it prints the token's secret once), `trunk-pro access on`,
then restart the service. Signing in, HTTPS, proxies and the rest are in
[Remote access and signing in](../guides/remote-access.md).

## Where things are kept

| What | Where |
|---|---|
| Settings (`config.json`) | `~/.config/trunk-pro/` (or `$XDG_CONFIG_HOME/trunk-pro/` if you set it) |
| The store (`trunk-pro.sqlite`: talkgroups, band plans, talker aliases, history), plugins | The same folder, beside `config.json` |
| Log files (when **To files** is on) | `~/.config/trunk-pro/logs/` |
| Recordings | `~/TrunkRecorderPro/` (change it in **Setup → Recording → Recordings folder**) |

`trunk-pro --config /path/to/config.json` uses another config file. The store, plugins and the
rest are then kept beside that file, so two recorders with their own config files never share
them. See [Files kept beside the config](../configuration/README.md#files-kept-beside-the-config).

## M4A files

Plugins that upload compressed audio (OpenMHz, Broadcastify and others) need M4A files, which
Trunk Recorder Pro makes with `ffmpeg` (or `fdkaac`) if one is installed:

```bash
sudo apt install ffmpeg        # Debian, Ubuntu, Raspberry Pi OS
```

Without one, calls are saved as WAV only and plugins are told so.

## Problems

- **"Port 8080 is in use by another program."** Another program has the port. Start with
  `--port 8081`.
- **The dongle isn't listed.** Run `trunk-pro devices`. If it shows nothing, check `lsusb` sees
  the dongle and that no other SDR program has it open; if it lists the dongle but Setup says
  "no permission to open it", see [Dongle access](#dongle-access-udev).
- **Recording stops after you log out of SSH.** Lingering isn't on: `sudo loginctl enable-linger
  "$USER"`.
- **The service doesn't start.** `journalctl --user -u trunk-pro -e` shows why.

More in [Troubleshooting](../troubleshooting.md).
