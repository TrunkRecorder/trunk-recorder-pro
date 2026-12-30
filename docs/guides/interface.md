# The built-in interface

Trunk Recorder Pro is run from your web browser. This page is a tour of the interface: the
frame around every page, Setup, the Listen page, events, quitting, reaching it from another
machine, and the other interfaces it serves. The
measurement pages (Overview, RF, Decode, Radio system, Platform, Plugins) and what their numbers
mean are on [The dashboard](dashboard.md).

The interface needs a browser with WebAssembly SIMD (Safari 16.4, Chrome 91, Firefox 89 or later); an
older one shows "This browser can't run the dashboard". When you start `trunk-pro` it opens the
interface at <http://localhost:8080>. If you closed the
tab, open that address again, or start the app again: a second copy notices the first one and
just opens the browser on it.

## The frame

On the left is the list of pages:

| Page | What it's for |
|---|---|
| **Overview** | Every system at a glance, today's numbers, the sources, the computer and the plugins in a line each, and what happened lately |
| **Listen** | A scanner over the recorded calls: hear them as they're recorded, pick the talkgroups, go back through the day |
| **RF** | How well the radios hear the air: noise floor, headroom, frequency error, dropped samples, the waterfall |
| **Decode** | How well signals turn into messages and voice, per system and per frequency |
| **Radio system** | The system as heard: talkgroups, radios, what happened to calls, calls on the air now (with live audio), the control channel log |
| **Platform** | The computer: CPU, memory, disks, network |
| **Plugins** | Each plugin's health, and installing and setting them up |
| **Interfaces** | Other interfaces (a player, a scanner wall) for people who listen, each on a port of its own: installing them, their ports and what they may do |
| **Setup** | Sources, systems, recording, the log, plugins |

A plugin that has a page of its own is listed under **Plugins**. Under the name is the version,
with a `v<x> available` badge when a newer release is out: click it for the release notes and to [update](#updating). Someone signed in as a View user
sees no **Plugins**, **Interfaces** or **Setup**, and **Platform** needs the app's host access.

Next to a page's name is a light, and hovering over it says why it is that colour:

- **green**: fine
- **amber**: worth a look (some control messages lost, a little clipping, a disk filling up)
- **red**: something is wrong (no control channel, dropped samples, a plugin that stopped)
- **no light** or grey: not recording, so nothing to judge

Across the top are:

- **Setup guide** (only while stopped): sets up a new system step by step. It opens by itself the
  first time, when the config is empty.
- the state: **Recording** (or **Replaying** when every source is a capture file), **Stopped**,
  **Starting…**, **Stopping…**, or **Disconnected** when the browser has lost the app.
- **Start** / **Stop**. If the settings can't start, **Start** is greyed out and hovering over it
  says why (for example "Add a source: a dongle or a capture file.").
- **Restart** (only while recording, and only when a change needs it): stops and starts again
  with the settings as they are now. **Restart to apply** is in the **To do** list too.
  **Undo changes** beside it puts back what a recording reads only at Start (its sources,
  systems, conventional channels and recording settings) as this one started with them, so no
  restart is needed. Changes that apply while recording stay: plugin settings, sharing, a
  source's name, and the rest of the config.
- **Sign in** (or who you are signed in as), when signing in is on.
- **Quit** (see [Quitting](#quitting)).

Banners under the top bar tell you about problems: `Not connected to trunk-pro — retrying…` when
the app isn't answering, errors (with **Dismiss**), `Replay finished` when a replay has run
through its captures, and, while stopped, what's missing from the setup with an **Open setup**
button.

Several browsers (or tabs, or machines) can have the interface open at once; they all see the
same recorder.

## Setup

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../img/shots/setup-systems-dark.png">
  <img src="../img/shots/setup-systems-light.png" alt="Setup, on its Systems tab">
</picture>

**Setup**'s tabs are in three labelled groups: **Capture** (**Systems**, **Radios**), **Recordings**
(**Recording**, **Data**) and **Connections** (**Access**, **Plugins**, **Interfaces**). The browser
version has no Data or Plugins. The number on a tab is how many of that thing you have. At the top
right, **Find a setting** takes a setting's name: pick a result and Setup opens its tab and card and
shows it.

| Tab | What's there | Details |
|---|---|---|
| **Systems** | Your systems, trunked and [conventional](conventional.md) in one list of cards (a chip on each says **Trunked** or **Conventional**), and **Add a system**, a menu of **Discovered** (what scans found), **Trunked**, **Conventional** and **Import…** (a Trunk Recorder config, or a [system from the directory](from-the-directory.md)); then **Scan for systems** and **Discovered** below the list | [Scan for systems](find-my-system.md), [P25](p25.md), [SmartNet](smartnet.md), [DMR](dmr.md), [NXDN](nxdn.md), [Conventional](conventional.md) |
| **Radios** | Your sources (dongles, other radios, capture files), **Add a source**, **Dongle not showing up?** | [Radios](radios.md) |
| **Recording** | **Recorder** (recordings folder, RAM spool, recorders, pre-roll, **One copy per multi-site call**, start on launch), **Key containers** (when a key file is locked), **Call rules**, **Advanced** ([**Digital voice**](recordings.md#how-digital-voice-sounds), **M4A audio**, **Signal taps**, **Log**) | [Recordings](recordings.md) |
| **Access** | Who may reach the recorder: **Direct connections** (this computer only, or other devices too) and **Reachable at** (every way to it found: network, tailnet, Tailscale Serve or Funnel, Cloudflare Tunnel), **Sign-in**, users and their roles, passkeys, **Proxy**, HTTPS. Desktop only | [Remote access](remote-access.md) |
| **Data** | Where the recorder keeps what it keeps: **Store** (SQLite or PostgreSQL), **Writing less** (**Normal** or **Low-write**, the call history indexes, **Write every**), **Radio registry** and **How long** (call and dashboard history, in days); then **Export and delete** (a CSV per table, **Delete**, **Compact DB…**). Desktop only | [The store](../configuration/storage.md) |
| **Plugins** | Each plugin's settings | [Plugins](../plugins/README.md) |

There's no Save button. Every change is saved to the config file a moment after you make it. Beside
**Find a setting**, Setup says how changes stand: **Saved** (**Saved · live** while recording),
**N not applied** (plugin changes held until **Apply**), **Restart to apply** or **Next app start**.
Most changes take effect the next time you press **Start**. A few apply while recording:
talkgroup files (including the **Ignore** button on the Radio system page), the **Log**
settings, and plugin settings (the plugin changed restarts with them).

What's waiting on you is one **To do** list at the top of Setup, with a count on the tab each item
is on, and a pill at the bottom of every page (*3 to do*, **Show** each in turn):

- what an import from Trunk Recorder couldn't finish (**Import…** on Setup → Systems; see
  [Migrating from Trunk Recorder](../migrating-from-trunk-recorder.md)), with **Show** and **Dismiss**;
- plugin changes held until **Apply** (while recording, a change that would restart a plugin
  waits), with **Show**, **Apply** and **Discard**, and **Apply all**;
- **Restart to apply**, when a change takes effect on the next Start, with **Restart**.

## Listen

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../img/shots/listen-dark.png">
  <img src="../img/shots/listen-light.png" alt="The Listen page">
</picture>

Listen works like a scanner app (rdio-scanner and its kin): each call plays once it's recorded,
one after another. On the left is the display and its buttons, on the right the recent calls and
the talkgroups to hear.

- **Live feed**: on, each new call you've chosen is queued and played in turn; `Q` is how many
  are waiting. Off, nothing new plays. A call is heard once it ends, so the feed runs a call's
  length behind the air. Turning it on also turns off **Listen live** on a system's Radio system page (one sound
  at a time).
- **Hold sys** / **Hold TG**: only the current call's system, or its talkgroup, plays until you
  press it again.
- **Pause** stops the audio and the queue keeps filling; **Replay** plays the current call from
  the start (or the last one again); **Skip** goes to the next.
- **Avoid** stops playing the current talkgroup until you press it again; **30 / 60 / 120 min**
  avoids it for that long.
- **Save** downloads the call's audio.

The display shows the talkgroup's name, its description, tag and category from the talkgroup
file, the system, the talkgroup ID, the frequency, the first radio to speak and how far into the
call it is (click the bar to jump). **Recent** under the buttons is the last five calls played;
click one to hear it again.

Encrypted calls and calls whose audio wasn't kept (**Keep .wav** and **Keep .m4a** off) are left out. A call
kept as M4A plays the M4A, else the WAV.

### Calls

The calls recorded, newest first: the 300 newest in the call store when the app started, then
each new one. Click a call to play it now; the feed goes on after it. **Selected only**
hides the calls you wouldn't hear (their system, site or talkgroup isn't picked). **Load older** reads further back, 200 calls at a time, as far
as the store keeps calls (`storage.retentionDays`, 120 days by default). In **Low-write** mode, or
with the store off, only the recent calls are listed. The filter box finds the listed calls by
talkgroup (number or name), by a radio that talked on them (its ID, as shown, or its name or
talker alias) or by what was decoded from them; **Load older** to look further back.

A radio is looked up in the call store too, not only among the calls listed: type its ID whole
(an MDC1200 radio's hex, with or without `0x`), or three or more letters of its name or talker
alias, and its stored calls are listed, newest first, with **Load older** going further back
through that radio's calls. A name that fits more than 8 radios looks nothing up until you type
more; names given by a pattern in the unit names file aren't looked up (type the ID). This needs
the store's **Radio call history** index (Setup → Data); without it the line under the filter
box says so, and the box finds the listed calls alone. A radio's own page on the dashboard (click
it in a system's **Radios** table) lists its calls the same way.

A call that carried one of its system's [signals](signals.md) (a page, an alert tone) shows each by
name, on its row and on the display (hover one for its ID). The filter box also finds a call by a
signal's name or ID, and **Signals only**, there once a system has signals, lists only the calls
that carried one.

### Talkgroups

What the feed plays: every system and talkgroup, from the talkgroup files and what's been heard.
Untick a system or a talkgroup to stop hearing it; the **Groups** and **Tags** chips (the
talkgroup file's Category and Tag) switch all of theirs at once, and a dashed chip means some are
on. **All on** and **All off** do everything. Talkgroups heard but not in a file are on until you
turn them off.

A system of [several sites](multi-site.md) has a **Sites** row. Pick a site (the one nearest you, say), or a
few, to hear only the calls they heard; **All** goes back to every site's. A call that several sites heard
is saved once, so what plays is its best copy, which may have come from another site. A call counts for a site
that recorded it, not one that only announced it. **All on** goes back to every site too.

What you pick, holds and avoids are kept in this browser, so another browser (or another
computer) has its own.

## Events

The **Lately** card on the Overview lists notable things as they happen, newest first, with a
coloured light. Click one to go to the page about it; click the card's title for the **Events**
page, which lists every event kept. There, **Problems** shows only the amber and red ones, the
page buttons (**Radio system**, **Decode**, **RF**, **Plugins**, **Platform**) narrow them to what
each page is about, the system list to one system, and **Find…** to words in them; **Download CSV**
saves what's shown (start, end, level, page, system, the event, seconds it lasted, times it came).
**Types** chooses which types of event are listed, by page: untick one to stop seeing it here, in **Lately** and
on the Radio system pages. The lights and the pages themselves still show the trouble. *Gain may be
low* is off to begin with. **Clear** leaves the events so far out of those lists, except what's still going on;
**Show cleared** brings them back. Both are this browser's own: the recorder keeps its events, and other
browsers and apps list them as before.
Each Radio system page lists its own system's latest events too.

A trouble is one of the [problems](../api/README.md#problems) the recorder judges, the same ones
that turn the lights: its row says it in the same words as the light, starting with what it's
about (`<system>: …`, `<system> site <name>: …`, `<source>: …`, `<plugin>: …`; the computer's say
it themselves), and its end is `Cleared · …`. A trouble shorter than 10 seconds isn't listed. A
trouble and its end are one row, with how long it lasted. One that comes back within 15 minutes the
same way is the same trouble going on: the row counts it (`×12 over 4 h`) instead of adding two
rows each time. `going on` means the recorder has it now; **Going on** counts those amber and red.
Switching a site off, releasing its radio or stopping recording ends its troubles. Some of them:

| Event | Colour | What it means, and what to do |
|---|---|---|
| `<system>: new talkgroup …` | info | A talkgroup you hadn't heard before. Worth a look on the Radio system page; add it to your talkgroup file if you want a name for it. |
| `<system>: new radio …` | info | A new radio ID. Only reported once the app has a baseline for the system. |
| `<system>: <signals> (<text>) on talkgroup …` | info | A signal pattern (a page, a tone) was heard on a talkgroup. Without a named signal it reads `<system>: <text> on talkgroup …`. See [Signals](signals.md). |
| `<system>: Control channel lost, hunting · … MHz` | red | The control channel stopped decoding and the recorder is hunting for another. Check the antenna, gain and frequency; see [Troubleshooting](../troubleshooting.md#the-control-channel-isnt-decoding). |
| `<system>: Control channel decoding panicked 3 times` | red | Its decoding broke three times and is left off until recording starts again. Please report it with the log. |
| `<source>: Dropping samples …` | red | The computer or USB bus isn't keeping up; calls on that source lose audio. See [Troubleshooting](../troubleshooting.md#dropped-samples). |
| `<source>: Gain too high · …% clipping` | amber | More than 0.5% of samples are at full scale: the gain is too high, or a strong signal is nearby. Lower the gain a few dB. |
| `<source>: Gain may be low · peaks … dBFS` | info | The source's samples stayed tiny for a minute (their peaks average the dBFS shown) and in the last day it carried no call, trunked or conventional, and no control channel that decoded well: the gain may be too low. A suggestion, not a warning, and not listed until you tick it under **Types** (the source's card on the RF page says it either way): a source on a few quiet channels can look like this at a working gain. Try a few dB more, or **Tune gain**: once it finds no better gain (and the radio isn't changed since), this isn't said. |
| `<plugin>: …` | red / amber | A plugin's own status, or a service it talks to isn't answering. See the Plugins page. |
| `<system>: Speech codec not set up …` | amber | A TETRA system's calls are followed, not recorded, until its codec is set up in Setup. |
| `Some hosts checked don't answer: …` / `No host checked answers …` | amber / red | Hosts checked (`monitor.checkHosts`) stopped answering. |
| `The <name> disk is …% full` | amber / red | The recordings or app data disk is under 10% free (amber), under 5% (red). Free some space, or turn on M4A and the clean-up options in [Recordings](recordings.md). |
| `Memory is under pressure`, `CPU at …%`, `Running hot: … °C`, `The Pi is throttled …` | amber / red | The computer is short of memory, busy, hot or throttled: decoding may fall behind. |
| `The RAM spool is …% full: …` | amber / red | The RAM spool is under 25% free (uploads aren't keeping up), under 10% (calls will soon go to disk). Check the plugins. |
| `RAM spool full: … calls to the recordings folder` | red | Nothing was lost; those calls went to disk. Make the spool bigger, or find out why uploads are slow. |
| `The RAM spool was deleted … while running (made again)` / `The RAM spool is gone …` | amber / red | The spool's folder was removed while recording. Calls go to the recordings folder until the spool is made again. |
| `Can't write to the recordings folder: …` | red | Files aren't being saved. Hover for the reason and the fix. |
| The clock's verdict (`The clock is … behind/ahead of <server>…`, `The operating system says its clock isn't synchronized: …`, `Calls are being stamped … behind/ahead of <site>'s radio system clock…`) | amber / red | See [Troubleshooting](../troubleshooting.md#the-clock-is-off) and [Clock](dashboard.md#clock). |
| `Clock jumped … forward` (hover: its time service set it, or the computer slept) / `Clock set back …` | amber | The wall clock jumped by half a second or more. Calls begun from then on are by the new time; a call being recorded keeps the time it began with until it ends. |

On a system with more than one site, a site's troubles say which: `<system> site <name>: …`.

The app keeps the last 1000 events in memory (and 500 new talkgroups, radios and signals apart, so a
new system's thousands of radios don't push the rest out), so a browser that opens later still sees
them; they are not kept when the app quits. There are no alerts (email, push) yet: events only show in the
interface.

## Quitting

**Quit** stops recording (calls in progress are saved), stops the app, and shows
`Trunk Recorder Pro has quit`. If it's recording, it asks first. Ctrl-C in the terminal and
`SIGTERM` (`systemctl --user stop trunk-pro`) do the same. On macOS,
**Quit** in the menu of the app's [menu bar or Dock icon](../install/macos.md#running-it) does too, and on Windows that of its
[icon by the clock](../install/windows.md#running-it) (or, run in a console, closing the console window).

To start recording again after a restart without touching anything, turn on **Record when the app starts** in Setup → Recording (or start with `--start`).

## Updating

When a newer release is out, `v<x> available` shows beside the version. It opens what there is to do:

- **Update now**, where this copy can install it itself. **No platform can yet.**
- Otherwise why not, and the command that updates it when there is one (in Docker, say), with the release's downloads.

**Update now** downloads the new version, checks it and tries it with your config, while recording goes on. Then the calls in
progress are saved, and the recorder restarts on it and goes on recording. Every browser that's open shows how far it is;
closing the window, or the browser, doesn't stop it.

| It says | What it means |
|---|---|
| `v<x> ready` | There's something to know first: a plugin that won't work with the new version, say, or a list of calls that starts empty. **Update anyway** goes on; **Not now** leaves it as it is, recording |
| `Updating to v<x>`, in place of the app | The recorder is restarting. The page loads again by itself once the new version runs, usually within seconds |
| `This can take a few minutes` | The new version hasn't answered yet. If it isn't working after 3 minutes (longer when it changes the call store), the version before is put back |
| `The update to v<x> failed` | Why, and that the version you had is running. **Try again** starts over |
| `It hasn't come back yet` | Look at the recorder's computer: start the app if it isn't running, and see its [log](../configuration/server-and-log.md#log) |

A change you've made in Setup is saved before the restart. Plugin changes you haven't applied yet are still there afterwards,
except those to settings with a password or a key in them: the page says which plugin's to make again. A window you're
filling in (an import from RadioReference, say) isn't kept.
What's played live goes on once the page has loaded again; if the browser doesn't allow that before you click in the page, it
says so. A View user sees that a release is out, and nothing to install it with.

`trunk-pro update` does the same [from the command line](../command-line.md#update).

## Remote access

By default the interface only answers on this computer (`127.0.0.1`). To reach it from another
machine, choose **Other devices too** under **Direct connections** in Setup → **Access** and restart
the app (or start with `--bind 0.0.0.0`), or leave it as it is and use an SSH
tunnel (`ssh -L 8080:localhost:8080 you@recorder.local`). Signing in is off until you turn it on
in Setup → **Access**. All of this, with HTTPS, passkeys, proxies and Cloudflare
Tunnel, is in [Remote access and signing in](remote-access.md).

## Other interfaces

This interface is for whoever runs the recorder. For people who just want to listen, the
recorder serves other interfaces besides it — a player, a scanner wall, a phone page — each on a
port of its own, with access only to listen unless you say otherwise. The **Interfaces** page
installs them from the interface store, adds folders of your own, sets their ports and what they
may do. See [Interfaces](../interfaces/README.md).

## In the browser version

The browser version (no install) has the same pages except **Plugins**, **Interfaces** and **Platform**, and no
**Quit**: it records in the tab, keeping the screen awake while it does, and keeps calls in the
browser. See [In the browser](../install/browser.md).
