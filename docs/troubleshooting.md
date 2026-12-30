# Troubleshooting

Ugh, why is it doing that? This page goes through the problems people run into, what the app
says when they happen, and what to try. At the end: where the log is, how to make a capture, and
what to put in a bug report.

## It won't start

### "not a config this version reads"

```text
/home/pi/.config/trunk-pro/config.json: not a config this version reads (expected `,` or `}` at line 41 column 5)
```

The config file isn't valid JSON, a value has the wrong type (text where a number goes, say), or a
choice isn't one the app lists (a system `type` of `P25x`, a `vocoder` of `best`):

```text
config.json: not a config this version reads (unknown variant `P25x`, expected one of `p25`, `smartnet`, `dmr`, `nxdn` at line 12 column 20)
```

The part in brackets says what and where. This usually comes from a hand edit: a missing comma,
a trailing comma, a stray quote or a misspelt choice (choices are read in any case, so `P25` is
fine). Fix that line, or move the file aside and start again (the app starts with the default
config, one RTL-SDR and no systems, when there's no file). The choices each key takes are listed
in the [config reference](configuration/README.md#general-rules).

A Trunk Recorder `config.json` is a different format. Don't point `--config` at one; bring it over
with **Import…** instead (see
[Migrating from Trunk Recorder](migrating-from-trunk-recorder.md)).

The app reads the config when it starts and writes it whenever you change something in the
interface, so edit the file by hand only while the app is stopped.

Other things that stop it at start, each with its message:

| Message | Fix |
|---|---|
| `--log-level x: trace, debug, info, warning, error or fatal` | Use one of those |
| `--port x: a port number, 1–65535` | A number in that range |
| `bind address: …` | `--bind` or `server.bind` must be an IP address (`127.0.0.1`, `0.0.0.0`, `::`), not a host name |
| `--ui <folder>: no index.html there` | Point `--ui` at a folder with an `index.html` |
| `Interface <id>: can't serve it on port <n>: …` | Another program has the port (or it's below 1024): pick another in Setup > Interfaces |

Started from Finder, Explorer or a desktop launcher, these show as a dialog (macOS) or a
notification (Linux) titled "Trunk Recorder Pro couldn't start".

### "Port 8080 is in use by another program"

Something else is using the port. Start on another one:

```bash
trunk-pro --port 8081
```

or set `server.port` in the config. If what's on the port is another copy of Trunk Recorder Pro,
you won't see this: the new copy opens your browser on the running one and exits, and the log
says `Trunk Recorder Pro is already running — http://localhost:8080`. To run two recorders at
once, give each its own config and port (`--config`, `--port`).

### macOS says it can't be opened

Until releases are signed with an Apple Developer ID, macOS blocks the first launch. Open the app
once, then go to **System Settings → Privacy & Security** and click **Open Anyway**. The app opens
its interface in your browser, and its icon is in the menu bar.

### Windows warns about an unrecognised app

SmartScreen may warn the first time: click **More info → Run anyway**.

## Start is greyed out (or "Not started")

When the settings can't record, **Start** is greyed out and hovering over it says why. The same
check runs when recording starts from `--start` or **Record when the app starts**, and
the log says `Not started: <why>`, the first problem found. The reasons:

| Message | What to do |
|---|---|
| `Add a source (a dongle or a capture file).` | Setup → Radios → **Add a source** |
| `Choose the capture file to replay.` | A capture-file source has no file |
| `Not started: <system> is set to receive on <source>, which isn't a source — choose its sources again. The sources: …` | A system's or conventional channel's **Receive on** names a radio that was taken out or renamed. The rest records; the sources there are are listed once, to copy a label from. With several left out it names each, `<system> (on <source>)` |
| `Source N: the USB transfer size must be a multiple of 512 bytes, at most 16 MiB.` or `Source N: at most 256 USB transfers in flight.` | An RTL-SDR's `bufLen` or `buffers` (Setup's **USB transfer size**) is out of range; `65536` is the usual value |
| `Source N: a HackRF runs at 1 to 20 MSPS.` or `Source N: a HackRF's LNA gain is 0–40 dB in 8 dB steps, its VGA gain 0–62 dB in 2 dB steps.` | A HackRF's `rateHz`, `lnaDb` or `vgaDb` is out of range |
| `Source N: a HydraSDR's input is ANT, CABLE1, CABLE2.` or `Source N: the HydraSDR's bias-T is on ANT only, …` | A HydraSDR's `rfPort` is over 2, or its `biasTee` is on with another input |
| `Source N: the USRP's wire format is sc16, sc12 or sc8 (or empty, to choose).` | A USRP's `wireFormat` |
| `Add a system with a control channel, or a conventional channel.` | A trunked system only counts once it's enabled and has a control channel; a conventional one once it has an enabled channel |
| `Every system needs a short name.` | Give it one in Setup |
| `Two systems are named "x" — each needs a short name of its own …` | Short names are folder names and how plugins tell systems apart, so they must differ (conventional systems included, enabled or not) |
| `Two sites of x are named "y" — each needs a name of its own.` | Site names are unique within their system |
| `A site of x is named "y", which is another system's short name — one of them needs another name.` | Rename the site or the other system |
| `x: …` (a signal problem, such as `x: two signals are called y …`) | A system's [signals](guides/signals.md) can't be used: no id, an id used twice, a pattern it doesn't know, a page without its two tones |
| `Set a center frequency for source N — it couldn't be placed automatically …` | Automatic centring couldn't fit the channels. Set the centre yourself, or add a source. See [Radios](guides/radios.md). |
| `x: …` (a band plan problem) | A SmartNet system's band plan isn't one it knows, or `400_custom` lacks a number; see [SmartNet](guides/smartnet.md) |
| `x: DMR frequencies outside every source's bandwidth: … MHz — move a center frequency or add a source.` (or NXDN, EDACS, LTR) | Every control and voice frequency of a DMR, NXDN, EDACS or LTR site has to be covered |
| `No control channel of x falls inside any source's bandwidth — move a center frequency or add a source.` | At least one control channel must be inside a source's usable band (its band minus the guard band at each edge: see [Guard band](configuration/sources.md#guard-band-and-usable-bandwidth)) |
| `x: an EDACS site needs its channel list — each LCN (1–25) and its frequency.` | Fill in the site's `lcnTableHz`; see [EDACS](configuration/systems.md#edacs) |
| `Conventional channel … MHz is in both a and b — a frequency belongs to one conventional system.` | As it says |
| `A conventional channel has no frequency yet.` | Fill it in or remove the row |
| `county: channels outside the bandwidth of every source they may be received on: … MHz — …` | As it says. Too far apart for your radios: [move some to another system](guides/conventional.md#moving-channels-to-another-system) |
| `Conventional channel … MHz: …` | Its tone, NAC, colour code or RAN can't be read (`151.5 Hz isn't a standard CTCSS tone — 151.4?`); see [Typing a code](guides/tones.md#typing-a-code) |
| `File name format: Unknown token {x}.` (or `<system>'s file name format: …`, `A { has no closing }.`, `"con" is a name Windows reserves.`, `Starts with /…`) | A file name format has a token that isn't one of [the listed ones](configuration/recording.md#file-names), a `{` with no `}`, or a name Windows can't keep or a folder that goes nowhere: the recorder checks what Setup's editor does |
| `Conventional channel … MHz is listed with different modes …` (or sources, or bandwidths) | Rows sharing a frequency need the same mode, sources and bandwidth |
| `Conventional channel … MHz is listed twice without a tone …` (or NAC, or code) | Give each row its own code; one may have none |
| `Conventional channel … MHz is auto — it has no tone or code to split a frequency by, so it is one row without one.` (or AM) | Remove the other rows or the code, or give the channel a mode |
| `Conventional channel … MHz has two rows for …` | Two rows ask for the same code (or two DCS codes that are the same signal, such as `D023N` and `D047I`) |
| `Channel file <file>: …` | A linked channel file can't be read (missing, empty, or no `Frequency` column) |

Some of the "outside" messages end with `Suggested settings reach it: …` and the sources' settings
that would (Setup → Radios). An encryption key file that can't be read, or a bad key in it, also
stops the start, with a message saying which key and what to fix (see
[Encryption keys](configuration/systems.md#encryption-keys-keys)).

## My dongle isn't found

Check what the app can see:

```bash
trunk-pro devices
```

Setup → Radios lists your dongles too, and says when one was `in use by another program` the last time the
app tried to open it, and how long ago (close the other program and press **Start**: trying again clears it). **Dongle not showing up?** on that tab has the short version of
what follows.

- **Plug it straight into the computer.** Skip hubs and extension cables; if one port fails, try
  another.
- **Only one program can use a dongle.** Quit SDR#, SDR++, GQRX, `rtl_tcp`, another recorder, and
  `trunk-pro capture`.
- **Linux: permission.** `install.sh` adds a udev rule for you (it covers HackRFs too). Without it, add one and replug the
  dongle:

  ```bash
  printf '%s\n' \
    'SUBSYSTEM=="usb", ATTRS{idVendor}=="0bda", ATTRS{idProduct}=="2838", MODE="0666"' \
    'SUBSYSTEM=="usb", ATTRS{idVendor}=="0bda", ATTRS{idProduct}=="2832", MODE="0666"' \
    | sudo tee /etc/udev/rules.d/20-rtlsdr.rules
  sudo udevadm control --reload-rules && sudo udevadm trigger
  ```

- **Linux: the TV-tuner driver.** Linux may claim an RTL-SDR as a TV tuner (`dvb_usb_rtl28xxu`).
  The app detaches it when it opens the dongle, but if it gets in the way, stop it for good:

  ```bash
  echo 'blacklist dvb_usb_rtl28xxu' | sudo tee /etc/modprobe.d/blacklist-rtlsdr.conf
  sudo rmmod dvb_usb_rtl28xxu
  ```

- **Windows: the USB driver.** Every RTL-SDR program on Windows needs the WinUSB driver, once. Get
  [Zadig](https://zadig.akeo.ie), choose **Options → List All Devices**, pick **Bulk-In,
  Interface (Interface 0)**, make sure **WinUSB** is selected, press **Replace Driver**, then
  replug the dongle.
- **macOS:** works as it is. If it's missing, look in **System Report → USB** for **RTL2838** or
  your radio's name; if it isn't there, try another cable or port.

### "its tuner isn't supported natively"

```text
open RTL-SDR (first): its tuner isn't supported natively (only R820T / R828D / E4000; not FC0012, FC0013 or FC2580) — add it as a SoapySDR source with device arguments driver=rtlsdr instead (needs SoapySDR's RTL-SDR module)
```

The built-in RTL-SDR driver handles the R820T, R828D and E4000 tuners (nearly every dongle). For
an FC0012, FC0013 or FC2580 one, install SoapySDR and its RTL-SDR module and add the dongle as a SoapySDR source; see
[Other radios](install/other-radios.md).

### Source errors while recording

USB trouble shows as `Source 0: <error>` (sources counted from 0) in the log and on the RF page (`open RTL-SDR …`,
`USB: …`, `USB stream timed out`). The app reopens the dongle by itself after 2 seconds, so a
dongle that was unplugged and plugged back in carries on, and the log says `connected again after 6 s`. If it keeps happening, suspect the cable,
the hub or the power supply (a Raspberry Pi with a weak supply is a common one).

An RTL-SDR can wedge: it stays plugged in but stops sending samples, and opening it again doesn't
bring it back. When a dongle's samples stop, its stream is stuck (below) or its USB endpoint keeps
refusing transfers (`USB transfer error: endpoint stalled`), its USB device is reset
before it's reopened, as unplugging it and plugging it back in would, and the log says `RTL-SDR …
stalled: reset its USB device, as if unplugged and plugged back in` (Linux and macOS). A reset that
doesn't bring samples back isn't tried at every reopen: the next one waits until the dongle has
sent samples again. A dongle that wedges again and again points at its hub or power supply.

Opening a radio, and searching for one, gives up after a deadline (5 s for an RTL-SDR, HackRF or
Airspy; 15 s for a bladeRF or SoapySDR device; 30 s for a USRP). A radio whose firmware is stuck says:

```text
<radio> isn't answering (its firmware is stuck): unplug it and plug it back in, or power-cycle its USB hub
```

Do that; the other radios keep opening meanwhile. An RTL-SDR or HackRF whose USB stream is stuck is
reopened, with `keeps sending the same samples over and over (its USB stream is stuck, so the
waterfall stands still)` or `sends samples at N× its sample rate …`.

A HackRF with firmware older than 2021.03 is refused when opened: update it with `hackrf_spiflash`.

### Internet stream errors

An [internet audio stream](configuration/sources.md#type-stream) that fails is tried again by itself, less often
the longer it fails, and never given up. The log line ends with the wait (`; trying again in 8 s`), the RF page
shows how long it has been down and when it's tried again, and when its audio is back the log says
`connected again after 48 s`, counted from the first error:

| Error | What it means |
|---|---|
| `couldn't connect: timeout: connect` | The server didn't take the connection within 15 s: it's down or overloaded, or a firewall or VPN is in the way |
| `couldn't connect: nothing from the server for 10 s` | It took the connection, but never answered |
| `the server answered 404 Not Found` | It doesn't have the feed now: the feed is offline, has moved, or its address is wrong |
| `the server answered 401 …` or `403 …` | It wants a login (`https://user:password@host/feed`), or doesn't allow the recorder |
| `nothing from the server for 10 s`, `the server closed the stream` | It was playing, and stopped |

If they come and go:

1. Check the address is the feed's [permanent one](configuration/sources.md#type-stream). One with a server's
   number or a one-time value in it (`https://edge3.example.com/feed?t=…`) often isn't.
2. Play the feed on its own site. If it's offline there too, there's nothing to fix: it comes back by itself.
3. If it plays there, try it from the recorder's computer. `200`, then a timeout, is a feed that works (it never ends):

   ```bash
   curl -L -m 15 -o /dev/null -w '%{http_code} %{url_effective}\n' https://feeds.example.com/12345
   ```

4. If that fails only on your network, look at its firewall, VPN and DNS. Some services limit how many
   connections one listener may have: close the others.

## The control channel isn't decoding

A trunked system lives on its control channel: if that isn't decoding, nothing gets recorded.
Signs:

- The system's light is red and says `Control channel lost, hunting — check antenna, gain, frequency`
- The Overview's system card says `hunting` instead of a frequency.
- The log has errors like this every 10 seconds:

  ```text
  freq: 857.262500 MHz	Control Channel Message Decode Rate: 2.3/sec, count:  23
  ```

That line is logged as an error whenever a control channel decodes fewer messages a second than
**Decode rate warning** in Setup → Recording → Log (`log.controlWarnRatePerS`, 10 by default). Set
it to `-1` to log the rate every 10 seconds even when it's fine, which is handy while you tune.
Every 200 seconds the log also prints each system's average rate under `Control Channel Decode
Rates:`. The rate is per second the control channel was on the air: a DMR Capacity Plus or Hytera
XPT rest channel, or an LTR repeater, sends only while there are calls, so such a site is judged
once it has sent for 5 seconds, not while it's quiet; nor is it shown lost while it's quiet, once
it has decoded. A site like that which never decodes still shows lost.

What to try, in order:

1. **The frequency.** Is it a current control channel for this site? Check RadioReference, or let
   [Scan for systems](guides/find-my-system.md) find it. Add the alternates too: the recorder moves
   to another when one stops.
2. **Inside the band.** The control channel should be well inside a source's band, not near its
   edge. The RF page's **Coverage** card shows where it falls.
3. **Gain.** Look at the RF page: **Headroom** near 0 or clipping means too much; a channel only a
   few dB above the floor means too little (or the antenna). Change it a few dB at a time.
4. **Frequency error.** A radio that's several ppm off can miss the channel entirely. Turn on
   AutoTune, or set the ppm that **Frequency error** reports. See [Radios](guides/radios.md).
5. **Decode page numbers.** **Eye opening** under 4 or **Phase error** over 20° means the signal is
   weak or distorted where you are: a better antenna or location helps more than settings. On a
   simulcast system, try another site's control channel.

If it decodes but fewer messages than usual with more lost ones, the Decode page says so in
amber: that points at reception (multipath, a marginal signal), not at traffic.

## "The control channel is another system's"

```text
Control channel 857.26250 MHz is not this system: NAC 2A3 (expected 2A4)
```

The site has a site lock (its `expect` in the config, set by the scan or by hand) and the
control channel it found belongs to a different system or site. Its grants aren't followed and the
recorder keeps hunting. Either the frequency belongs to another site (fix the control channel list),
or the expected identity is wrong (fix or clear it). See [Multiple sites](guides/multi-site.md).

## Calls are empty, or missing

- **Encrypted calls.** They show as `encrypted`. Encrypted audio can't be decoded,
  so by default they aren't recorded. `recordEncrypted` in the config records them anyway (there's
  no switch for it in the interface); they'll have no usable audio.
- **"Call not saved - no audio, or shorter than the minimum".** Calls with no decoded audio are
  dropped unless **Calls with no audio** is on in Call rules, and calls shorter than **Shortest
  call** are dropped too. See [Recordings](guides/recordings.md).
- **Garbled or broken-up audio.** Look at **Voice lost** on the Decode page. Over 8% is bad. The
  frequency table there shows whether it's one frequency (interference), the frequencies near a
  band edge (move the centre), or all of them (gain, antenna, ppm).
- **Calls you know happened aren't there.** The Radio system page's **Call outcomes**
  shows where they went: **No recorder** (raise **Recorders**), **Out of band** (a voice channel no
  source covers: click it for which frequencies, and how far each is past the nearest source's edge), **Not in file** (unknown talkgroups are off), **Ignored**.

## Nothing is recorded on a conventional channel

Conventional channels have no control channel to say when someone talks, so the recorder opens a
channel when its signal rises far enough above the noise floor: the squelch, 8 dB by default
(`squelchDb` for a system, **Squelch dB** for a channel).

- **Nothing at all:** lower the squelch a few dB, and check on the RF page that the channel is
  inside a source's band and the frequency is right.
- **Recordings of noise:** raise it.
- **A tone, NAC, colour code or RAN on the channel:** only transmissions that match are recorded.
  If it's wrong, nothing is. The **Heard:** row under the channel in Setup → Systems (the conventional system's card) shows the
  codes actually on the air; see [Tones](guides/tones.md).

More in [Conventional](guides/conventional.md).

## Dropped samples

The source's light goes red with `Dropping samples — CPU or USB can't keep up; calls lose audio`,
the RF page shows **Dropped** above zero, and the event feed says
`<source>: Dropping samples …`. `trunk-pro capture` prints how many it dropped too.

The radio delivers samples at a fixed rate and the driver has only a small buffer: if the app
doesn't collect them in time, they're lost.

**Where they were counted** points at which cause to look at first. The recorder counts each kind
apart:

| Kind | What it means | Look at first |
|---|---|---|
| **Queue full** | The source's decoder fell behind, its queue (256 blocks, a few seconds of samples) filled, and blocks were dropped there. | CPU: decoding for this radio |
| **Driver** | The radio's driver reported them lost: its buffers overflowed because the thread reading the radio ran late, or USB transfers failed. | A busy computer, then USB |
| **Unreported** | Nobody reported them: they show up as the radio's sample clock falling behind the computer's. For a radio over the network (`rtl_tcp`, SpyServer, SoapyRemote), whose samples TCP holds up now and then, only a steady shortfall counts: fewer samples than a crystal allows (0.1 % short), for 90 s running. | USB, then a busy computer; over the network, the server and the link |

**Unreported** is only what the clock shows, not where the samples went. It most often means the
USB bus, or the computer too busy to collect them in time, but a driver that undercounts its own
losses looks the same, and kinds can come together. So read it beside the other kinds and the
figures below.

The RF page shows the kinds under **Dropped** for each radio. Beside them are three figures for how
its decoding keeps up:

- **Decoding**: the share of the time its decoding thread was busy (in decoding work, including any wait for
  a CPU, so not the same as CPU use). Near 100 %, it can't keep up.
- **Queue**: its queue to the decoder at its fullest. Full, and blocks are dropped.
- **Waited**: the longest a block took from the driver to the decoder.

A minute that lost samples is summed up in the log, by kind, with the same figures and what the
biggest share most likely points at:

```text
Source 1: 3000 ms of samples lost in the last minute (3000 ms not reported, found against the clock); decoding kept its thread busy 41 % of the time, its queue was up to 1 % full, blocks waited up to 9 ms — nobody reported them; found as its sample clock fell behind the computer's: often the USB bus (a hub, the cable, the port, other devices on it) or the computer too busy to collect them in time; for a radio over the network, its server or the link dropping them; a driver that undercounts its losses looks the same
```

Here decoding had plenty of time and its queue stayed nearly empty, so decoding is an unlikely cause.
A minute with decoding busy 80 % of the time or more, or its queue half full or more, is logged too,
as nothing lost but close to it. That summary is the only loss message: a shortfall nobody
reported is counted as **Unreported** when it's found and told in the minute's summary. The stats
keep each kind by the minute (`<source>/dropped/driver`, `…/queue`, `…/unreported`), so an
hour can be looked at afterwards.

Causes, most likely first:

- **CPU.** **Queue full**, with **Decoding** near 100 % or **Queue** near full. Check the
  Platform page and **Decoding load** on the Overview too. A lower sample rate, fewer channels on
  that radio, fewer sources, or a faster computer helps.
- **USB.** **Unreported** (or **Driver**) while decoding keeps up. Several dongles on one hub or one
  bus, a long or poor cable, or a Raspberry Pi with a weak power supply. Spread dongles across
  ports. An RTL-SDR reports the samples its chip dropped at each retune or gain change.
- **A busy computer.** **Driver** or **Unreported** while this radio's decoding keeps up: something
  kept the thread reading the radio from running in time (other sources' decoding, other programs,
  power saving). If the queue to the decoder is full, the block is dropped there and counted as
  **Queue full** (the gap is filled, at a small fraction of what the samples cost, so one loss
  doesn't bring on the next; nor does it count against the control channel's decode rate or make a
  site hunt for another control channel), rather than letting the radio's own buffer overflow unseen. Receive threads run
  at real-time priority on macOS and Linux. On Linux that needs `CAP_SYS_NICE`; if it is refused, the log
  says once "can't run at real-time priority". Allow it with
  `sudo setcap cap_sys_nice+ep $(which trunk-pro)` and a restart. `sudo trunk-pro update` keeps it; after any other
  update, do it again. A user systemd unit
  can't grant it. File capabilities make the dynamic loader ignore `LD_LIBRARY_PATH`, so if UHD or
  SoapySDR are found only through it (radioconda, `/opt` installs), name the library with
  `TRUNK_PRO_UHD` / `TRUNK_PRO_SOAPY` (the path of the library file), or skip `setcap`.
- **Linux: "usbfs_memory_mb".** A USB transfer refused for lack of memory means the radios' transfers
  have used up Linux's USB memory (16 MB by default). The message gives the command to raise it.
- **Something else on the computer** hogging it for a moment (a backup, a screen-sharing session).
- **A radio on another machine** (SoapyRemote) can also lose samples on that machine, before they
  reach this one: look at both. See [A radio on another machine](guides/soapyremote.md#dropped-samples).
  The next section covers any radio over the network.

### A radio over the network

A radio behind `rtl_tcp`, a SpyServer or SoapyRemote sends its samples over TCP, which holds them up
now and then (a retransmit, Wi-Fi, a queue in a router or on either computer) and lets them through
late, all at once. Late isn't lost, so the recorder tells the two apart:

- **Link delay**, under **Dropped** on the RF page (`<source>/lateMs` in the stats, with its history
  on the source's page): how late its samples came in the last second, against the link at its best.
  Spikes are the network. A minute in which they came 250 ms late or more (more than one TCP
  retransmit) is told in the log's summary of the minute, as information:

  ```text
  Source 1: nothing lost in the last minute, but its samples came up to 640 ms late, the network or its server holding them up (late, not lost)
  ```

- **Driver**: what the server says it dropped. A SpyServer's are its skipped messages (a gap in their
  numbering), SoapyRemote's its overflows. `rtl_tcp` says nothing.
- **Unreported**: samples that never came, nobody saying so. The link may hold samples up, but it
  can't make a radio slower than its crystal: so every 30 s the recorder takes the least delay of the
  span, and when that rises by more than a crystal could account for (0.1 %, where a cheap RTL-SDR is
  off by some tens of ppm) three spans running, the samples are going missing on the way, and the
  rise is counted. A delay that lasts raises one span, not three, so it isn't counted. Smaller
  steady losses than 0.1 % look like a crystal and aren't counted.

While samples are going missing so, **Clock vs PC** isn't shown for the radio: its sample clock runs
slow by the share missing (tens of thousands of ppm for a few percent), which is no crystal's. Its
delivered rate is short by as much, and from 5 % short the dashboard says its rate is off.

What to look at, when **Unreported** counts for a radio over the network:

- **The link.** The log says what the stream needs as it starts, for example
  `2.500 MSPS … (80.0 Mbit/s)`. Wi-Fi or a busy 100 Mbit/s link may not carry it. A narrower sample
  format (a SpyServer's `cu8` instead of `cs16` halves it) or a lower sample rate needs less; if
  **Unreported** stops, the link was it.
- **The server.** Its radio's own USB (the causes above apply on that machine), its CPU, and its log:
  a SpyServer or `rtl_tcp` server that falls behind drops samples without numbering the gap.
- **Both, as Driver and Unreported together**: some drops the server says, more it doesn't.

**Airspys** drop a buffer (6.5 ms at 10 MS/s) when the thread taking them runs more than ~50 ms
late. The recorder takes the Airspy's raw samples and turns them into IQ on its own decoding
thread, so the thread reading USB only copies.
If an Airspy's channels ever look wrong (nothing decodes, or the spectrum looks mirrored), [tell us](https://github.com/TrunkRecorder/trunk-recorder-pro/issues).
On Windows, an Airspy or HydraSDR whose driver was replaced with Zadig (libusbK or libusb-win32) can't be opened: switch it back to WinUSB.

**USRPs** have a very small buffer by default, so the app asks UHD for a bigger one
(`num_recv_frames=1024`, about 260 ms at 8 MSPS) unless your device arguments set `num_recv_frames`
themselves. Other USRP messages: `USRP can't run at … MSPS (it offers …); set that sample rate`
(pick a rate the device supports) and `USRP: no samples for 3 s`.

## Clipping or "Peaks at full scale"

The source's light says `Gain too high · N% clipping` or `Gain too high · peaks at full scale`
(and the event feed the same, after the source's name). For the opposite the card suggests `Gain may be low · peaks … dBFS`
without changing its light, and not on a source that carried a call, or a control channel that decoded well, in the last day.
The Events page lists that one only once it's ticked under **Types**.
For the first two, the gain is too high, or there's a strong transmitter nearby. Lower the gain a few dB. On the RF
page, **Headroom** should stay a few dB above zero. More gain isn't better: past a point it
raises the noise and overloads the radio. See [Radios](guides/radios.md).

## No M4A files

```text
No M4A encoder found (install ffmpeg): calls are kept as WAV only
```

**Keep .m4a** needs an encoder: `ffmpeg` (any system), `afconvert` (built into macOS) or
`fdkaac`, found on your `PATH`. Install ffmpeg (`brew install ffmpeg`, `sudo apt install ffmpeg`).
`trunk-pro plugin list` says which encoder it would use. `M4A encoding is off: calls are kept as
WAV only` means the encoder is set to `none`. See [Recordings](guides/recordings.md).

## A plugin keeps failing

The Plugins page shows each plugin's state and last failure.

- `[<id>] exited (1); restarting in 4 s`: the plugin crashed. It's restarted automatically, waiting
  a little longer each time (up to a minute). **Restarts** counts these. Open **Last 24 h and
  log ▾** for what it said before it died.
- A plugin that stops because of its settings says why in its status and isn't restarted until
  the next Start. Fix its settings in Setup → Plugins.
- `[<id>] is falling behind: N event(s) dropped so far`: the plugin is too slow to keep up, and
  events it couldn't take were dropped. **Fell behind** (N events) shows it on its card.
- A service shown as down: the plugin failed 3 times in a row, or hasn't succeeded in 5 minutes.
  Check your internet (Platform page) and the plugin's key or URL.

To see exactly what a plugin does with a call, run it by hand against calls already on disk:

```bash
trunk-pro plugin run openmhz ~/TrunkRecorderPro/dcfd --limit 3
```

See [Plugins](plugins/README.md).

## "Updates from RadioReference keep failing"

Or **Sharing with the directory keeps failing**. The Events page says so when it has failed 3 times in a row, with what
the service answered. Recording isn't affected, and it is tried again by itself: after 5 minutes, then waiting longer
each time, up to 6 hours. It goes from the list when it next works. For a share, Setup → the system says when that is;
**Try now** doesn't wait.

- `RadioReference didn't take the login: …`: your premium subscription expired or your password changed. Setup → the
  system's **RadioReference** → **Sign out**, then sign in again.
- `Couldn't reach …`: check the internet connection (Platform page).
- `No answer from … in time`: the service was too slow. There's nothing to change here.
- To stop it, turn off the system's **Keep updated**, or its **Share**.

## "reset after a panic"

A bug in the recorder (a decoder reading past the end of its data on some unusual air, say) is a
*panic*. The recorder catches it, resets the part that panicked and records on. The log (and the
system's log on its page) says what was reset, and a log line `Panic on thread …` says where in
the code:

| Message | What happened |
|---|---|
| `Channel 851.01250 MHz reset after a panic: …` (a trunked site's voice channel) | Its receiver started afresh; its calls go on, missing a moment. A panic as the channel opens (decoding the moment before the grant) leaves that call not recorded, `decoderFailed` |
| `Channel 155.47500 MHz reset after a panic: …` (a conventional channel) | The channel closed, its call ended (saved, its end `decoderFailed`). It opens again on the next carrier |
| `A call's tone detectors reset after a panic: …` | Tones and pages found so far are kept |
| `Control channel decoding reset after a panic: …` | The site started afresh: its calls ended (`decoderFailed`), and it learns its band plan again |
| `… left off after 3 panics, till recording starts again: …` | The third panic of the same part (counted over the run: a voice channel's frequency keeps its count as it closes and opens again). A voice or conventional channel stays closed and its calls aren't recorded (`decoderFailed`); a site stays stopped; a call is recorded without tone detection. The Problems list shows **Decoder stopped** until the next Start |
| `Recording stopped by a panic: …`, then `Recording started again after a panic` | A panic anywhere else stops recording; it starts again by itself within a few seconds. Calls in progress may be lost |
| `Stopped by a panic again (started again 3 times in 10 minutes)` | It stopped for good: press **Start**, and report it |

Every one of these is a bug: please [report it](#reporting-a-bug), with the `Panic on thread`
line from the log and, if you can, a capture of the channel.

## The RAM spool

`No RAM spool (…): calls go to the recordings folder` means the spool couldn't be made; recording
carries on, writing to disk. Spool warnings in the event feed (filling, full) mean the plugins
aren't uploading as fast as calls arrive. Nothing is lost when it's full: calls go to the
recordings folder instead. See [Recordings](guides/recordings.md).

**RAM spool deleted** (Linux): systemd deletes a user's files in /dev/shm
when their last login session ends (`RemoveIPC`, on by default), as when the SSH session that
started `trunk-pro` closes, or someone logs in and out as the account a system service runs as.
The app makes the spool again, but calls waiting in it for their uploads are lost, and each
logout deletes it again. Run it as the [user service](install/linux.md#running-it-headless) or a
[system service](install/linux.md#as-a-system-service-under-an-account-of-its-own) with
`RuntimeDirectory=trunk-pro`, which keeps the spool in the service's own folder; or set
`RemoveIPC=no` in /etc/systemd/logind.conf and restart (or `sudo systemctl restart
systemd-logind`).

## The clock is off

The Platform light is amber or red with `The clock is … behind/ahead of <server>`, `The operating
system says its clock isn't synchronized` or `Calls are being stamped … <site>'s radio system clock`.
Calls processed while the latest clock check reports a problem say `"clock_off": true` in their
JSON. A call being recorded keeps the time it began with, so one that began before the clock was set
right can be off without the flag. The recorder hands calls to the plugins with the times they were stamped with: it
doesn't hold them while the clock is off. It only watches the clock
([Clock](guides/dashboard.md#clock)): the operating system keeps it, so that's where to fix it.

**Windows**, on a computer that isn't in a domain, sets its clock from `time.windows.com`, by
default about every 9 hours (since Windows 10 version 1703, the weekly interval in its settings is
held to its longest polling interval), so it can wander in between. In a terminal run as
administrator (if the Windows Time service is stopped, start it first with `net start w32time`):

```bat
w32tm /query /status
w32tm /config /manualpeerlist:"pool.ntp.org,0x8" /syncfromflags:manual /update
w32tm /resync
```

The first says which server it follows and when it last synchronized. The second replaces the
configured manual peer list so it follows `pool.ntp.org` (or a time server on your network, often your
router) at intervals Windows chooses itself, between about 17 minutes and 9 hours, without the
fixed-interval flag; Microsoft documents this form as a workaround for a specific Windows Time
SPIKE-state problem. The third synchronizes now. A computer in a domain follows its domain's time:
leave it to whoever runs the domain.

**Linux and Raspberry Pi:** `timedatectl` says `System clock synchronized: yes` and
`NTP service: active` when a time service keeps the clock. On a system using systemd's time-service
integration, `sudo timedatectl set-ntp true` enables and starts the first available network time
synchronization service; that doesn't by itself guarantee a reachable or accurate source. With chrony, `chronyc tracking` says what it follows
and how far off it is. A clock that stays unsynchronized usually can't reach its time servers
(UDP port 123): point the time service at one on your network. In Docker the container has the
host's clock, so fix the host's.

**A Raspberry Pi just after power-up.** Without a battery-backed real-time clock, a Pi may start
with an old time and remain wrong until its time service reaches a server. Calls recorded in the
meantime may have wrong timestamps. The dashboard may report that the operating system isn't
synchronized or show an offset from the time server. When the clock is corrected, a jump of at least
half a second can produce a `Clock jumped` event; calls already in progress keep the time correction
they began with. Check the clock again after synchronization. A Pi 5's real-time clock also works
while main power is connected; its battery preserves the time when power is removed. To avoid it:

- give a Pi 5 a battery for its clock (see Real Time Clock in the
  [Raspberry Pi documentation](https://www.raspberrypi.com/documentation/computers/raspberry-pi.html#real-time-clock-rtc)),
  or add a clock board to an older Pi;
- or, if you run the recorder as a
  [system service](install/linux.md#as-a-system-service-under-an-account-of-its-own) and use
  systemd-timesyncd, enabling
  [`systemd-time-wait-sync.service`](https://www.freedesktop.org/software/systemd/man/260/systemd-time-wait-sync.html)
  and ordering the recorder after
  [`time-sync.target`](https://www.freedesktop.org/software/systemd/man/latest/systemd.special.html)
  can delay startup until synchronization. Test this on your system before relying on it: startup can
  be delayed when the time server is unreachable, and ordering alone is not a guarantee that
  synchronization succeeded. The packaged user service cannot order itself after the system
  manager's target.

**An offline site.** Without a reachable configured time server, the Clock card shows the query
error; a previous measurement stops counting after an hour. On Linux, if the operating system reports
that its clock isn't synchronized, the Platform light is at least amber and calls processed during
that warning get `clock_off`, even if the clock happens to be right. A usable P25 Phase 2 radio
reference may instead report a larger offset. A radio reference that is invalid, old, or ten minutes
or more away is not used for the verdict. A local GPS-backed time service or a LAN time server can
give the operating system a reference; configure `monitor.timeServer` separately if the recorder
should measure against the LAN server. See [Clock](guides/dashboard.md#clock).

## Spotlight

On macOS, the Platform page may say **Spotlight indexes recordings**. Spotlight reads
every call you save into its index: disk writes for files nobody searches. Apps can't change
Spotlight's list, so do it yourself: **System Settings → Spotlight → Search Privacy**, click **+**,
and choose the recordings folder. The app checks again once a day. If it can't tell
(**Spotlight may index recordings**), click **I've done it** once you have. See
[Spotlight on macOS](guides/recordings.md#spotlight-on-macos).

## A browser or page is "Refused"

```text
Refused a page from http://192.168.1.50:3000: add it to server.allowedOrigins in the config to let it use the interface.
```

The app only lets its own pages drive it, so other web pages can't. Each interface it serves
uses the API on its own port: a page on port 8081 is refused on 8080. For a page served by
something else, add its origin to **Pages served elsewhere** in Setup > Interfaces. See
[Why a page gets "Refused"](guides/remote-access.md#why-a-page-gets-refused).

## Signed out, or locked out

With [signing in](guides/remote-access.md#signing-in) on, a browser without a token gets the
sign-in page, and a program gets `401` (`Sign in first: an access token as Authorization: Bearer,
?token=, or POST /api/login.`).

- **"Not a token here"** on the sign-in page: the secret is wrong, or its user was removed. A
  token's secret can't be shown again; ask an Admin to add you again (**New token**).
- **Signed out everywhere at once**: someone removed your user or made your token again, signing
  in was turned on, or `session-key` beside the config was deleted (what browsers' sign-ins are
  signed with: deleting it and restarting signs every browser out). A sign-in lasts 30 days. Signed
  out at every restart: the log says the recorder couldn't keep `session-key` (check the config
  folder's permissions).
- **No way to sign in, only View**: with **Without a token** set to **View**, the recorder shows
  the dashboard without asking. **Sign in** in the top bar (or `/signin`) is the sign-in page.
- **Locked out** (no Admin token left to you): on the recorder's computer, run
  `trunk-pro access off` (with `--config` if it uses another config) and restart the recorder.
  Then add a new Admin in Setup → **Access** and turn **Sign-in** back on.
- **A page from another origin gets 401** although it's in `server.allowedOrigins`: with signing
  in on, it must send a token too ([API docs](api/README.md#a-page-on-another-origin)).

## Where is the log?

The log always goes to the terminal (stderr) unless you turn that off. Opened as the Mac app or with
Windows' `trunk-pro-launcher.exe` there is no terminal to see: turn on **To files**. Set it up in Setup →
Recording → **Log**, or in the config's `log` section:

| Setting | What it does |
|---|---|
| **Level** | `info` by default. `debug` adds calls that weren't recorded; `trace` adds every control message. `--log-level` on the command line overrides it for one run. |
| **To files** | Off by default. Files go in `logs/` beside the config file (or **Folder**), named like Trunk Recorder's (`10-06-2026_1415_00.log`), a new one each day and at 100 MB. |
| **One file, for logrotate** | One `trunk-pro.log`, appended to and never rotated by the app. Send `SIGHUP` after logrotate moves it. |
| **To the system log** | syslog, on Linux and macOS |

The folder beside the config file is your app's config folder unless you used `--config`:
`~/Library/Application Support/trunk-pro` on macOS, `%APPDATA%\trunk-pro` on Windows,
`~/.config/trunk-pro` on Linux. Running as the systemd user service, the terminal output goes to
the journal:

```bash
journalctl --user -u trunk-pro -f
```

On Raspberry Pi OS, whose journal is in RAM only, that says "No journal files were found": use
`journalctl --user-unit trunk-pro -f` instead (with `sudo` if it shows nothing).

The journal isn't a terminal, so the log has no colour there. For colour, set **Colour** to
**Console**, and follow it with `journalctl --user-unit trunk-pro -f -o cat -a`: `-o cat` drops
the journal's own timestamps (each line has one already), `-a` passes the colour through.

The **Control channel log** at the bottom of a system's Radio system page is a live view of control messages, not this log.

## Making a capture

A capture is a recording of the raw radio signal. It lets someone else replay exactly what your
radio heard, which is the most useful thing you can attach to a decoding problem. The easiest way
is the **IQ capture** card at the bottom of the **RF** page, which works while recording and can
send the capture in for you: see [Captures](guides/captures.md).

From the command line, stop recording first (the dongle can only be open once), then:

```bash
trunk-pro capture problem.cu8 --freq 858500000 --rate 2400000 --gain 25 --seconds 30
```

Use the same centre, rate and gain as your source in Setup. Thirty seconds at 2.4 MS/s is about
145 MB, so compress it before sharing it. You can replay it yourself to try settings:

```bash
trunk-pro replay problem.cu8 --center 858500000 --rate 2400000 --cc 857262500
```

See [Command line](command-line.md) for all of `capture` and `replay`.

## Reporting a bug

Open an issue at
[github.com/TrunkRecorder/trunk-recorder-pro/issues](https://github.com/TrunkRecorder/trunk-recorder-pro/issues).
Include:

- the version (`trunk-pro --version`) and your system (macOS, Windows, Linux or Raspberry Pi, and
  which radio);
- what you did, what you expected, and what happened;
- the log around the problem, at `debug` level if you can;
- your config file. It can hold plugin keys and passwords: remove them first;
- for a decoding problem, a short capture (see [Captures](guides/captures.md)) and the system's
  frequencies, or its RadioReference page;
- for a dashboard problem, a screenshot.
