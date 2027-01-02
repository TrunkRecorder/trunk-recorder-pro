# Changelog

Each version's section is its GitHub release notes (CI copies the section
under `## [<version>]` when the tag `v<version>` is pushed).

## [Unreleased]

- Dashboard: **the graphs stay put as calls start and end.** **Active calls**, **Channels now** and **Channels on this
  source** scroll in a space of one height, also while listening live, and the talkgroups on the air take one line on
  **Overview** and **Radio system**. **Lost calls** is now under the system's graphs.

### Added

- **Loudness can be evened out for each transmission**, so a quiet talker is as loud as a loud one in the same call. It was
  one gain for the whole call, and a loud page kept the voice after it quiet. Setup → Recording → **Level each**:
  **Transmission** (`normalizeBy`), for every system or one. Each page or other pattern of tones is levelled too, whole, so its
  tones keep their levels against each other. Calls are levelled whole unless you change it.
- **Radio system page: pick which sites to show** (#537), for a system of several: **Sites** on **Active calls**, **Lost calls** and
  the **Control channel log**, one pick for all three. In the log it works on the lines already there too, stopped or playing.
- **Decode: a system's Channels now shows the site picked on its page**, as the rest of the page does, not every site's channels.
- **A call says when it's private**: `unit_to_unit` in its JSON, and in the live calls plugins and interfaces are told of, when its
  `talkgroup` is a radio rather than a group. Nothing told plugins so. On TETRA, whose talkgroups and radio IDs are the same size, a
  private call was uploaded to Broadcastify Calls as a talkgroup's. The Broadcastify plugin needs its next version too to leave them out.
  Private calls on conventional DMR and NXDN channels say so as well, and the radios called are no longer listed among the talkgroups heard.

### Fixed

- **DMR Tier III and Capacity Max: a call's radios are the ones talking** (#536). A site repeats a call's grant while it goes
  on, for radios joining late, and some name the radio that set the call up in every one. Each was taken for a change of talker, so
  the call's list of radios went back and forth about once a second, mostly naming the wrong one, in its JSON, in what plugins are
  sent and on the dashboard. With conversation mode off, it could cut a transmission into several calls.
- **Fewer duplicate recordings on a system of several sites** (#451). A site's copy of a call was saved too, as **Audio of its own**,
  when all it had that the kept copy didn't was audio it couldn't decode: most often a fraction of a second on P25 Phase 2, some
  seconds after the talker stopped. Now only voice that was decoded counts. Sites set up as separate systems each still save their own.
- **With `conversationMode` off, a fade no longer cuts a transmission in two** (#367, from VoltTech21). On a weak site, voice
  lost for more than half a second made the rest a call of its own, which no other site had. Now it stays one call when the
  frames after the gap go on from those before it: for up to 3 s on P25 Phase 1, and up to 1 s on Phase 2, DMR, NXDN, ProVoice and
  TETRA, trunked and conventional. A talker announced in the gap still starts a new call. Where each site heard something the
  others missed, their copies are still all saved.
- **`minTransmissionS` weighs a transmission with a fade in it as one**, so a short piece before or after the fade is kept. Calls on weak sites can be longer.
- **`lost_frames` counts P25 Phase 1 fades of up to 3 s**; it was 1 s.
- **ProVoice: with `conversationMode` off, a call ends 1 s after its voice stops**, not half a second, in case it comes back.
- **TETRA: a private call's voice is no longer saved at the end of a talkgroup's call** (#540). When the end of a
  talkgroup's call wasn't heard, its recording stayed open on its slot for some seconds, and took in whatever call the site
  put there next. Each call's voice carries the number (usage marker) its site gave the call, and now a call takes only the
  voice under its own.
- **With unit-to-unit calls off** (`recordUnitToUnit`), one given the channel of a talkgroup's call whose end wasn't heard now
  ends that call, as it does with them on. Before, on any system, the talkgroup's recording could take the private call in.
- **P25: encrypted voice is no longer saved as clear where a radio's encryption sync isn't as the standard has it** (#547).
  The recorder ignored such a sync, and when the radio's link control didn't say the voice was protected either, the call was
  saved as noise, even with `recordEncrypted` off. Now two such syncs in a row that name the same cipher mark the
  transmission encrypted, on Phase 1 and Phase 2. On Phase 1, where no sync says anything, the voice itself does: encrypted
  voice keeps naming pitches no radio sends. Where only the last octet of the message indicator is the radio's own, its voice is
  decrypted too, with the key.
- **P25 Phase 1: weak clear calls are marked encrypted less often.** An encryption sync misread from a weak signal can name a
  cipher that doesn't exist, and one was enough to mark the call encrypted and drop its voice. Now it's ignored, as on Phase 2. A
  radio that really uses a cipher the recorder doesn't know is marked from its second sync in a row, on both.
- **P25 Phase 1: a little more link control and encryption sync from weak signals.** About 1.4 % more of each is read from 3 to
  10 dB, for about one more misread per 34 gained: the soft Reed–Solomon decoder keeps two parity symbols spare on a try with
  erasures, not four (the header's stays at six).
- **A clear transmission right after an encrypted one is no longer left out of the call** (#547). The encrypted one's mark
  stayed for the next voice to come when nothing of it was recorded, so a clear answer to it was dropped. Now a transmission that says it's clear is kept: on P25, DMR and NXDN by its own header.
- **Trunked: a clear transmission is no longer left out because its call was encrypted earlier.** Any news of such a call
  marked whoever was talking as encrypted; now only a message that says so does. On TETRA, each talker's own grant says whether
  they're encrypted, where one that was had marked the rest of the call.
- **A call's radios are marked encrypted only for their own transmissions** (#547): P25 and DMR say a transmission is encrypted
  before they name its radio, and the one that talked before it was marked.
- **`tool corpus`: two runs at once no longer empty files in the cache they share**, or your own recordings added to it.
  `run` and `fetch` also refuse capture ids given without `--only`, which they ignored, and took every capture.

## [0.9.1] — 2026-12-28

**If 0.9.0 didn't start because of a system's own `"vocoder": "fixed"`, this version reads that config again.** It also
fixes work that overlapped: plugins restarted twice in a row, and the recordings folder changed while the old one was
still being checked.

### Fixed

- **A config where a system's own voice decoder is `fixed` is read again** (#530): 0.9.0 refused it and didn't start. It
  takes a config edited by hand, as 0.8.6 and before had no such setting for a system. The system now follows Setup → Recording's
  decoder, and the log says so.
- **macOS: changing the recordings folder during the Spotlight check** (#531) no longer leaves
  `trunk-pro-spotlight-check-….txt` in the old folder, or has the Platform page say the wrong thing about the new one.
- **Plugins restarted twice in a row** (two edits in Setup, or one turned off and on again) no longer run beside the ones
  still stopping, which use the same data folder, and calls that came in between still reach them.
- **Changing the recordings folder while the old one is still being checked**, as when a network share hangs, now checks the
  new one too. Before, a folder that can't take calls wasn't reported until a call failed to save.
- **Two saves of one file at the same moment** no longer make one of them fail.

## [0.9.0] — 2026-12-28

**P25 Phase 1 and ProVoice calls sound different after updating:** a new decoder, Radio-like, plays them, unless you had
chosen Enhanced or mbelib. To stay nearest to how they sounded, choose **Standard** under Setup → Recording → **Advanced** →
**Digital voice**. Each system can have a voice of its own there now too. Also new: EDACS Extended Addressing sites, picking
which sites to hear in Listen, choosing which events are listed, and an icon by the clock on Windows. One corrupted P25
message no longer puts calls on wrong frequencies.

### Added

- **A choice of how digital voice sounds, for each system** (#504): Setup → Recording → **Advanced** → **Digital voice**, and in a
  system's own card. Before, there was one choice, for P25 Phase 1 and ProVoice, and none for a system of its own.
  - **P25 Phase 1 and ProVoice** have one decoder (`vocoder`, Radio-like by default), **P25 Phase 2, DMR and NXDN** another
    (`ambeVocoder`, Enhanced by default, which always played them).
  - **Radio-like** is new (`"vocoder": "radio"`): shaped after the decoder in the radios themselves.
  - **Quieter pauses** (`quietDb`, 12 dB) turns down the background between words, as radios do. 0 leaves it as it was sent.
- **Listen: pick which sites to hear** (#524), for a system of several: **Sites** on the **Talkgroups** tab. With one
  picked, the feed plays only the calls that site heard, in their best copy, so sites can stay together under one system
  (each call saved once) and you still follow the one nearest you. The Calls tab's **Selected talkgroups only** is now
  **Selected only**, as it goes by site too.
- **Windows: an icon by the clock instead of a console window** (#512). Open the new `trunk-pro-launcher.exe`: click the
  icon for the interface, right-click it for how the recording is, Start, Stop and Quit. There is no window to close by
  mistake, and a start that fails says why. `trunk-pro.exe` beside it runs as before, for a command prompt or a script,
  with its log in the console; opened with the launcher, the log is kept only with **To files** on (Setup → Recording →
  Log). A shortcut you made to `trunk-pro.exe` still opens the console: point it at the launcher.
- **Lists of frequencies say the site** (#514), for a system of several: **Channels on this source** on the RF page,
  **Channels now** and **Frequencies** on the Decode page, and the Radio system page's **Out of band**. The last two are filled in
  from each frequency's first call after updating, and need **Activity by site** (Setup → Data, on by default).
- **A call's JSON says how many voice frames never arrived** (#506): `lost_frames`, for the call, each 10 s of it
  (`errorList`) and each site's copy (`copies`), in the API's calls too. Voice lost whole to a fade is in no other count, so
  a call could have a gap in its speech and `bad_frames` 0. It is counted for P25, DMR, NXDN, ProVoice and TETRA. The other counts are as they were.
- **Plugin SDK 0.27.0** has what recorder 0.8.6 says of voice frames (`VoiceFrame::lost` and `air`, `FrameErrors::lost`) and
  `CallRecord::vocoder`. Code that builds a `VoiceFrame` or `FrameErrors` itself needs the new fields.
- **Plugin SDK 0.28.0** has what recorder 0.9.0 says of a call's voice frames: `lost_frames` in `CallRecord`, `ErrorInterval` and
  `CallCopy`. Code that builds one of those itself needs the new field. Plugins already built keep working.
- **EDACS Extended Addressing (EA) sites.** Setup → the site → **Extended Addressing (EA)** (`extendedAddressing`)
  reads their control channel: 16-bit talkgroups, 20-bit radio IDs, group, individual and all-call voice, analog or
  ProVoice. Read as a Standard site, one showed its calls as analog and recorded them on the wrong channels (#479);
  now the log says when a site looks like an EA one. LCNs learned that way are left out once the setting is on. Tested
  on a recording of one real site, with digital group calls: the first half second or so of a transmission can be silent.
- **Choose which events are listed** (#509). Events → **Types** has a tick for each type, by page: untick one and it's
  gone from the Events page, **Lately** and the Radio system pages. **Clear** leaves out the events so far, except what's
  still going on; **Show cleared** brings them back. Both are kept in your browser and change nothing for anyone else.

### Changed

- **P25 Phase 1 and ProVoice calls sound different: Radio-like plays them now** (#504), what listeners picked over the Fixed-point
  decoder, the default before. Every config saved until now says `"fixed"`, chosen or not, so those change to Radio-like too, once,
  and the log says so. Enhanced or mbelib, if you chose it, stays.
- The **Fixed-point** voice decoder is gone. **Standard** (`"vocoder": "standard"`) is the same method, repaired: choose it to stay
  nearest to how calls sounded. A call's JSON says which decoder played it, so `fixed` isn't in new ones.
- With the **Enhanced** decoder, a P25 Phase 1 frame right at the limit of too many bit errors is now refused, as it always was with the
  default decoder, and voice lost to a fade is repeated for 3 frames, not 4, before it goes quiet. A call's `bad_frames` can be a few higher.
- `tool voice` and `tool revoice` play P25 Phase 1 and ProVoice as the recorder does unless told otherwise: Radio-like, not Enhanced.

### Fixed

- **P25: one corrupted band plan message no longer puts calls on wrong frequencies.** One that passed its checksum by
  chance was used until the site next sent its own, so grants named channels it doesn't have, and a shared system could
  take them to the directory (#515). A band plan unlike the one known is now used once the site sends it twice in a row.
  One corrupted grant can still name a wrong channel.
- **The quiet between words is no longer turned into clicks** (#504), which made P25 dispatch consoles sound "pixelated": the Fixed-point
  voice decoder's whole-number arithmetic left a few clicks among silence, there and under a quiet voice, where there should be a soft
  hiss. Every decoder works in full precision now.
- **P25 Phase 2, DMR and NXDN: the bits that shape the low part of the voice are read in the order radios send them.** They were read in
  the order the standard prints, which real NXDN and Phase 2 transmissions don't follow.
- **P25 Phase 1 voices follow the radios' own rule for the deepest part of the voice**, where it isn't the one the standard prints.
- **"Gain may be low" no longer said of a radio that's working** (#509). It was left unsaid for a day after a call, but only
  a trunked call counted, so a radio on analog or other conventional channels got it whenever they were quiet. Their
  calls count now, and so does a control channel that decodes well. It is also no longer listed in Events unless you tick it
  under **Types**: the source's card on the RF page still suggests it.
- **Setup: what you're editing stays open.** Changing a signal's **Kind** closed its row, from 0.8.6 (#510). So did
  correcting a channel's code that couldn't be read, or changing its mode. Clearing the last setting under a plugin's
  **More**, or the last of a system's **Neighbour names**, folded it away; a system's section under a plugin folded once
  what it needed was filled in, and a copy's when it was turned off; and renaming a conventional system could fold its
  **FCC licenses**. Nothing entered was lost.
- **Setup shows Conversations on conventional systems** (#519), under **Call rules** → **Recording**. They always followed
  it, analog channels too, but Setup hid it there: turned off on the Recording tab, it split their calls at each drop of
  the carrier with nothing to say why. With it on, a page's tones and the voice after them stay in one call when the gap
  is shorter than **Call timeout**.
- **Importing a Trunk Recorder config keeps `conversationMode`**. It was left out, with a note that it isn't supported.
- **macOS: no more `trunk-pro-spotlight-check-….txt` files left in the recordings folder.** The recorder writes one to see
  whether Spotlight indexes the folder, and left it there when it was quit within about two minutes. Quitting takes it
  away now, and those already there are removed.
- **Windows: signing out or shutting down saves the calls in progress.** Windows doesn't tell a console program that loads
  its window library, as ours does, so the recorder was ended without warning.
- **The interface protocol has a P25 voice frame's `lost`** (#505): 0.8.6 sends it to interfaces listening with `voice`, but
  `protocol.ts`, the JSON Schema and the API guide didn't have it, so a strict check against the schema refused those messages.
- **A P25 voice frame's `lost` no longer counts the quiet between two transmissions**: with the end of one and the start of
  the next both lost to a fade, 0.8.6 said up to 45 frames had gone missing where none were sent. On Phase 2 that is told
  where the slot was granted for another talkgroup by then, or the voice isn't where the last transmission's would be.
- **An NXDN Type-C control channel's decode rate no longer drops after a pause**: when the radio stopped for a while, or
  samples were lost on their way from it, every frame that would have come meanwhile was counted as bad.
- **A signal heard as a beep is now logged, shown in the event feed and Tones, and told to plugins.** That's a Long tone
  signal whose 1 s tone was heard a little short (0.85 s or more), and any Beep signal. Only the call's JSON named it
  before, so an alert could go by with no notification. Other beeps are still left out. The **Tones** card lists them
  under **Heard** with the rest, so its **With beeps** choice is gone.
- **An analog call that carries only one of your signals is no longer dropped as noise.** A call that is one steady sound
  isn't saved, and that took in a 1 s alert tone heard a little short, a Beep signal, and on airband a Long tone signal.

## [0.8.6] — 2026-12-26

Radios that share a name can be told apart: hover one for its ID, or turn on **Radio IDs**. Two fixes keep an edit in
Setup on what you picked while another browser changes the list, and keep a failed call's files after updating from
0.8.1. There is nothing to change in your settings. **For plugin makers:** voice frames say more about how they were
received, and a call's frames file is about three times as big.

### Added

- **P25 voice frames given to plugins say where voice went missing**: `lost`, how many frames sent just before one
  never arrived. Voice lost whole to a fade left no trace before: the frames on either side were simply next to each other.
  The audio is as it was.
- **The voice-frames file given to plugins has each frame as it was received** (P25, DMR, NXDN, ProVoice): its bits before
  error correction, how sure the receiver was of each, and the errors in each codeword.
- **A call's JSON says which vocoder made its audio** (`vocoder`).
- **A radio's ID is on hover wherever it's listed by name** (#496), with **Radio IDs** on a Radio system page to
  show IDs beside the names. Each browser remembers its own choice.

### Fixed

- **Updating from 0.8.1 no longer forgets that a plugin failed on a call still waiting for another** (#497): with
  **Keep when a plugin fails** on, its files are kept, as they are on 0.8.1.
- **An edit in Setup lands on what you picked, though another browser changed the list meanwhile** (#498): channels
  ticked in **Move channels** and where they go, the system a scan's result is added to, and what a "Remove?" was asked
  about (a source, a site, all of a system's channels, joining two systems). Before, one added or removed above it
  elsewhere could shift the edit to its neighbour. What's gone by then is left out.
- An open card in Setup stays its own system's or source's when another browser adds or removes one before it.

## [0.8.5] — 2026-12-26

Three things for plugins' settings, which the Radio2Text plugin uses: a code to match is shown large in a box of its
own, a button is greyed while it doesn't apply, and a plugin knows what the recorder is called. There is nothing to
change in your settings.

### Added

- **A plugin can make a value it fills in stand out** in its settings: large, in a box of its own, with a copy button
  (`"x-callout"` on a read-only setting). For a code to match against another screen, as when connecting to a service.
- **A plugin's button can be greyed while it doesn't apply** (`"x-enabled-when"` on an `x-actions` button): a Connect
  button once the plugin is connected.
- **Plugins are told what the recorder is called** (`hello.host.recorder`; SDK 0.26.2): its **Recorder name** in Setup,
  else its computer's name. A plugin that connects the recorder to a service can show it there under the name you know.

## [0.8.4] — 2026-12-25

A channel added from **Discovered** goes to a conventional system your radios can record it in, and channels can be moved
between systems. Tones that swell or fade are no longer missed, and a DMR system shared with the directory brings its
channel numbers. There is nothing to change in your settings. **For plugin makers:** rebuild on SDK 0.26.1, so a plugin
stopped in the middle of an upload keeps its queue.

### Added

- **A DMR system shared with the directory takes its colour code and channel numbers with it**, and an NXDN one its channel
  numbers: whoever adds it can follow its calls from the first one, without waiting for the numbers to be learned. A site
  you have already gets those it lacks when you **Update** it from the directory.
- **Plugins can have a digital call's vocoder frames** with its audio, as a file in step with the WAV (`"frames"` in a
  plugin's `audio_formats`; SDK 0.26.0). Nothing is kept or written unless a plugin asks, nor for a system it's off
  for. One a crash or power cut left behind is deleted at the next start.
- **Discovered: choose where a channel goes** (Setup → Systems). **Add to**, above the channels, takes a **New system** or
  an existing one; left on **Automatic**, each channel goes to the nearest conventional system it can be recorded in
  with your radios, or to a new one. Each row's **Add** says which. Before, every channel went to the first
  system, until its channels were too far apart for the radio and recording couldn't start (#490). A new system your
  radios can't take beside what's on has its **Record** off.
- **Move channels between conventional systems** (Setup → Systems): **Move…** in a row's **Edit**, or **Move channels…** under the
  table, which ticks those too far apart for your radios. They keep their names, codes and other settings, and every row
  on a frequency goes together.

### Changed

- **Start says which conventional system's channels are out of reach**, and what helps: moving some to another system, or
  turning off **Record** for another.
- **Discovered scrolls in its own box** (Setup → Systems). A list of hundreds of signals no longer makes the page that
  long, its headings stay in view, and in a narrow window its sideways scroll bar is in reach.
- **Discovered sorts by any column**: click a heading, and again to turn the order round. When a signal was last heard has
  a column of its own, and rows keep their places while the pointer is on them, as the dashboard's **Talkgroups** now do.
- **Discovered exports as CSV**: **Download CSV** saves the signals shown, in the order they're sorted.

### Fixed

- **RadioReference channels that another conventional system has are left there.** An update added them again, and a
  frequency in two systems stops recording from starting.
- **A licensed system imported from the directory is found whatever kind it is.** The scan listened only for the kind its
  license made likely, so a DMR system whose license also lists P25 was never detected. It now listens for every kind, up
  to a minute on each frequency, and less once a control channel is heard.
- **Looking for a system with an analog license** (SmartNet, EDACS, LTR) no longer breaks the Setup page.
- **A scan that finds a DMR, NXDN, EDACS or TETRA control channel says so**, and where to set it up, instead of that there is no
  P25 or SmartNet one. Looking for a system, it no longer goes on to listen to another system's control channel instead.
- **A DMR or NXDN system added from the directory watches all of its frequencies**, not only its control channels. One
  added before: move its **Voice channels** to **Watched frequencies** on its card, or remove and import it again.
- **Talkgroups pasted from RadioReference** no longer have "Copy" at the end of their category: it came from the button
  beside each heading on RadioReference's page (#484).
- **Plugin SDK 0.26.1: a plugin stopped in the middle of a slow upload keeps its queue.** `CallQueue::shutdown` waited for
  the upload however long it took, so a plugin could be ended before it saved the calls still waiting, and lose them all. It now
  saves them in time, the one being uploaded too. And a service answering with a huge `Retry-After` no longer
  stops a plugin's uploads. Plugins get both once rebuilt on it.
- **A tone that swells or fades is no longer missed.** One whose level moved by more than **Tone steadiness** anywhere in it
  was dropped whole, so a 3 s alert that started quietly wasn't detected, and a page whose first tone did was
  read as its second tone alone. It now counts, at its full length, if it holds level for 0.3 s (#491).
- **A Long tone signal also matches a tone heard a little short**: a beep of 0.85 s or more. A 1 s alert that lost
  a frame is heard at 0.98 s and listed as a beep, so it took a second signal to catch both (#491).

## [0.8.3] — 2026-12-24

What a scan or the recorder discovers can be set up as a system from the list, a site at a time. The Mac app has a menu
bar icon, and its download shows how to install it. P25 Phase 1 no longer counts the end of a transmission as lost
voice, so **Lost** reads lower on a good signal and saved calls can be a little shorter. A share with the directory that
failed says when it's tried again. **If you use Trunk City 2000 or Trunk-tris:**
update them (to 0.5.2 and 0.4.2, in **Interfaces**), or live audio with one system on the screen doesn't change to it: it
is now asked for by the system's id. Trunk Classic, Trunk Rain, TrunkAmp and the live console need the same from their
authors, who have the fix; until then, choosing one system there (or holding a talkgroup, or a card's live audio)
doesn't work, and all systems at once does. **For app makers:** what to change is under **Live audio** below and in
`docs/developer/updating.md`.

### Added

- **Set up a system from what was discovered.** Trunked systems a scan or the recorder found are listed first, a site a
  row with its control channels, each with **Set up**: it adds the system and opens its card. SmartNet and EDACS systems
  can be set up from the list too; the card says what's left to fill in, and Record is off until
  then. **Add a system** has **Discovered**, with how
  many are new. A scan now reads a SmartNet system's ID and an NXDN site's system and site codes, so one of a system you
  have is added to it.
- **The Mac app has a menu bar icon.** It shows whether the app is recording and when something is wrong; its menu
  has the calls on the air, Open, Start / Stop Recording and Quit. Setup → Recording → **Mac app** puts it in the Dock
  instead, in both or in neither (`server.macIcon`). With more than one recorder open as the app, each icon has its
  recorder's name under it (**Name**, Setup → Access; its initials if it's long), or its port.
- **A share with the directory that failed says when it's tried again**, and has **Try now** (Setup → the system).
  Interfaces have both: `share.retryS` and `shareNow`.

### Changed

- **Find my system** is now **Scan for systems**, and **Found on the air** is **Discovered**.
- **Switching a system's Share off and on tries a failed share again at once.** It used to clear the error, forget
  what was heard since the last share and start the wait of a few minutes over, so it looked shared before it was.
- **A service that doesn't answer in time is said so**: `No answer from … in time.`, not `Couldn't reach … (timeout:
  global).`
- **Live audio is asked for by a system's id, not its short name** (breaking, for apps and interfaces). A `listen`
  filter's `system` is the system's `id`, the number every other command names a system by, so what an app listens to
  survives a rename. `status.systemIds` gives each system's id by the number its calls and audio carry, beside
  `systemNames`; client.js has `systemId(status, system)`. **What to change:** send the id where you sent the short
  name (`docs/developer/updating.md`). The pages here do.
- **Plugin SDK 0.25.0** (`trunk-recorder-plugin`). It has the `updateFailing` problem recorder 0.8.2 reports
  (`What::UpdateFailing`, `Service`), which a plugin on 0.24.0 reads as `What::Other`, and `filter::range`, the one
  reading of a range like `1000-1099`: the SDK's talkgroup lists, the recorder's delays and its radios named by range
  all read one through it now, where each read its own. The plugin API is still 2, and a plugin built on 0.24.0 runs as
  it did. A plugin that matches every `What` with no `_` arm needs one for the new kind.
- **The macOS download shows what to do.** Opening the DMG shows the app, an arrow to Applications and the first steps
  after that, in place of a plain folder. The README, license and third-party notices are now inside the app
  (`Contents/Resources`).

### Fixed

- Adding another control channel of a P25 site you already have puts it on that site, from the list or a scan. It made a
  second copy of the site.
- A SmartNet System ID is taken only from the message right before the one that marks it. With one lost between them, a
  scan could read another message's number as the System ID.
- The setup guide's first page: the step icons line up when a label takes two lines.
- **P25 Phase 1: the end of a transmission no longer counts as lost voice** (#473). A radio that unkeys partway
  through a voice block leaves the rest of it to be filled, and what sites fill it with isn't voice. The recorder
  counted it as lost, so a frequency's **Lost** had a floor however good the signal, and saved it, as up to 0.18 s of
  repeats or noise. Now, when the end of the transmission is heard right after it, it is left out: of **Lost**,
  `clean_voice_pct`, `errorList` and the choice between sites' copies, and of the saved audio. Saved calls can be up
  to 0.18 s shorter for each transmission; the shortest call and transmission kept still go by the time on the air.
  Voice lost anywhere else, or at an end that wasn't heard, counts as before, and live audio is unchanged.

## [0.8.2] — 2026-12-24

Signals a scan finds stay on a list, and the recorder can find more while it records (**Find while recording**, off
unless you turn it on) or keep scanning until you stop it. A trunked system's talkgroups, sites and control channels
can come from RadioReference with your own premium login, and kept up to date. Neighbouring sites have names, typed
or looked up, and radios can be named by range. Analog calls can have their hiss taken out. Apps on a phone or a
remote link get their messages compressed, and a connection's close says why. **Before updating, if a system you
share in the Directory has private site or talkgroup names:** sharing now sends those too, so switch off **Share site
names** or **Share talkgroup names** under **Share in the Directory** first. A review of the last two weeks' changes
put each rule in one place, the recorder's, which fixed what the pages got wrong on their own: a plugin's second copy
said to need setup, a delay shown shorter than the one applied, your own channels listed as found. A plugin's failure
on a held call is now kept through a restart. **For app makers:** the `quit` message is gone; the recorder quitting is
the close code `4000`. The rest is in `docs/developer/updating.md`.

### Added

- **Found on the air: the signals a scan finds stay on a list** (#461). They used to go when the scan was closed. Now
  Setup → Systems keeps every one, between scans and restarts: what it is, how often and when it was last heard, and the
  codes it carried. **Add** sets one up, **Ignore** dismisses it for good, and the Systems tab counts what's new.
- **Find signals while recording** (#461). Turn on **Find while recording** (Setup → Systems, on Found on the air) and
  the recorder also watches the rest of what its radios receive. A transmission on a frequency you haven't set up is
  listened to for a few seconds, named (P25, DMR, NXDN, TETRA, SmartNet, EDACS, FM or AM voice) and put on the list to
  add. After that it is counted, and listened to a few more times to collect the codes it carries. Your systems' own
  frequencies, granted voice channels too, and ones you ignored are left alone, and recording comes first: it
  doesn't listen while the computer is busy. **Off** unless you turn it on, and then none of it runs. It starts and
  stops at once, without a restart. Config: `findSignals`; `trunk-pro replay --find` does it with a capture.
- **Keep scanning** (#461). A scan goes over the bands once, and a conventional channel is only on the air when somebody
  talks. **Keep scanning**, beside **Scan** in Find my system, goes round until you stop it, on a spare radio beside the
  recording too. What's new is listened to and put on the found list, what's known is only counted, so a pass gets
  quicker as it learns. On the command line: `trunk-pro survey --repeat`.
- **Scans name FM and AM voice**, with the CTCSS tone or DCS code, and **Add** sets it up as a conventional channel. They
  were listed as not identified.
- **Add a conventional P25 or DMR channel from a scan.** Only trunked systems and NXDN had an Add. Each is added with
  no code, so everyone on it is recorded, and the codes it carries are listed for you to give rows of their own.
- **Talkgroups from RadioReference** (#138). Sign in with your own RadioReference premium login on a system's
  card (**RadioReference**), paste its RadioReference page, and **Take talkgroups**. Any trunked system works
  (P25, SmartNet, DMR, NXDN, EDACS, LTR, TETRA); for P25 and SmartNet, **Find System ID** looks it up by the
  System ID the recorder hears. Updates merge: talkgroups you typed in or loaded keep your names, RadioReference's
  follow its changes, and sites you didn't name get RadioReference's names. **Keep updated** takes them again daily, and
  sooner after a failure.
  A conventional system takes its channels from RadioReference subcategories. The login stays on the recorder and
  is never shown again. Config: a system's `radioReference`, a conventional system's `radioReference`.
  **Add a system → From RadioReference…** adds a trunked system you don't have yet, from its page or its
  System ID: its sites (pick the ones near you), control channels, site identity and LCNs, its kind and its
  talkgroups, linked to RadioReference.
  **See what changes first**: Take talkgroups and Update now list each talkgroup added, renamed, kept and removed, and
  the sites named, before anything is saved. **Add sites…** on a linked system lists its sites on RadioReference, to
  tick the ones you want. Apps have both: `radioReferencePreview` and `radioReferenceSystem`.
- **The Events page says when a background update keeps failing**: a system's **Keep updated** from RadioReference (an
  expired premium login, say) or its share with the directory, after 3 failures in a row, with the reason. It's a
  suggestion: no light turns, and it goes when the next one works. API: the problem `updateFailing`, for control access.
- **Compressed messages for phones and remote links.** An app or interface that connects to `/api/ws?deflate=1` is
  sent long messages compressed, which on a busy recorder is most of what it receives: in one test, 79% less text and
  66% less overall with live audio playing. The built-in interface and client.js ask for it when the recorder is on
  another computer. Nothing changes for clients that don't ask.
- **A connection's close says why.** The recorder closes `/api/ws` with a code: `4000` quit, `4001` behind, `4002`
  access changed or expired, `4003` refused, `4004` interface no longer served. That replaces the `quit` message, which
  is gone: a client knows the recorder quit from the close itself. client.js's `TrunkClient` has a `closed` event with
  the reason. client.js's `Connection` is the one connection the interface and `TrunkClient` both use: reconnecting,
  messages in order, the close after the last of them, and live audio asked for as Opus once the recorder and the
  browser can (`"codec": "pcm"` keeps a `listen` PCM); a client of your own can use it too. Trunk Monitor reads the
  close code.
- **Neighbouring sites have names.** Name a site your system announces but doesn't record, on the Decode page
  (**Name**) or in Setup under the system's **Neighbour names**, where you can also add one by its site number, change
  and remove them. Names show on the Decode page, the RF page's markers and in the survey, and a neighbour you **Add**
  takes its name along. They stay on your recorder. Config: a system's `siteNames`.
- **Every site name says where it came from**: typed, the directory, RadioReference, a file or a Trunk Recorder config, as
  talkgroups' names do. A source renames only the sites it named, so a name you typed stays. Config: a site's
  `nameOrigin`, a `siteNames` row's `origin`.
- **Noise reduction for analog calls** (#460). Recording → **Analog noise reduction, dB** (off to begin with) takes
  steady hiss out of analog calls' `.m4a` files, trunked (SmartNet, EDACS, LTR) and conventional, those plugins
  upload too. A system can have its own, and a conventional channel too (its **Edit** → **Denoise**; 0 is off on it).
  The `.wav` and live audio stay as received. It's done as the `.m4a` is made, so decoding never waits for it.
  Config: `recording.denoiseDb`, a system's `recording.denoiseDb`, a channel's `denoiseDb`; CSV: `Denoise dB`.
  `trunk-pro tool denoise` does it to a saved WAV.
- **Look up names** (P25) asks the directory at trunkrecorder.pro what your system's neighbours are called and which
  town or county their towers are in ("near Huntington, WV"). It is asked only when you press it, by WACN and System
  ID alone, and never replaces a name you gave. Many sites aren't known there yet.
- **Name radios by range** (#370). Where a system's radio IDs come in blocks, name them all at once: **Radios by range**
  on a system's card, under Unit names, takes a range (`47000-47999`) or a pattern (`55*`, `?` one digit, `*` any), and
  the name can use what the `?`/`*` matched (`55*` named `Cruiser $1` names 55123 "Cruiser 123"). They're lines of the
  unit names file, so a CSV can have them too.

### Changed

- **A conventional NXDN channel added from a scan has no RAN**, so it records every radio on the frequency, not only
  those with the RAN the scan heard. Set the row's code to go back to one.
- **Shared systems share their talkgroup names** (#138). A system you share with the directory now sends its name and
  its talkgroups list too: alpha tags, descriptions, tags, groups, modes and priorities, each row saying where it came
  from (typed, a file or Trunk Recorder config, RadioReference). Rows added from the directory aren't counted again.
  It's on for systems already shared; switch **Share talkgroup names** off under **Share in the Directory** to leave
  them out. Config: a system's `shareTalkgroups`.
- **A radio's own name wins** over ranges and patterns, wherever its line is in the unit names file (it was the first
  line that matched). A regular expression's name is now the whole name with its groups filled in: `/^47/,Console`
  names 47153 "Console", not "Console153".
- **Sharing a system now shares the names you gave its sites.** This includes systems you already share: from this
  version, each site's name goes to the public directory with what the recorder hears, so others see it on their
  neighbours. To leave names out, switch off **Share site names** under **Share in the Directory** (config:
  `"shareSiteNames": false`). Do it before updating, by editing the config, if a site's name is private. Names the recorder
  made (`dcfd-1-3`) aren't sent, nor are talkgroup names or the names you give neighbours.
- **A source on the network that keeps failing is tried less often**: an internet stream, rtl_tcp, SpyServer or
  SoapyRemote waits 2 s, then 4, 8, 16 and every 30 s, and from 2 s again once it has run for a minute. It was every
  2–3 s for as long as it failed. A radio on this computer still waits its 2–3 s. The log says when the next try is
  (`; trying again in 8 s`), and the RF page shows how long a source has been down and when it's tried again
  (`downS`, `retryS` in its status). A Stop or a Release no longer waits for the wait.
- **Decoded % has one set of colours**: amber under 90 %, red under 70 %, where the recorder reports lost control
  messages as a problem. The setup guide used 80 and 50, and Find my system 50.
- **An M4A bitrate out of range is limited to it** (8–320), as other settings are. It went back to what it was.
- The old `#/plugins/manage` address opens the Plugins page. Plugins are installed in Setup → Plugins → **Install**.
- **The log says when a source is back.** A radio or an internet stream that failed and sends samples again logs
  `connected again after 48 s`. Only its errors were logged. Its problem on the dashboard, and the one plugins are
  told of, lasts until then; it went a minute after an error, back or not.

- **The v… available badge says how to update.** It opens a panel with the version you run, the new one's release notes
  and, in Docker, the command that updates it, to copy (it was a link to GitHub). Thanks to DarthXoc for the idea
  (#363). A recorder that starts without a connection now looks for a new release again within the hour, not the
  next day.

### Fixed

- **Needs setup is judged copy by copy.** A plugin whose second copy was off and not filled in was said to need setup,
  though the copy that was on ran. Setup, the to-do list and the Plugins page now say what the recorder does: which
  copy, and which of its systems.
- **The Delays table says what a talkgroup really waits.** With a delay on a range and another on a talkgroup inside it
  (`1000-1099` for 30 min, `1001` for 5), it showed 5 minutes for 1001 while the recorder held it 30. It now asks the
  recorder's own rule, for ranges, wildcards and All but lists too.
- **A plugin's copy has its own light on the Plugins page.** One failing its calls was green under a card that wasn't.
- **Editing a plugin's settings waits for Apply when the change restarts it.** A plugin that takes settings as it runs
  still restarts when a system has settings of its own for it, and did for every field typed.
- **Share decrypted calls and delays are offered for a plugin that takes only live voice.**
- **A plugin built for no known API version says its author has to update it**, not that the recorder is too old.
- **A plugin copy imported from Trunk Recorder, or added, never gets a name another has.**
- **A scan no longer lists your own channels as found.** Voice channels your systems use and conventional channels you
  set up were put on Found on the air by an ordinary scan, though finding while recording and Keep scanning leave them
  out. A DMR or NXDN channel in a site's channel table is shown as set up, not as new.
- **An air-band signal shows the codes it carried, and is added on its exact channel.** Its frequency had a fraction of a
  hertz, which matched nothing.
- **The setup guide adds a 7.5 kHz channel where it is**: 155.7525 MHz was added as 155.7500.
- **Add on a P25 control channel takes the site's other control channels** though the scan didn't hear all of one's
  address.
- **Signal-to-noise in a scan is without the noise everywhere.** A frequency looked for that has nothing on it reads
  0 dB, not 1 to 3.
- **Keep when a plugin fails holds through a restart.** A call one plugin failed on, still held back from another by a
  delay, was forgotten as failed when the recorder restarted, and its files were deleted once the other plugin had it.
- **A held call isn't sent twice.** One given to its plugin whose file in `plugin-hold/` couldn't be deleted was given
  again after a restart.
- **Updating a system you have from a RadioReference sites file (or its Add sites…) no longer makes voice channels
  control channels.** Where RadioReference marks no control channel on a site you already have, its frequencies are
  added as voice channels. A new site still tries every one.
- **`trunk-pro survey --freqs` takes Hz too**, as `--ranges` does, and refuses what isn't a frequency instead of
  leaving it out.
- **Signal-to-noise on radios sampling under 1.92 MS/s** reads right on the RF and Decode pages and in the history:
  the noise was measured in slices so narrow that a channel's own signal could count as noise, so it read low.
- **The Radio system page no longer blanks every 15–20 seconds at 7 days** (#449). On a busy system, or a slower
  computer or tablet, the page redrew for every message the recorder sent and fell behind. The browser then took the
  connection for stale and reconnected, which emptied Events and Tones, and ▶ on a tone didn't play until you left the
  page. Pages now redraw at most once a frame. The hour strips are drawn as one picture each, not 168 boxes a row. The
  Events page lists the latest 300 (Find narrows them, the CSV still has every one). Every page does less work.
- **An internet stream slow to answer is waited for**, up to 10 s. A server had one second to answer, and one that took
  longer failed with `couldn't connect: timeout: per read`.
- An MP3 stream its server closed is now logged as an error and connected to again after a wait. It was connected to
  again at once, over and over if the server kept closing it, and nothing was said.
- **The startup check of the recordings folder writes where calls go** (#447). With a file name format that starts
  with folders of its own (`p25/{short_name}/…`), the check writes in `p25/`, not in the recordings folder itself. A
  folder locked against writes, with network shares mounted in it, no longer logs "Can't write" at every start. On
  Linux, "Operation not permitted" (a folder made immutable, a share's mapping, an ACL) is now reported as that,
  not as a question of who owns the folder. And when drives or shares are mounted in a folder, the suggested fix
  no longer says `chown -R`, which would change every file on them.
- Importing a system from the directory with two sites of one name, or a site named as another system of yours,
  gives each a name of its own; Start refused the config.
- **Radio names in apps and interfaces are the recorder's** where a unit names line has spaces around it, a range past
  the largest ID, or a regular expression the recorder can't use. client.js read those its own way.
- A regular expression between slashes in the unit names with a space around it is read. A `$` in a name that isn't
  a group's number (`$1`) stays as typed, and so does everything in a range's name.
- A plugin delay too long to be one, written in the config by hand, no longer crashes the recorder.
- **A plugin's old troubles go when they're over.** A service it had said was down, or a push destination you removed,
  stayed on its card, in the list of connections and as a problem after the plugin restarted, until it reported again,
  and after recording stopped. And "calls failing" or "calls unreported" in the last hour now clears after an hour,
  even if no other call comes.

## [0.8.1] — 2026-12-19

Setup is reorganized. Plugins and interfaces are installed and set up there, its tabs are in three groups with one
Systems tab for trunked and conventional systems, and a search box finds any setting. A plugin's settings read as
a hierarchy (servers, then systems, then what a system overrides), and plugin delays are one table. Files that
aren't kept are no longer left behind when the recorder is closed while a plugin still has calls. OpenMHz 0.4.0
is in the store: it can send system details, health reports and transcripts to a server of your own.

### Changed

- **Plugins and interfaces are installed and set up in Setup.** The **Plugins** page is their health alone, with no
  tabs. Setup's **Plugins** tab has two halves: **Settings** (each installed plugin, with Update, Reinstall, its log and
  Uninstall on its card) and **Install** (the store, **Add from a file…**). The **Interfaces** page is the installed
  interfaces as tiles (what each is, its screenshots, **Open**); a new **Interfaces** tab in Setup has **Settings**
  (the ports first, then each interface's switch, access, update and uninstall, then **Pages served elsewhere**) and
  **Install** (the store, **Add a folder…**). The old `#/plugins/manage` address opens Setup's Install half.
- **A plugin's settings read as a hierarchy.** A plugin's card is its **Settings** and its **Systems**, as the rest of
  Setup's cards are groups. Each server of an uploader (a copy) is a panel of its own that folds, with a chevron, its
  state and its switch in its head, and **Add a server** under them. Each system under a copy is a row with the
  system's colour that folds to what it sets; what a system changes of the copy's settings is its own part,
  **System overrides**, folded until something is changed there (it was "Changed here · as every system"). Every
  plugin's settings are laid out this way, in two columns.
- **Plugin delays are set in one place**: **Delays**, under the plugins in Setup → Plugins. One table: each rule says
  which system (or every system), which talkgroups, which plugin and how long, and **In effect** under it says what
  the rules come to on each system. A system's card says what its delays are and links there; a plugin's card no
  longer has a delay of its own. The config is unchanged (`pluginDelays`, and each system's).
- **FCC licenses** fold to a line for each call sign (its licensee, how many frequencies are its) where the table
  would be, rather than a cramped paragraph beside it; the table's columns fit a licensee's name.

- **Setup's tabs are in three groups**: **Capture** (Systems, Radios), **Recordings** (Recording, Data) and
  **Connections** (Access, Plugins, Interfaces). At phone width they wrap a group at a time, rather than scroll
  sideways.
- **One Systems tab.** Conventional systems are on it with the trunked ones, one card each, marked **Trunked** or
  **Conventional**; the Conventional tab is gone. **Add a system** asks which: **Trunked**, **Conventional** or
  **Import…**.
- **Find a setting**: a search box on Setup. Type a setting's name ("pre-roll", "squelch", "api key dcfd") and pick
  one: its tab and its card open, and it's shown, ready to type in. What it finds is read from the pages themselves,
  a plugin's settings too.
- **Call path** on each system's card (where **Plugins** was): the radios its frequencies are on → what's kept of a
  recording → each copy of a plugin it goes to, with how long it's held back first. Each step is the way to where
  it's set; one that needs something is marked.
- **Where a value is from.** A setting left to another's says so beside its label: **from Recording** on a system's
  call rule (the way there), **from OpenMHz · Home** on a system's setting for a plugin. One set there has a dot, with
  what it replaces; so has a plugin's setting changed from its default.
- **A system's call rules** are **Call rules** on its card (they were "Recording"), in the same folds as a plugin's
  **System overrides**: **Recording** and **Archive**, each saying "as Recording" or how many it changes, with
  **Reset**.
- **Sliders** for numbers with a range, each with its box to type in: a dongle's, USRP's and bladeRF's **Gain**,
  **Squelch** and its open delay and hang, **Pre-roll**, the call rules' times and levels, a delay rule's **Delay**,
  and any number a plugin gives a `minimum` and a `maximum`.
- **Units are inside the box**, after the number ("s", "dB", "min"), not in the label: **Pre-roll**, not
  "Pre-roll, s". A plugin's setting titled with a unit gets the same.
- **A plugin's setting can depend on another**: `"x-enabled-when": {"server": {"not": {"pattern": "…"}}}` on a field
  shows it switched off and greyed while the condition isn't met (OpenMHz's own-server options, for OpenMHz.com).
  `x-when`'s conditions take a `pattern` and a `not` too.
- **Plugin settings few change fold under More** (a field marked `"x-advanced": true`), open once one is set. A
  description longer than a line is cut at its first pause, the whole of it behind the label's ⓘ.
- **How what's set stands**, beside the search: **Saved** (**Saved · live** while recording), and what a saved
  change still waits for: **N not applied**, **Restart to apply**, **Next app start**.
- **Needs setup** is the one phrase for it (it was also "Not set up", "Needs setting up").
- **The button that adds to a list is under the list, at the right**: **Add a site** (it was under the group's name,
  at the left), **Add a server**, **Add a delay**, a plugin's own lists.
- A delay rule is a card of its own at phone width; the delays table is as tall as its rules.

### Fixed

- **Menus in Safari** were short, with their text against the edge: Safari ignores a menu's padding unless the page
  draws it. Every menu is drawn by the interface now, the same in each browser.
- A licensee's box in the FCC licenses table had the browser's own border.
- Setup → Data's **Export** buttons were in the browser's link blue.
- A plugin that needs nothing of a system (Transcribe) no longer marks each of its systems **Not set up** until
  something is set there: a system needs only the settings the plugin marks as required.
- **Files that aren't kept are no longer left behind when the recorder is closed** (#432). With **Keep .wav** off,
  a call's WAV waits in the recordings folder until its plugins are done with it (in the RAM spool, where there
  is one; Windows has none). Closing or updating the recorder while a plugin still had calls forgot them, so
  their WAVs stayed for good. Now the calls still waiting are written down when recording stops and picked up at
  the next start: a plugin that kept its queue reports on them and they're settled as usual, and one that
  doesn't has an hour of recording before they count as failed. A file that can't be deleted (open in another
  program on Windows) is now said in the log.

## [0.8.0] — 2026-12-18

Plugins are set up in one place, as copies. A second Rdio Scanner, OpenMHz or MQTT server is a second copy of the
plugin, with its own name, server, key and systems, and every plugin setting is on Setup → Plugins. **Your config is
upgraded the first time this version reads it, and the old file is kept as `config.json.before-0.8.0`. Then update
Rdio Scanner (0.2.0), OpenMHz (0.3.0), Broadcastify (0.4.0), Transcribe (0.2.0) and MQTT (0.3.0) from the Plugins
page:** the older ones don't know where their settings moved, and Rdio Scanner finds no API key. These plugins
need this version (plugin API 2), and an older recorder won't install them. Live audio can come as Opus, about a
tenth of the bytes, and a page can listen to several talkgroups at once. A plugin that never reports on a call now
shows it, and lost samples cost almost nothing to fill.

- **Removed systems with nothing left are no longer listed** (#438). In **Setup → Data → Export and delete**, a system
  gone from the config stayed in the **Systems** list after its data was deleted unless every kind had been ticked,
  **Dashboard history** included. Now it's forgotten as soon as nothing of it is kept, whichever kinds went, and at
  each start and **Compact DB**, so old copies left by a config with no system `id`s clear on their own. Dashboard
  history is kept by short name, so a removed copy named like a system in the config has none of its own: it shows
  0 series, and deleting or exporting its history no longer touches the live system's charts.
- **Plugins are set up in one place, as copies: a second Rdio Scanner (or OpenMHz, or MQTT broker) is
  a second copy, with its own server, key and systems** (#434). A second server used to be set system
  by system: **Add plugin** on each system's card, the server again in its shared settings, and Rdio
  Scanner's API key typed into every system. Now Setup → **Plugins** holds everything: each copy of a
  plugin has its name, on/off switch, settings and **Systems** chips, and under it a section for each
  system it's on for, with what the plugin asks of that system (Rdio Scanner: just its System ID). A
  section missing something opens by itself. **Add copy** adds another. A system's card lists the
  plugins on for it, each a link to its section; its **Signals** and **Plugin delays** stay where
  they were.
  - **Each server is its own copy.** No plugin lets a system change its server any more: the new
    Rdio Scanner 0.2.0, OpenMHz 0.3.0, Broadcastify 0.4.0 and Transcribe 0.2.0 drop it (Transcribe
    also its provider and key), and **Rdio Scanner's API key is the copy's**, set once. MQTT 0.3.0
    drops **Disable system reports**: the copy's **Systems** chips do it.
  - **Update those plugins with this release**: an older Rdio Scanner finds no API key in an upgraded
    config and uploads nothing.
  - A copy's number is its own for good: removing one no longer renumbers the others (their data
    folders and delay rules stayed with the place, not the copy). Each copy is restarted alone when
    its settings change. Plugins are told which copy they are (SDK `hello.copy`).
  - **Each copy has its own figures and problems.** With several copies, each folds to its name, state,
    server and queue (open while it needs something), and the Plugins page lists each copy's sent,
    failed and waiting. `pluginRuntime`'s `copies[]` carry each copy's counts, `lastFailure` and
    `metrics`, and each log line its `copy`. A plugin's problems are each copy's, `about.id` its label
    (`id`, or `id#N` for copy N, as `pluginAction` names it), so one server down doesn't hide another's.
- **The config has a version, `configVersion`.** A config saved by a newer recorder is refused,
  saying so (*saved by a newer Trunk Recorder Pro … Update Trunk Recorder Pro to use it*), rather than
  read wrong: before, an older recorder would have read this release's plugins as all off without a
  word. An older config is **upgraded as it's read, and saved, the old file kept as
  `config.json.before-<version>`**; the log says what changed. For plugins: each plugin's settings
  become its first copy; a second copy in the systems' lists becomes copy 2; a setting every system
  overrode alike becomes the copy's; systems that set another server, or another Rdio Scanner key,
  become a copy of their own for each (named after its server); a site with an Rdio Scanner key of
  its own gets a copy on for that site; MQTT's disabled systems become the copy's switches. See
  [Upgrading from before copies](docs/configuration/plugins.md#upgrading-from-before-copies).
- **Interfaces: an oldest supported API, and a Needs an update mark.** When a breaking change raises the oldest
  interface API a recorder takes, an installed interface written for an older one is marked **Needs an update** (served
  still), and the store won't install that release. `interfaces` has `apiOldest` and each one's `apiFit`. It's `1` for now,
  so nothing is marked yet.
- **Plugin settings: a list can have fixed items that are still edited** (`"x-fixed": true`). A plugin that looks up
  a list from a service (channels, pager groups) and lets the user set each one up had **Add** and **Remove** buttons
  that did nothing lasting, as marking the list `readOnly` made every field in it read-only too. A fixed list is
  counted and scrolls as a read-only one does, with nothing to add or remove, and its items' fields are edited unless
  they're `readOnly` themselves. A plugin that looks the list up again keeps the user's edits in what it saves. See [Settings schemas](docs/developer/plugins/protocol.md#settings-schemas).
- **Live audio as Opus, about a tenth of the bytes, and `listen` of several talkgroups.** A page that asks
  (`listen`'s `codec: "opus"`, when `hello.capabilities` has `audioOpus`) gets each call it hears as Opus; the built-in
  **Listen** and client.js ask on their own over `https:` or `localhost`. `listen` takes `filters`, a list of
  `{ system, talkgroup }` (`[]`: every call), in place of `system` and `talkgroup`.
- **Platform: how long the recorder has been up.** Beside **This computer**, **This recorder** says
  when the app started and how long it has been running (Stop and Start don't reset it). `hello` has
  `startedAt` for it.
- **A Radio system page with many talkgroups no longer stalls.** Each hour cell of a talkgroup's strip made a new time
  formatter, and the page is drawn on every message: with 109 talkgroups a draw took 0.7 s, so the page fell behind and its
  connection reopened. Date and time formatters are now made once, everywhere the dashboard shows a time.
- **`trunk-pro plugin run --settings` reads a system's settings by its short name again**, as the docs have it.
  They were dropped without a word, so a plugin under test ran as if no system was set up. A name that's none of
  the calls' or the config's systems is now said. And a system only the calls name is told to the plugin by the
  same id its calls carry, not 0.
- **A call a plugin never reports on shows on its card as unreported, and on the Health tab.** The recorder
  waits up to an hour (of recording) for each plugin to say what became of a call before it settles the call's
  files as failed, and nothing said so: a plugin that sends no `call.result` for some calls looked healthy while
  each of those calls' files waited the hour, in the RAM spool when it's on (a P25 system at about 12 calls a
  minute: 55–83 MB). Now its card counts **Unreported** calls, apart from what it said (its failures and their
  reasons stay its own), with a bar in its last hour, a log line at most every 30 s, and a Health warning
  ("N calls not reported on: an update may fix it"). A report that comes later isn't counted. The hour is
  checked every few seconds, not only when the next call is recorded, and stops while nothing is recording.
  These catalog plugins skip reports on ordinary calls, so they'll show as unreported until they're updated:
  **Claude (MCP)** 0.2.1 and **Retention** 0.1.2 (every call), **Whisper** 0.1.0 (calls it doesn't
  transcribe). **Zello Streaming** 0.3.2 has the fix.
- **A call the recorder can't give a plugin is settled at once.** A finished call a plugin was too far behind to
  take was still waited on for the hour; it's now failed at once, so **Keep when a plugin fails** keeps its files
  as it did after the hour. It's counted under **Fell behind**, as before.
- **Plugin API 2 (SDK 0.24.0).** A plugin built on SDK 0.24.0 needs this recorder: an older one shows it as
  *Needs a newer Trunk Recorder Pro* in the store and won't start it, and the plugin refuses an older recorder
  itself, rather than run without the server settings that moved to its copies. Plugins built for API 1 still run.
- **Plugin SDK 0.24.0: `hello.copy` (`Setup::copy`) says which copy of a plugin a process is**
  (`number`, `name`, `label`), for a plugin whose copies meet outside the recorder (an MQTT client
  id). A plugin shouldn't let a system override its server any more: another server is another copy.
- **Plugin SDK 0.24.0: `Plugin::call_concluded` returns a `Report`**, so a call can't be left unreported by
  accident: `Report::ok()`, `skipped(reason)`, `declined(reason)` or `failed(reason)` is sent for the plugin, and
  `Report::Later` says it reports itself (`CallQueue::push` returns it). A plugin built on 0.23.0 keeps running;
  [Updating a plugin or an app](docs/developer/updating.md) says what to change when it's rebuilt.
- **x86-64 builds keep branches off 32-byte boundaries** (`.cargo/config.toml`:
  `-x86-branches-within-32B-boundaries`). Since the JCC-erratum microcode, Intel's Skylake-family CPUs (to
  Comet Lake) run a branch across one slowly, so where a build happened to put the DSP loops cost a few
  percent of a decoding thread: on an i7-9700K with a bladeRF at 61.44 MS/s, 87.4 % busy became 84.6 %, and a
  build that only moved code (90.8 %) the same 84.8 %. `RUSTFLAGS` in the environment replaces the config's
  flags, so a build that sets it adds it itself, as the Windows release now does.
- **The Linux menu entry passes `desktop-file-validate`**: its categories are `AudioVideo;Audio;HamRadio;`.
  `Audio` needs `AudioVideo` beside it (Gentoo's QA check reported it, and it's to be fatal), and `Network`
  made it show in two menus. CI now validates it.
- **Lost samples cost almost nothing to fill, and aren't held against the air.** When a radio's samples are
  lost (its driver overflowed, or its decoding fell behind and the queue to it was full), the gap is filled
  so time keeps moving, and that fill ran through the channelizer and every receiver as real samples do: a
  decoding thread near its limit lost more for each loss it filled (a bladeRF at 52 MS/s on an i7-9700K:
  0.6 s, then 14 s, then 36 s lost a minute). Now a whole block of gap is skipped: no FFT (its noise's
  spectrum is worked out once, `Channelizer::feed_gap`), no channel, no receiver; each receiver is told the
  samples went by (`VoiceDecoder::skipped`), so what it decodes after is timed where it was on the air.
  30 s of gap at 2.4 MS/s takes 0.01 s (0.38 s as samples); at 61.44 MS/s with 165 conventional channels, 10 s
  of gap adds about 0.01 s. A bladeRF at 61.44 MS/s pushed just past its limit no longer falls further behind
  every minute: its blocks waited a steady 6–7 s instead of an ever longer 18–140 s, and it decoded about 26 s
  of each minute instead of about 2 s. And a gap is no longer judged as air: a trunked site doesn't hunt away
  from a control channel that was decoding when samples were lost for over 5 s, doesn't show as lost, and the
  gap doesn't lower its decode rate (no control channel warning for what the computer dropped); the
  spectrum, noise floor and the history's levels hold what the air last gave through a gap instead of
  dropping to the gap's −80 dBFS noise, and a conventional channel's power isn't dragged down by it.
  `tool perf gap` and the CPU gate's `gap-wide` and `wide-samples` stages measure it.

## [0.7.2] — 2026-12-13

An interface release. Headings and figures read in order of importance; Talkgroups recorded has a picker that
finds talkgroups by name or number in a long file and shows what a range or pattern takes; Setup → Radios shows
the voice channels each system was heard on, so a sample rate can be chosen for them; an IQ capture says what
it takes on disk; and a few controls that read as errors or hid themselves are clearer. Nothing in decoding or
the config changes.

- **Type.** Dashboard headings step down in size like Setup's (page, section, card), in sentence case; nothing
  is under 11 px; a figure's label is 12 px; a count beside a heading is a badge ("Active calls 4"), the same
  everywhere. The scale is in `docs/developer/ui-style.md`.
- **Suggested settings say the sample rate before and after** ("Total sample rate 12.8 → 9.344 MSPS"), where
  "Sample rate −3.456 MSPS" read as an error.
- **Setup → Radios shows the voice channels a system was heard on** on each source's band (the last 7 days'
  calls, brighter for the busier ones), with how many of them the band holds, so a rate can be chosen for a
  P25 or SmartNet system whose voice channels aren't in the config. A radio that runs at any rate (a USRP)
  has a menu of the usual ones and **Other…**.
- **Talkgroups recorded (and a plugin's or delay's talkgroups): a picker made for a long talkgroup file.** A
  search box finds talkgroups by number or any of their names in a scrolling list under it, where a click
  ticks one; a range or pattern typed there lists what it takes before it's added, and a name search can add
  all it finds. **Only these** with nothing listed says what to do instead of showing an error, exceptions
  are offered rather than always shown, and the group's explainer is rewritten. The SDK's mode labels and
  message say "Only these" and "All but these", as the picker does.
- **Unit names:** which name a radio is shown by is a field of its own, **Show a radio as** ("Your name, else
  its on-air alias"…), beside the file's.
- **IQ capture says what a capture takes on disk**, per second and for the length chosen, from the radios as
  they're set (`iqCaptures` gains `perSecond`), instead of "small" and "large".
- **Control channel log** is always shown, with **▶ Play** / **■ Stop**, instead of a heading that had to be
  known to unfold.
- The RF page's "The band" card is **Coverage**; a system's Decode page no longer draws its figures as a link
  to the page it's on; **Share in the Directory**.

## [0.7.1] — 2026-12-13

Fixes for 0.7.0. HackRF radios open again and a hex serial names its radio however it's written; a recording
started again no longer reuses earlier call numbers (a tone's ▶ played the wrong call); a plugin delay written
the pre-0.7.0 way is refused with what to write instead of quietly delaying the talkgroups it excepted; and a
signal pattern this version doesn't know keeps its name, and Setup opens it instead of crashing.

- **A plugin delay written as before v0.7.0 is refused, saying to re-enter it** (#413). A rule with only
  `exceptTalkgroups` loaded, the key kept as unknown and `talkgroups` read as every talkgroup, so "all but
  1001" delayed 1001 too; `talkgroups` as a list was refused with serde's words. Both are now refused with what
  to write. A key that's gone or changes shape goes in one table (`retired::RETIRED`), and a test fails when a
  config key leaves the schema or changes shape without an entry there (`trunk-app/src/config_keys.txt` keeps
  every key read since v0.6.6).
- **A signal of a pattern this version doesn't know keeps its name, and Setup opens it** (#413). Such a pattern
  read as `other` and was saved back as `"other"`, losing its name; opening it in Setup crashed the page. It's
  now kept as written (`config::Kept`, for any such field), Setup says it isn't one this version knows, and
  protocol.ts's `TonePatternKind` has `"other"`. Tests try a newer name in every set-valued config field
  (refused naming it, or saved as written), and check that every SDK name protocol.ts lists includes the one an
  unknown name reads as.

- **A recording started again doesn't number its calls from 1 again (#406).** Stopping and starting recording
  (or a change in Setup that restarts it), without quitting the app, began a new run whose calls were numbered
  from 1, while what outlives a run kept calls by their numbers. A tone heard on a call that wasn't kept stayed
  in the radio registry waiting for that call to be saved, so the new run's call with the same number took it:
  the tone's ▶ played an unrelated call, and that call's path went to the store as the tone's. The app now
  keeps one sequence for as long as it runs (`Shared::calls`) and every run numbers its calls from it, which
  also keeps plugins and the dashboard, which see call numbers too, from taking one run's call for another's. A
  replay or the browser build still numbers from 1. Tests start two runs on one platform: the second numbers
  its calls on, and a tone from the first is filed with no call of the second's. Thanks @jlutz33 for the
  report.
- **A HackRF opens again, and a hex serial names its radio however it's written (#419).** v0.7.0's one way of
  opening a radio a source takes (#416) opened a HackRF with the whole string its driver lists it by
  (`hackrf:serial=…`), which the driver's open refuses before looking: no HackRF source opened, by serial or on
  First available. It now opens with the part the driver takes (`serial=…`, or nothing for one with no serial),
  and a test opens a listed one's. And an Airspy's, HydraSDR's, bladeRF's or HackRF's serial was compared as text,
  so one written as `airspy_info` prints it (`0x735863DC2F650AE3`) or without its leading zeros matched nothing,
  where 0.6.6 read it as a number. A hex serial is compared as one again, in one rule (`SourceInfo::id_form`),
  and Setup's match of a source to the radio it names says the same (`idForm`; the source table now says which
  kinds may be named by the start of a serial, `idPrefix`, in place of Setup's own bladeRF check); the radio
  layer's stores of what a radio said, which it's taken by and who has it open go by it too. So neither comes
  back: the ways each kind's own tool prints a serial (`airspy_info`, `hydrasdr_info`, `hackrf_info`,
  `bladeRF-cli`, `rtl_test`) and the way its driver lists it are one table of cases (`RADIO_NAMING`), run by the
  recorder and, written out as `radioNaming.gen.ts`, by Setup's own matching; Airspy and HydraSDR write a serial
  one way for listing and opening (`serial_id`), and a test holds what each lists to the number it opens, as
  HackRF's does to the spec its open takes. Thanks @jlutz33 for the report and the tests that pinned both down.
## [0.7.0] — 2026-12-12

A release that tidies what the recorder says, and names everything by id. **It changes the wire:** an interface
or an app built for 0.6 needs updating, and [Updating a plugin or an app](docs/developer/updating.md) lists
every change with what to do. Troubles reach the event feed as a problem's start and end; a call's copies, an
alert and Stop / Start name systems, sites and radios by id; the radios found are one list, and "in use by another
program" is said only after opening one found so. Plugins are built on SDK 0.23.0; one built on an earlier SDK keeps
running, with the gaps that page lists. **A plugin delay's talkgroups are now picked as a system's are: a config with the old lists doesn't
load, so re-enter those delays.** Also: config numbers held to one set of ranges, multi-site and P25 fixes, a
moved Phase 2 call stays one call, Harris Phase 1 aliases, bladeRF formats, network-radio link delay, and QR
pairing for phone apps.

- **Setup → Data says which storage settings wait for Trunk Recorder Pro's next start.** The store and the
  dashboard's history read most of their settings once, when the app starts: switching **Writes** to Low-write
  saved the config and the page showed the Low-write figures at once, but nothing changed until the app was
  started again, and nothing said so (the same for the store's backend and URL, both call indexes, **Write
  every**, **Call history** and **Dashboard history** days). The recorder now keeps the settings its store opened
  with and says which saved ones differ (one rule, `StorageSettings::waits_for_app_start`); the Data tab marks
  each **Next app start**, and Low-write's figures are headed "From: Next app start" until then. The registry's
  limits apply at once, as before, and **Activity by site** at the next recording Start. Stopping and starting
  recording doesn't take the others; quitting and starting the app does. **What changes:** the `state` message
  has `appRestart`, the keys under `storage` waiting for the app's next start (left out when none);
  `GET /api/v1/storage`'s `retentionDays` and `commitSeconds` are the ones the store opened with.
- **A talkgroup's or a radio's calls are paged one way.** The Radio page's Calls card and Listen's search by
  radio each kept their own cursor, "older" and store error over the same `callsQuery`; both now page through
  one helper (`web/src/callPages.ts`), each keeping its own rows. Nothing a user sees changes.
- **A radio is "in use by another program" only when opening it found so, said with how long ago; one list of
  radios for every kind.** An RTL-SDR dongle was marked busy while listing, by claiming its USB interface, which
  could say a free dongle was busy and a taken one free; other kinds said nothing, or each in its own way. Now a
  radio is noted as taken only when an open failed because something else has it (RTL-SDR, Airspy, HydraSDR,
  HackRF and a SpyServer that another client has; a bladeRF libbladeRF can't open just after listing it), with when
  that was. Trying it again, opening it, or its being unplugged clears it, and Setup, the setup guide and Find my
  system say it as *in use by another program, as of 5 m ago* without greying it out or refusing it: the program
  may have let go since. A radio a source of this recorder's has open says *open in Source 2*, and isn't offered
  as a spare. USRP, SoapySDR and `rtl_tcp` can't tell "in use" from another failure, so they never say it. Behind
  it, every driver builds one record for a radio found (`FoundRadio`) where there were seven hand-built shapes, and
  the `devices` message and command are folded into `radios`. Not tried on hardware: the radios here are in use.
  **What changes:** the `devices` message and command are gone; `radios` carries `radios` (one list, every kind,
  `kind`/`by`/`id`/`label`/`caps`/`taken`/`openBy`) and `drivers`, to control access only; send `listRadios` for
  a quick list, `findRadios` as before. Apps (Trunk Monitor) read the new shape; see the updating guide.
- **Every radio found by serial takes its own on First available: Airspy, HydraSDR, HackRF and bladeRF as an
  RTL-SDR does.** Which found radio a source opens (`Takes`, #337) was worked out for every source but used by the
  RTL-SDR driver alone; the others opened "the first", so a source on **First available** that started first could
  take the radio another source names by serial, and each driver worded its own "(first)". Now one
  `radio::open_taken` opens what `Takes` gives for all five: sources on First available each take the next radio
  of their kind no other source names, one another program has is passed over, and each is named alike in the log
  ("Airspy SN 735863dc2f650ae3", "HackRF (first)"). Setup's hint says which one each takes (*Source 2 on First
  available takes #2 listed*) instead of "may be any of these", which stays for USRPs and SoapySDR devices (their
  drivers pick by device arguments). A bladeRF named by a libbladeRF device identifier (`libusb:instance=1`)
  opens that, as before. The radios' remembered models and rates (what a list of radios shows while one records)
  are kept under one key for every kind, its kind and id in lower case, where five formats were. A capture's
  `trp:source` and the diagnostics' radios are the source's settings with what names it taken out
  (`Source::radio_settings`, every field decided in one place) instead of a hand list of keys, which had left out
  a bladeRF's bandwidth, an RFOne's input and a SpyServer's format and gain. Not tried on hardware: the radios
  here are in use. **What changes:** `trp:source` and the diagnostics' `radios[]` now carry `id`, `centerHz` and
  every setting of the kind; a source's name is left out as before.
- **A radio's samples are one type to everything that takes them.** Each sample format (8-bit, 16-bit, real,
  float) cost a method in the engine, the session, its feeders, the survey, the roll-off profiler and the radio
  meter, a dispatch in each caller, and identical copies in `Session` and `Feeder` (#388 added one to each). A
  block is now one borrowed `IqSlice`, taken through one `push_iq` (the channelizer's `feed`), and `Session` feeds
  through its `Feeder`; the 8-bit conversion and the clipping and peak rules are each written once. Nothing a user
  sees changes.
- **A SoapyRemote server is one radio however `remote=` spells it, and the routes to the recorder leave out
  container and virtual machine networks.** A source's address (its series, events and the radio it's known by)
  read `remote=` with the scheme taken off and nothing else, while the found server list and Setup's labels read
  it in lower case with its usual port and no trailing `/`: `tcp://RadioPi.local/` and `radiopi.local:55132` were
  two radios with two series. Both now go by one reading (`soapy_remote`), which also drops a login. Setup's
  **Reachable at** listed a Docker bridge's address (`docker0`, `br-…`) as a **Network** route on a computer
  running Docker, which no other device reaches; SoapyRemote's server address already passed those over. One rule
  for an address another device could use (`reach::usable`, `reach::on_virtual`) now serves both. **What
  changes:** a SoapyRemote source's series key (`src/soapy-<host>:<port>`) is lower case and has the port
  `55132` when the config leaves it off, so one whose config spelled it otherwise starts a new series.
- **A panic while a voice channel opens leaves its call not recorded, and counts.** A panic decoding a channel's
  pre-roll left the call "recording" with no channel and no recorder doing anything, was told but not counted, and
  could repeat on every grant; a voice channel's count started again at 0 each time the frequency was granted, so
  it was never left off; and each part that catches its panics (voice channel, conventional channel, control
  channel, a call's tone detectors) counted and worded them its own way. Now one `panics::Resets` counts, tells and
  leaves off every part, a trunked voice channel's count is its frequency's for the run, and a call whose channel's
  decoding failed is not recorded, `decoderFailed`. A call ended because its decoding panicked ends
  `decoderFailed`, not `stopped` (as if Stop was pressed), and one the site moved to a channel it couldn't follow
  ends `moved`, not `reassigned` (SDK 0.23.0). **What changes:** new `reason` `decoderFailed` (series
  `calls/why/decoderFailed`, the dashboard's not-recorded bars) and `end_reason` `moved` and `decoderFailed`; a
  plugin built on 0.22 reads them as none. A voice frequency left off after three panics is in the system's
  **Decoder stopped** problem (`decoderStopped` `hz`), as a conventional channel's was. The log line for the
  third panic says "left off after 3 panics, till recording starts again" for every part, and a voice channel is
  "Channel … MHz" as a conventional one is.
- **Whether a call's copies wait for another call's is one prediction.** Three rules guessed, each with its own
  window, whether a copy still going could turn out to hold one waiting to be saved, or the other way about
  (#353, #394), beside the verdict itself (`Kept::holds`). Now `SoFar::could_hold` answers it from what each copy
  has heard so far, with the verdict's slacks, and a talkgroup's calls are told in the order `MultiSite` saves them
  (`Saving::began_s`), not re-sorted afterwards by their records' start times. A channel tape's replay routes a
  decoder's outputs to its slots through the same `voice::Slots` the recorder does. **What changes:** calls released
  together are told whole, in the order they began (a call's own copies, best first, stay together); a copy whose
  holder has already ended no longer waits for it when it ran on past it. On the whole corpus (26 captures) no
  result moved.
- **The dashboard draws what the recorder judges, and no more** (SDK 0.23.0). A call's **% clean** was coloured
  warning under 90 % and bad under 70 %, and each site's copy meter likewise, by figures the recorder has nowhere; a
  source's **Rate** was marked off by the page's own sum beside the recorder's `rateOff` problem; a system's
  activity by site was worked out again from `siteActivity` and `lowWrite`; and a copy was "kept" when its fate
  wasn't `"duplicate"`, by hand. Now **% clean** and the copy meters are plain figures (the copy's fate chip says
  which was kept and why), **Rate** is marked at the level of the recorder's `rateOff` problem when there is one,
  by-site is `StorageSettings::keeps_sites` through the page's rules, and whether a copy was kept is the SDK's
  `CopyFate::kept`. The spans a chart asks for (`statsQuery`'s `range`) are one table, `protocol::SPANS`,
  written to `web/src/spans.gen.ts`, and protocol.ts's `CopyFateKey`, `LossKind` and `StatsRange` are tested
  against the recorder's. **What changes:** no colour on **% clean**; nothing on the wire. A plugin reading
  `fates().copy` gets `CopyFateInfo` (`info`, `kept`) in place of `FateInfo`.
- **A plugin delay picks its talkgroups as a system's recorded talkgroups are** (breaking, config). A delay rule had
  its own `talkgroups` and `exceptTalkgroups` lists, its own matcher and its own picker in Setup, converting to the
  SDK's `Talkgroups` and back, and "only these" with nothing listed silently meant every talkgroup. Now a rule's
  `talkgroups` is the SDK's `Talkgroups` (`talkgroupMode`, `talkgroupAllow`, `talkgroupDeny`), matched by its
  `TalkgroupFilter` and picked with the same control as **Talkgroups recorded**, with the system's talkgroup names;
  a list that isn't talkgroups, or **Only these** with none, is refused. **What changes:** `"talkgroups": ["1001"]`
  is `"talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["1001"] }`, and `"exceptTalkgroups": ["1001"]`
  alone is `{ "talkgroupMode": "allBut", "talkgroupDeny": ["1001"] }`. A config with the old lists no longer loads:
  re-enter those delays (no migration). The SDK's `TalkgroupFilter` gained `allow()`, `deny()` and `PartialEq`.
- **A tone pattern's kind is one named set, from the SDK to the web** (SDK 0.23.0, breaking). `TonePattern.pattern`
  was a `String`, and the recorder, the config's signals, the tones log, the wasm bridge and Setup each matched the
  eight names by hand. It is now the SDK's `PatternKind` (`TwoTone`, `Long`, `HiLow`, `Pulsed`, `Digits`, `Morse`,
  `Sequence`, `Beep`; one a newer recorder has reads as `Other`, and the message still reads), which the recorder
  re-exports; the usual lengths ▶ plays (and Setup's "if empty") are one table, `pattern::info`, written to
  `web/src/patternKinds.gen.ts`. **What changes:** the JSON is as it was. A plugin that compared
  `pattern.pattern == "two_tone"` matches `PatternKind::TwoTone`. A signal in the config with a pattern this version
  doesn't know is still refused, now as "its pattern isn't one this version knows", and isn't kept as written.
- **A tone heard in the audio is bridged once, by the detector, at its level.** The detector bridged a one-block
  dropout only when the tone came back at its level (#375), then the pattern step joined any two tones of a pitch
  up to 100 ms apart with no level test, undoing that split, and "the same tone", "bridge a gap" and "too short"
  each had two or three figures (1 %, 0.6 % and 2 %; 21 ms and 100 ms; 60 ms twice). Now `dsp::inband` names them
  once (`AUDIO_APART`, `bridges`, `MIN_TONE_S`, `LONE_BEEP_S`, `LONE_KEY_S`), the detector joins its own tones by
  them, as steady in level as a tone may be (the system's `toneSteadyDb`), and the patterns bridge only tone
  frames'. **What changes:** an alert's tail that comes back much quieter after a dropout is a tone of its own, as
  #375 meant. On 3,599 saved DC Fire, departures and other calls (1,776 with tones) the patterns found were the same.
- **A paging code is named from a tone frame within the tolerance a signal is matched by.** Which codes a page
  may be (the Tones page's **May be**) took a tone frame's tone within 18.6 Hz of a code's, while a signal matched
  within 15.7 Hz + 0.5 %, so the two could disagree about the same tone; `tables::tolerance` is now the one rule, and
  Setup's note on a signal prints its figures from it. **What changes:** above about 600 Hz a Phase 2 page may list
  one or two more codes (Norwalk's 781.25 → 875 Hz: QC2 126/128, then 156/158); signal matching is unchanged.
- **A trouble's events are its problem's start and end** (breaking, `monitorEvent`). A lasting trouble was judged
  twice: once into the problems list (the lights) and again, by other lines, into a dozen event kinds of its own, so
  the feed and the lights could disagree. A row could stay **going on** for ever (a site switched off, a radio
  released or recording stopped never sent its end), and new radios on a busy system pushed troubles out of the
  browser's feed. Now each problems list (sources, sites and systems while recording; the computer and the plugins)
  makes its own events where it changes (`problems::List::set`): `problem` when one has lasted 10 s, `problemGone`
  when it goes (only if its start was sent), its start again if its level rises. A site switched off, a radio
  released and recording stopped end theirs. An episode is the same thing (`about`) and the same `what.kind`, so a
  renamed site's trouble goes on. **Going on** is the problems list now, not the feed; the Events page and a system's
  page find a problem's system by its id; the browser keeps 500 heard and 1000 other events as the recorder does
  (`events.gen.ts`). Two lasting troubles that were only in the log are problems: a TETRA system whose codec isn't
  set up (`noCodec`) and a part left off after three panics (`decoderStopped`). **What changes:** every event's
  `level` is a problem's (`info`, `warning`, `error`; no `ok`, `warn`, `bad`). These kinds are gone, each now a
  `problem` / `problemGone` event with `problem.about` and `problem.what.kind`:

  | Old kind | `about` | `what.kind` |
  |---|---|---|
  | `controlLost` / `controlRegained` | site | `controlLost` (`hz`) |
  | `sourceDrops` | source | `dropping` |
  | `sourceClipping` | source | `clipping`, `fullScale` |
  | `sourceQuiet` | source | `gainLow` |
  | `sourceRecovered` | source | the `problemGone` of the one that ended |
  | `pluginHealth` | plugin | `pluginState` (also `serviceDown`, `pluginProblem`, `callsFailing`) |
  | `linkDown` / `linkUp` | computer | `hostsDown` (`down`: the hosts) |
  | `diskLow` | disk | `diskFull` |
  | `folderUnwritable` / `folderWritable` | folder | `unwritable` (no path: `host.platform.folders` has it) |
  | `spoolLow` / `spoolRecovered` | disk `spool` | `spoolFilling` |
  | `spoolRemoved` | disk `spool` | `spoolRemoved`, `spoolGone` |
  | `clockOff` / `clockOk` | clock | `clockOff` |

  A problem event carries what it's about as it was called then: `system`, `site`, `title`, `device` (a source's
  `source` field is gone: `problem.about.id`). `tgFirstSeen`, `unitFirstSeen`, `tonePattern`, `alert`, `clockStep`
  and `spoolFull` are as they were. A plugin's problem events go to control access only, as its problems do; View
  is no longer sent `host.platform.tetraCodec` (where the codec was looked for). The capture rules' names
  (`control.lost`, `source.clipping`…) are as they were. In the SDK (0.23.0): `What::ControlLost` has `hz`,
  `What::HostsDown` has `down`, and `What::NoCodec` and `What::DecoderStopped { hz }` are new.
- **SDK 0.23.0: what a plugin changes** (`trunk-recorder-plugin`, breaking). A call's `copies[]` name the radio each
  copy was recorded on by its id: `CallCopy.source` (the run's place in Setup's list, a `usize`) is now
  `source_id: u32`, the source's `SourceScope::id`, and absent (0) when not known. A plugin that read `source` reads
  `source_id` and finds the radio among `hello`'s `sources` by `id`. `Problem.level` is read as `Level::told` reads a
  log line's: a level a newer recorder adds is `info`, and the `status` message carrying it is still read (it was
  skipped whole). `SystemStatus.decode_rate` is messages a second on the air, as the recorder last judged it (see
  below), and 0 once the site's radio has sent nothing for 10 s (unplugged or hung), so a plugin still sees its
  control channel lost. `What` gains `NoCodec` and `DecoderStopped { hz }`, `ControlLost` its `hz` and `HostsDown` its `down` (a 0.22 plugin reads the new ones as `Other`).
  An `alert` names its system by id: `Alert.short_name` is now `system_id` (`hello`'s `systems[].id`, every
  event's `system_id`), and the alert's fields are camelCase on the wire, as the recorder's event feed has them
  (`systemId`, `transmissionId`, `callId`; the feed's `alert` is the plugin's alert as sent, with the plugin's id
  and the system's short name beside it). A system the recorder doesn't have is read as none and the alert is still
  shown. A problem in `status` about a system or a site the run doesn't have is sent to no plugin (it went to every
  plugin not off for it). `calls.query` takes a `path`: the call filed there alone (a `call.concluded`'s, an alert's),
  as `GET /api/v1/calls/<path>` answers. A plugin built on 0.22 still reads this recorder's calls, with `source` 0 for every copy;
  rebuild on 0.23.0 for the radio's id. One built on 0.22 that sends alerts has its `short_name`, `transmission_id`
  and `call_id` dropped (title, text, rule, talkgroup, unit and path still read): rebuild it on 0.23.0.
  `SiteIdentity` has `mcc`, a TETRA cell's country code, beside its MNC in `network` (a struct literal without
  `..Default::default()` needs it).
  `VoiceMode::label` writes a mode as people do ("P25 Phase 2", "NXDN48", "FM").
- **An LTR site is locked by the one rule for sites that go quiet.** It had two: its own 30 s lock time, and the
  quiet time every site that falls silent between calls has. What was wrong: two knobs said the same, and an LTR site
  that had decoded nothing yet was shown locked for its first 30 s. **What changes:** an LTR site is locked while
  it is quiet under 30 s once it has decoded, as Capacity Plus is; before its first word it shows lost after 2 s.
  Also tidied with no change on the air: a Harris Phase 1 alias is no longer held back by the voice channel (the
  recorder's alias list already tells only what's new), `tool dmrscan` / `nxdnscan` / `tetrascan` choose their
  channels one way (`tetrascan` takes `--guard`), and `--tetra-codec` is read one way by `serve`, `replay` and
  `tool revoice`.
- **The survey, the site check and the call log name a kind from the recorder's one table.** The survey's kinds were
  mapped to system kinds, labels and receivers in four places (the dashboard kept its own label list, and its own
  Add block per kind), and the call log had its own voice names. What was wrong: a kind added in one place was
  missing from the others, and an FM or AM call was logged as "Recording Analog".
  **What changes:** a survey candidate carries `label` ("P25 control channel", "TETRA") beside `kind`, and the
  dashboard shows it; Survey's Add offers whatever system kind the candidate maps to, by one rule. The site check
  says "P25 (voice / data)", "DMR (conventional / data)", "NXDN (conventional / voice)". The call log says
  "Recording FM" / "Recording AM". `protocol.ts` names `SystemKindName`, `VoiceModeName`, `CodecName` and
  `SurveyKind`, checked against the recorder's lists, and the codec list (`CODECS`) is generated from the recorder.
- **TETRA calls are held by the engine's rule for sites that repeat a grant, and nothing is told that the air didn't
  say.** The TETRA site kept its own call timer (8 s) and made up an update for each call every second, which reached
  the control channel log and plugins. Now each late entry (the cell sending a call's D-SETUP again, about every 5 s)
  is told as an update, as DMR Tier III's and LTR's repeats are, and the engine holds the call a repeat and a quarter
  (6.75 s until it has heard the cell's own interval). A PDU naming the call by its identifier, or its slot's usage
  marker on the main carrier, holds it without a message. A call whose release is missed still ends. **What
  changes:** the `control` log and plugins' control messages no longer have a TETRA "Update" line a second per call.
- **A TETRA site's lock is what the recorder enforces, and Setup shows and clears all of it.** Two answers said what
  identifies a TETRA site: the kind table gave the location area alone (what Setup's site lock, the dashboard and the
  site check offered), while the control channel locked on network, colour code and location area. A neighbour added
  from the survey or the dashboard was locked to its network, which Setup neither showed nor could clear. And the
  network was the MNC alone, so two networks with the same MNC in different countries were one. Now one list
  (`site_fields`) says it for both: the cell's MCC and MNC (`mcc`, `network`), colour code and location area
  (`site`); Setup's lock offers MCC, Network and Site. **What changes:** a TETRA site's `identity` and `expect` have
  `mcc`.
- **A neighbouring site is sent by its own kind's address, built by the recorder.** A neighbour was P25-shaped
  (`wacn`, `sysId`, `rfss`, `site`): NXDN filled WACN and RFSS with 0 and TETRA put its MNC in `sysId`, and the
  browser re-mapped it by the system's kind, where it knew it (the survey didn't, so it showed and added any
  neighbour as P25's). Each protocol now says a neighbour's address in its own fields, as it says its site's, and the
  browser shows it from the kind table's fields ("WACN BEE00 · SysID 954 · RFSS 1 · Site 7", "MCC 310 · Network 42
  · Site 402") and adds it as a site of the announcing system's kind. **What changes:** `status` and the survey
  monitor's `adjacent[]` are `{ identity, freqHz }` (`identity` a `SiteIdentity`); the survey monitor has `kind`. The
  directory's observation keeps its neighbours' shape (an NXDN neighbour no longer sends `wacn: 0` and `rfss: 0`).
- **The dashboard finds a running system and site by id, and reads their series by the recorder's keys.** It matched
  the status to Setup's systems and sites by name, and built each series key (`sys/<name>/site/<site>`, a channel's
  `…/ch/<Hz>`) in the browser by a copy of the recorder's rule: a site renamed in Setup while recording lost its
  status and its figures until the next Start. The status now carries each system's `id` and `key` and each site's
  `siteId` and `key`; the dashboard matches by id and reads the sent keys, and when there is no status, the
  recorder's own keys for the config (`Config::series_keys`, through wasm). **What changes:** `status`'s `systems[]`
  have `id` and `key`, their `sites[]` `siteId` and `key`.
- **A tones row's ▶ plays the call the recorder heard it on.** The browser looked for that call itself, among the
  talkgroup's last 10 calls, by matching the pattern's description text: a busy talkgroup, or a description worded
  again, found an older call or none. The recorder now files each pattern it hears with its call once that call is
  saved (by the call's path, what the call store knows it by, kept across restarts), the tones log's row carries the
  newest such call (`callPath`), and ▶ fetches that one call (`callsQuery`'s new `path`). A row with no call kept
  plays its tones, as before. **What changes:** `callsQuery`, `calls.query` and `GET /api/v1/calls` take `path`
  (one call); a `tones` row has `callPath`.
- **The dashboard's Stop / Start for a system names it by id.** `setSystemEnabled` named the system by its short
  name and the recorder looked for it by name in both lists, while `releaseRadio` beside it takes the source's id and
  the recording takes the system's id. It now takes the system's `id`, and the recorder finds and sets a system's
  switch one way (`Config::system_enabled`), for the command, for a switch flipped in Setup while recording, and for
  the run. A conventional system's channels now read the engine's own switch for the system instead of a second
  list of systems switched off. **What changes:** `setSystemEnabled`'s `system` is the system's `id` (a number), not
  its short name.
- **View is no longer sent other machines' addresses or the computer's folders.** The radios found (`radios`) went
  to every connection, View and anonymous ones too: since SoapyRemote discovery (#352) that is the SoapyRemote
  servers on the network (their host names and `ip:port`), with each device's arguments and where drivers are
  looked for. No View page reads it, so it is now control access's alone, as `devices` is. And the event feed named
  a recordings folder's path, what the system said of it and the fix (`folderUnwritable`, `folderWritable`) to
  everyone, live and in the greeting's replay, though `host` withheld the same facts from View: a listen-only
  connection's events now leave out the same keys `host` does (one list for both). **What changes:** a View or
  `listen` connection gets no `radios` message, and a folder's events have no `path`, `detail` or `fix` (they are
  its `unwritable` problem now, which carries none).
- **A saved call names the radio each copy came in on by the source's id** (SDK 0.23.0, breaking). A copy stored the
  run's place of its radio in Setup's list, and the call's Sites panel looked that up among today's sources: after
  the list was reordered (or a source removed), older calls named the wrong radio. A copy now carries the source's
  `id`, filled by the engine from the source it was recorded on; the panel finds the radio by it, and a radio no
  longer in Setup (or a call saved before this version, which has none) reads "Radio not known". **What
  changes:** `copies[].source` → `copies[].source_id` in the call JSON, `concluded`, `history` and the call store's
  rows (old rows read with none; nothing is migrated).
- **A 16-bit radio's clipping is counted at its rails, whatever its digital gain.** The sample meter counted a 16-bit
  sample as clipped at 99 % of full scale, and a SpyServer's full scale is multiplied by its digital gain: over a
  gain of 1 an `i16` could never reach it, so a SpyServer stream with digital gain never showed clipping. The survey
  counted at the rails of the bits held. Both now ask one rule (`I16Scale::clips`): a value at a rail of the bits the
  radio holds clips.
- **A signal's tones are checked against what a source can hear.** Setup accepted any tone from 100 to 4000 Hz, but
  tones are heard in the audio from 300 to 3500 Hz and in a P25 Phase 2 tone frame from 156.25 to 3812.5 Hz (its
  31.25 Hz grid). A tone only a tone frame can carry (a Reach 3824 Hz page, say) is taken, and the signal's note now
  says so; one no source can ever match (100 Hz, 3900 Hz) is refused, saying where tones are heard. Both ranges are
  named once in the recorder (`dsp::inband`), which the audio detector and the check read.
- **Plugins are told a control channel's decode rate over the air** (SDK 0.23.0). A plugin's `status` gave messages
  per second of the clock over its last 5 s, the measure #345 replaced everywhere else, so a quiet Capacity Plus or
  LTR site read near zero to Broadcastify's node health. It now gets the rate the log's check and status summary use
  (messages a second on the air, judged over 10 s or more once the channel was on the air 5 s of them), and the
  status summary no longer averages the whole run. One function (`problems::on_air_rate`) computes it for the
  dashboard, the judge, the log and plugins.
- **A conventional system with an empty keyring records encrypted calls as a trunked one does.** A conventional
  system recorded encrypted calls to decrypt them when it had a keyring at all, a trunked one only when the keyring
  held a key. Both now take their rules from one builder (`SystemConfig::policy`): an empty keyring decrypts nothing.
- **With `dropDuplicateCalls` off, every copy is saved.** A later call that an earlier saved call held all the audio
  of was still marked a duplicate and not saved, as with duplicates dropped. With the switch off, no call is held by
  another's.
- **Switching Activity by site while recording waits for the next Start, and says so.** `storage.siteActivity` was
  read when recording started but treated as applying at once, so no restart banner came and nothing changed until
  a Start.
- **A capture of one radio names no other.** Its config kept the systems and channels the radio reaches, pinned to
  another radio or not (by design), and with that their `receiveOn` naming sources the capture doesn't have; a
  replay then received nothing of them. They are now pinned to no radio but the captured one.
- **Small:** the computer's name in `hello` is asked once a run, not with a process (`scutil` on macOS) at every
  connection; the RF page's "All carriers off" note uses the recorder's line (`ppmOff`, 2 ppm, in
  `problems.gen.ts`) where it had 1 ppm of its own; an unused `DropStage` type is gone.
- **The config's number ranges have one home, and every config that comes in is held to them.** The
  ranges (call timeout, shortest and longest call, shortest transmission, levels, tone steadiness,
  pre-roll, recorders, M4A bitrate, RAM spool size, a conventional system's and a channel's squelch, a
  channel's bandwidth, the demod settings, commit interval) were typed into Setup by hand, again in
  the docs, and the recorder checked only some of them, each where it used it: a config written by
  hand or sent through the API could hold 500 recorders, and a demod setting or bandwidth out of range
  stopped Start instead. They are now one table in the recorder (`trunk-app/src/limits.rs`), written
  for the interface (`web/src/limits.gen.ts`, which Setup's fields and hints read) and stamped onto
  the schema's properties by `npm run schema`. A config is held to them once, as it comes in (read at
  startup, `setConfig`, Undo restart, a Trunk Recorder import, the recorder's own edits, and `replay`'s
  flags or capture): a value outside its range becomes the nearest end of it, and the log says so
  ("recording.maxRecorders 300 is outside 1–256: 256 is used"). **What changes:** the held value is
  what runs, what the interface shows and what is next saved (the file isn't rewritten for it alone);
  the demod settings and a channel's bandwidth are held like the rest, no longer refused; `maxRecorders`
  may be up to 256 (Setup allowed 64); the levels are held to ±20 dB and the RAM spool to 8192 MB (the
  recorder allowed ±40 and 65536); `GET /api/schema` gives each range as `minimum` / `maximum`,
  `RecordingOverride`'s too, and the M4A `encoder` as a closed choice.
- **P25 conventional: a unit-to-unit call's service options are no longer read.** On a conventional channel the
  whole field is reserved (TIA-102.BAAD-B §6.4.1.1), so a radio that set its bits could have marked a call
  emergency. Trunked channels read them as before.
- **P25 Phase 1: a voice channel granted to another call forgets the last talker.** Between transmissions, a
  Harris talker alias (which names no radio) could be credited to the previous call's radio if it came before the
  new call's link control named its own. Phase 2 slots already did this.
- **P25: a site's expected NAC of `$F7E` or `$F7F` means any NAC.** The standard reserves both for receivers that
  take any NAC; no radio sends them (TIA-102.BAAD-B §2.5). Typed into a trunked site's lock, its control channel
  was taken for another system's ("is not this system") and its grants weren't followed. Conventional channels
  already took them as any.
- **DMR: a Unified Single Block Data block's CRC is checked.** It was taken on its BPTC alone, so a damaged one
  could still teach a slot its color code. Its CRC-CCITT is now checked under its own mask (ETSI TS 102 361-1
  Table B.21), and, like a packet header's, it doesn't count toward deciding a system keys its CRCs.
- **Pair a phone app with a QR code.** A new **View** token's banner in Setup (Access) now shows **Scan with an
  app**, a QR code of a pairing link, `trp://pair?url=…&token=…&name=…`: an address other devices reach (picked
  from **Reachable at**, never `localhost`), the token's secret and the user's name. Any app may read it; the
  format and how to read it are in the API docs (Pairing with a QR code). It is shown only for View tokens and
  only while the secret is on screen. The code is drawn in the page, by a small encoder of our own
  (`web/src/qr.ts`, after Nayuki's MIT-licensed generator).
- **A talkgroup's next transmission on a new channel is a call of its own again (#402).** The
  moved-call rule (a call following the site to a new channel) also caught the next transmission
  when it was granted on another channel right after the last ended there. That folded a reply, or
  a SmartNet site's next PTT, into the call before it, and moved a channel kept after a terminator
  so that its call began at its audio instead of its grant. A call now follows a move only while
  it's being set up: up to half a second of audio on its channel, no other talker named, and not
  after its terminator.
- **Every site that heard a multi-site call is listed on it (#394).** When a site's copy of a
  transmission began a few seconds after the others, it was correctly held as a duplicate, but it
  was missing from the saved call's `copies` (the call's Sites panel), so the call looked as if
  fewer sites had heard it. A saved call now waits while another site's copy that may be a
  duplicate of it is still going (no longer than its audio can overlap), and that copy is listed
  on the call that holds it.
- **Harris Phase 1 talker aliases up to 28 characters.** Harris sends a Phase 1 alias in four link
  control blocks (LCO 0x32–0x35), 7 characters each, as SDRTrunk and dsd-fme read them. They were
  read as two 14-character aliases, so a long one was cut ("STATION 12 BAT") and the radio's name
  flipped between its two halves ("TALION CHIEF 1"). The four are now one alias, told once it has
  ended (its padding, its fourth block, or a block repeating an earlier one, as on systems that
  send the first two again). Blocks heard with another talker aren't joined to this one's.
- **The dashboard's 30-day, 90-day and 1-year charts show more than the week (#389).** A chart fits its time to
  the history there is, so on a recorder with a week of it, 30 and 90 days drew the same week again, and a year
  in week-long steps came to a point or two drawn as a few minutes. Those spans are now offered once the history
  reaches past the shorter one (`statsResult.since`: how far back it goes), and a point of the history spans its
  whole step on the axis, a day's a day and a week's a week. The unused `Radio` import in `soapy.rs` is gone.
- **An Airspy's or RFOne's real samples are made I/Q by the channelizer's FFT.** Their real samples went
  through `real_iq` (an fs/4 shift, a 79-tap half-band filter, decimation by 2) on the decoding thread
  before the channelizer; the channelizer now takes them as they are, each pair in one I/Q slot, and its
  forward FFT with a split step is the real FFT that makes them I/Q. An RFOne at 10 MSPS on three P25
  control channels took 0.335 of a core instead of 0.381 (12 % less, an M4 Pro, five 2-minute runs of
  each), decoding the same; `channelizer::speed` has it at 4.0 ns an I/Q sample instead of 6.6. The image
  is at the samples' own floor instead of 80 dB down, and the response is flat to the band edge. The
  survey, the profiler and IQ captures still make them I/Q with `real_iq` (a capture on its writer
  thread, only while it writes).
- **An Airspy's or RFOne's level is its ADC's.** The sample meter read the I/Q made from its real samples,
  half their amplitude, so its peak showed about 6 dB under the ADC's and clipping (full scale) never
  registered. It reads the real samples now: the source's peak is about 6 dB higher than before at the
  same gain, a clipping ADC is warned of, and the gain tuner refuses a gain that clips it.
- **Airspy Stop and Start.** Wait for the receiver-off command to return before
  cancelling outstanding sample reads. This prevents the reopen failure seen
  on Airspy Minis when Stop cancelled reads while receiver-off was still pending.
- **A talkgroup moved to a new channel stays one call (P25 Phase 2).** When a site grants a call
  and then, mid-transmission, moves it to another frequency or the TDMA carrier's other slot — a
  simulcast does this at call setup — the recording now follows the move instead of a new call
  starting and the first being left behind as a 1–2 voice-frame fragment. Those fragments were
  being uploaded and, sharing the real call's talkgroup and start second, could crowd it out at
  Broadcastify. A call that goes quiet and reappears on a new channel is still its next
  transmission, a call of its own, unchanged. A moved call's `freqList` names each channel it was
  on, with where in its audio and its errors there, and `source_num` is the radio it ended on. If
  the control channel moves a call back to the channel it just left (within 2 s), a warning says
  so, once a talkgroup: each move reopens the channel, so its audio may break up.
- **16-bit samples stay 16-bit until the channelizer takes them.** A bladeRF's sc16 and sc12, a USRP's, a
  SoapySDR device's that sends 16-bit samples (a bladeRF through SoapyBladeRF), a SpyServer's 16-bit stream
  (its digital gain still divided out) and cs16 captures were made
  float I/Q on the radio's thread, which then went through the queue and the decoding thread at twice their
  bytes; they're now made float only as the channelizer copies them in, as 8-bit samples are. Replaying a
  16-bit capture takes 11 % less CPU: on a Ryzen AI 9 HX 370, one core keeps up with 124 MSPS instead of 111
  on its Zen 5 cores, 90 instead of 80 on its Zen 5c cores (`tools/format-cost`). A bladeRF oversampling at
  122.88 MSPS with sc12 and one FM channel took about a third less CPU on its radio thread and about 5 points
  of a core less on its decoding thread, and kept up in every run; before, the decoding thread sometimes
  reached a whole core and the queue dropped samples (3 runs in 9). A USRP B200mini at 61.44 MSPS: its
  decoding thread took 34–36 % of a core instead of 40–44 %, its radio thread about half its own time.
- **A wrong access token is refused.** A token sent that isn't one of the recorder's (removed, made again,
  mistyped) now gets 401, on every route and the WebSocket, even with anonymous View on: before, it was taken as
  no token at all and quietly got View, so an app couldn't tell "your token was refused". No token is unchanged.
- **Plugins can raise alerts.** A plugin's `alert` (SDK `Host::alert`: a title, text, and the system, talkgroup and
  call it's about) goes on the event feed: Lately and Events on the dashboard, and `monitorEvent` of kind `alert`
  to every connection, View too, kept for an app that connects later. Apps no longer have to read alerts out of a
  plugin's log lines.
- **Copy works over plain HTTP.** The Copy buttons (an access token's, say) did nothing on a page served over
  HTTP, where browsers offer no clipboard API; they now copy as a selection there.
- **The Tones card plays the call a pattern was heard on.** On a radio system's **Tones** card, ▶ plays
  the call the pattern was last heard on, in the Listen player (the tones themselves when that call wasn't
  kept). **Add** now opens the system's **Signals** in Setup with the pattern filled in, to look over
  before adding it, instead of adding it straight away.
- **bladeRF: oversampling and the sample format on the USB, each set on its own.** A bladeRF 2.0 can
  **oversample** (the AD9361 at twice its rate, 6.25 to 122.88 MSPS) and send **sc12** (sc16's 12 bits
  packed into three quarters of the bytes) or **sc8** samples (half the bytes) instead of sc16: Setup
  has an **Oversample** switch and a **Wire format** beside it, and the config `oversample` and
  `wireFormat`. Oversampling takes sc8 (the default then) or sc12, and firmware 2.5.0, FPGA image
  0.16.0 and libbladeRF 2.6.0 (older ones drop samples at its rates). A board, FPGA image or libbladeRF
  that can't do what's asked isn't started, and the source says which and what version it needs.
  sc12 has no timestamps, so samples the board drops aren't counted. A Trunk Recorder config's
  `feature=oversample` and `sample_format=` are imported.
- **bladeRF with libbladeRF 2.6.0 (release 2025.10): dropped samples weren't counted.** That
  libbladeRF numbers its sample formats differently under the same library name, and the source asked
  for the packed format, which has no timestamps, instead of sc16 with them. The numbers are now asked
  of the library. `tools/bladerf-formats` records with each format and mode and says what came.
- **An RTL-SDR that stops sending samples is reset over USB** before it's reopened (Linux and macOS), as
  unplugging it and plugging it back in would. A wedged dongle (still plugged in, sending nothing) wasn't brought
  back by reopening it: the source reopened it every 2 seconds for as long as it stayed wedged. The log says
  `RTL-SDR … stalled: reset its USB device, as if unplugged and plugged back in`. A reset that didn't bring samples
  back isn't tried again until the dongle has sent some. `tools/rtl-wedge` wedges a dongle to test this.
- **Which site a talkgroup is heard on** (issue 338), for a system of several sites. A talkgroup's page has a
  **Sites** card (24 hours or 7 days): each site's grants of it, airtime, share of the air, the radios
  affiliated there now and when it was last heard, the most active marked. The Talkgroups table has a **Most
  active site** column ("West +2", or "level" when sites tie) and sorts by site. Counted from each site's own grants (`CopyEnd`), so a call
  dropped as another site's duplicate, or one nothing recorded, still counts where it was heard. The same from
  `GET /api/v1/talkgroups/{system}/{talkgroup}/sites` and `radioQuery` `sites`. Kept by site id, so a renamed site
  keeps its figures; by hour for a day and by day for the week, to keep the registry's writes small. A system of one
  site stores nothing more. Setup → Data → **Activity by site** (`storage.siteActivity`) turns it off, and Low-write
  does too.
- **A radio on the network (`rtl_tcp`, SpyServer, SoapyRemote) no longer reports dropped samples when the network
  only held them up.** Its samples were judged as a USB radio's: arriving 5 ms or more later than before for 3 s
  (a TCP retransmit, a queue in a router or on either computer) was counted as samples lost, **Unreported**,
  though the server had sent every one. They're now taken as an internet stream's are: late is only late. A
  quiet spell is filled in after 5 s, not 1, the delivered rate is measured over 30 s, and the clock follows the
  link loosely. What the server itself drops is still counted where it says so (a SpyServer's skipped messages,
  SoapyRemote's overflows). Samples that never come, nobody saying so (an `rtl_tcp` server, or a SpyServer
  dropping them without a gap in its numbering), are still counted as **Unreported** when they go on: the
  samples coming slower than a crystal allows (0.1 % short) for 90 s running. A delay that lasts isn't. **Clock
  vs PC** isn't shown for such a radio while they do: it ran tens of thousands of ppm slow, which is no crystal's.
- A radio opened again while recording (a server connected to again, a radio reopened after an error, one taken
  back after Release) has the time it missed filled in with silence as its samples come again, so they go on at
  the time they were made. (Not a stream: its server sends its last seconds as it's connected to again.) Before, only what passed a quiet spell was filled in (1 s on USB, 5 s over the
  network), and the rest left the source's clock behind the air until it re-anchored.
- **Link delay** for a radio over the network (`rtl_tcp`, SpyServer, SoapyRemote): how late its
  samples came each second, against the link at its best, under **Dropped** on the RF page, with its history on
  the source's page (`<source>/lateMs` in the stats). Late isn't lost; samples that never come, steadily, are
  counted as **Unreported** (above). A minute in which a radio's samples came 250 ms
  late or more is told in the log's summary of the minute, as information ("its samples came up to 640 ms late,
  the network or its server holding them up").
- **On a phone, the menu, Setup's tabs and wide tables show there's more.** A row too wide for the screen has an
  arrow at each end with more past it; swipe, or tap the arrow. A table wider than its box fades out at each end with
  more past it. And turning **Sign-in** on in Setup (Access) goes to the form it
  needs filled in first, which was off the screen: the switch seemed to do nothing.

## [0.6.6] — 2026-12-09

Harris Phase 2 talker aliases sent just after a transmission are kept, a unit-to-unit call answered on its channel
stays one call, Morse IDs are read at 20–25 WPM, and an Airspy Mini is no longer taken for an R2. New: an RTL-SDR
at 256 kS/s (chosen by hand) and an IQ capture of one radio. **Upgrade if you have an Airspy Mini.**

- The plugin list offers **AIS** (ship reports from the two marine AIS channels, a vessel map and rescue-beacon
  alerts) and **Notifications 0.4.0**, and the interface list **TRP ScannerPro** (a handheld-scanner style player
  for phones).
- **Phase 2: a Harris talker alias sent after the transmission was lost.** An L3Harris radio's alias (MAC
  message 0xA8) names no radio: it is whoever talked. It often comes in the hangtime after MAC_END_PTT, and the
  end of the transmission had already forgotten the talker, so the alias was dropped. Now a slot's last talker
  stays named until the next transmission starts, and a Harris position sent then is kept too. (Phase 1 already
  kept it over the terminators.)
- **A unit-to-unit call answered is one call.** When the called radio called back on the same channel while the
  call was up, the call ended (`reassigned`) and a second one started, filed under the first caller's ID. Now, with
  conversations on, the reply goes on with the call, the answering radio a talker on it (TIA-102.AABD-B §3.5.1,
  Table 3-1: either radio as source or target keeps both on the channel). A third radio given the channel still
  ends it. Any system's unit-to-unit grants: P25, DMR, NXDN, EDACS, TETRA.
- **RTL-SDR at 256 kS/s.** For a radio that only watches one channel, such as a control channel: a quarter of
  the USB traffic and processing of 1.024 MS/s. Setup offers it, never as the default, and its suggestions never
  pick it: it's chosen by hand. Lower the guard band to about 25 kHz (or profile the roll-off) to use about 200 kHz
  of it; the default keeps the middle 128 kHz.
- The **IQ capture** card can record one radio instead of every radio: pick it beside **Radios**. The capture is
  that radio's alone, at the centre it was tuned to, and of the sites and conventional channels it reaches: its
  replay tries nothing else, and what it says live decoded is those sites' alone.
- Tones in a call's audio: a tone that drops out for a single 20 ms block and comes back at its level is read as
  one tone, not two. A Morse ID's dashes on an FM channel came out as pairs of dots.
- Morse IDs are read from a call's audio at the speeds they're sent (up to 25 WPM), in quiet or in hiss: a dot too
  short to be a tone of its own (under 60 ms), or an element with a voice's pitch under it, counts as part of a
  Morse ID among at least two dashes at its pitch that are tones of their own, but is not listed with the call's
  tones. Dots, dashes and gaps are measured against the ID's own dashes, so how long the audio reads a tone in
  hiss doesn't change the letters. Before, IDs faster than about 13 WPM came out as a pulsed tone, or as the wrong
  letters.
- `trunk-pro tool corpus run` replays a voice tape's slots as the recorder hears them: what a trunked slot decoded
  before its call came on (its pre-roll) goes to the call, not nowhere. Voice tapes now say whether their channel
  was conventional, and a trunked one's pre-roll; a conventional tape marks a slot off only while its rows refuse
  the traffic there, and on from the block its call opens in. A decoder that puts voice out sooner no longer loses
  it in the replay alone. Two captures' expected output gains frames from this (`s-a7cd272107437edf` 54,
  `s-be8be73098169acd` 8).
- **An Airspy Mini could be listed as an Airspy R2** in Setup → Radios and `trunk-pro devices`, and then offered
  (and held to) the R2's 10 / 2.5 MSPS. When its firmware didn't list its sample rates as it was opened, the driver
  assumed the R2's pair, as libairspy does, and the model was guessed from those; a failed read of its firmware
  string, or firmware that doesn't name the board, left nothing else to go by. Now rates the firmware didn't list
  are taken for none, a Mini's 6 MSPS is looked for before an R2's 2.5, and a radio that didn't answer in full is
  asked again the next time the radios are listed instead of being remembered for the run. Both are asked twice as
  it opens (one just plugged in can miss the first), the assumed pair stands only for a radio whose firmware says
  it's an R2, and a source won't start on rates its radio didn't list (set by the R2's pair, a Mini at 2.5 MSPS ran
  at 3): "didn't say which sample rates it runs at …: unplug it and plug it back in". An Airspy is now switched off
  as it opens, before it's asked, and the second ask waits a moment: one left streaming by a program that was killed,
  or reopened the moment a Restart closed it, could miss both asks and refuse to start. One that couldn't be switched
  off as it closed is said in the log. Nothing needs installing for an Airspy: the driver is built in.

## [0.6.5] — 2026-12-05

Recording no longer stops for good when a decoder has a bug: the part that panicked is reset and the rest records on.
In #358 a tone just above 3.5 kHz did that, and every source stopped recording while the web page looked fine;
that bug is fixed too. **Upgrade if you run v0.6.3 or v0.6.4.**

- **Recording stopped after a tone just above 3.5 kHz in a call's audio** (#358). The tone detector took the
  band's strongest bin for a tone even when it was the skirt of energy past the band's edge (3500 Hz), read a
  frequency far outside the spectrum from it, and looked for a voice's pitch past the spectrum's end (`index out of
  bounds: the len is 256 but the index is 294`). The panic left the engine's lock poisoned: every source stopped
  recording while the process (and systemd) said it was running. A 3607.5 Hz tone did it. Now a tone is only where
  the spectrum peaks, and energy above the band counts against it (such a tone is none, not a 3,508 Hz tone).
  Since v0.6.3.
- **A panic is reset where it happened.** A trunked voice channel's receiver starts afresh (its calls go on), a
  conventional channel closes and opens again on the next carrier, a call's tone detectors start afresh, and a
  site's control channel decoder is made again (its calls end). Each is said in the log as
  `… reset after a panic: …`; the third time, that part is left off until the next Start. A panic anywhere else
  stops recording and starts it again by itself, at most 3 times in 10 minutes. Every panic is logged with its
  thread and where it was. See [Troubleshooting](docs/troubleshooting.md#reset-after-a-panic).
- **A radio reopened every 50 ms once its decoding stopped** (#358). With the decoding thread gone, a radio's
  samples had nobody to take them: it closed at its first block and opened again at once, forever. On Linux each
  reopen gave the device back to the kernel's `airspy` module (`Registered as swradio0` in the journal). The radio
  now stays closed. And an Airspy no longer logs `stream tolerated 1 transient transfer errors` each time it's
  closed: the transfer cut short by stopping isn't counted.
- **Guards found looking for more of #358's kind.** P25 Phase 1: a symbol without soft bits (a NaN, as all-zero
  samples give) inside a frame that has them took a TSBK's last block past the end of its soft bits, a panic; it
  is now a 0 for that symbol. CQPSK: a NaN or infinite sample no longer stalls the symbol timing for good. MSD,
  the level fit and the M4A tagger check their bounds; a tone carried in the voice frames no longer stretches a
  tone the audio detector found after it. Decoding is unchanged on clean signals.
- **Overview: the peak of recorders in use** (#351). The **Recorders** tile says, beside **Channels open**, the most
  calls recorded at once in the last 24 hours (**Peak, 24 h**): each minute's highest of `eng/recording`, from the
  history, so it spans restarts.

## [0.6.4] — 2026-12-05

A fix for P25 control channels next to a much stronger channel, which on fast radios (Airspy, SDRplay, HackRF at
3–10 MS/s) could decode nothing at all; RTL-SDRs gain from it too.

- **A weak control channel beside a strong one, on a fast radio** (#355). Every radio's channel filter had 4,097
  taps, sharp at an RTL-SDR's rate but 13 kHz from pass to stop at 10 MS/s. A weak P25 control channel whose
  neighbour 12.5 kHz away was 22–28 dB stronger got that neighbour 17 dB down, stronger than itself, and on an
  Airspy R2 at 10 MS/s decoded nothing. The filter now has twice the taps for each doubling of the rate above
  2.56 MS/s (16,385 at 10 MS/s), as sharp as at 2.4 MS/s; RTL-SDR rates are unchanged. And P25 control channels
  are opened 6 kHz wide, not 7, which decoded more at every tuning error tried. On jlutz33's capture, through the
  whole recorder: 0 messages from the weak site before, 2,183 good after, its calls followed, the other seven
  sites as they were. Radios above 2.56 MS/s show noise floors and levels per
  narrower FFT bin, so 3 dB (3–5 MS/s) or 6 dB (6–10 MS/s) lower than before; channel-to-floor figures, SNR and
  squelch are unchanged. About 4 % more CPU on those radios. `tool cc` and `tool p2` take `--cutoff`.

## [0.6.3] — 2026-12-04

**Upgrading: update Broadcastify, OpenMHz and Rdio Scanner.** A multi-site call now tells plugins its sites as
`copies` (SDK 0.22.0, below). With an uploader built on an earlier SDK, a call heard on several sites goes only to
the settings of the site its copy was kept from, so a site with an account of its own misses calls. Broadcastify
0.3.2, OpenMHz 0.2.2 and Rdio Scanner 0.1.14 are built for it: use **Update** on each plugin's card (Plugins
page). Other plugins need nothing.

New in this version: the recorder announces itself on the local network (Bonjour) and finds SoapyRemote radios
there, an Events page, why each call's copy was kept, a talkgroup's calls saved in the order they were said,
internet streams without false warnings or gaps, and P25 simulcast and voice-channel fixes.

- **A copy cut short by the next transmission is found to be a duplicate again** (#231). A site's copy was weighed
  against the saved one with every scrap of audio it heard, including the next talker's first frames as it ended on
  the next transmission, which `minTransmissionS` then left out of its call. Its saved audio was all inside the saved
  copy's, yet the scrap made it look like a transmission the other had missed, and both were saved. A copy is now
  weighed by the audio it's saved with. On a 13-site ARMER system on 0.6.2: 3 duplicate pairs in 14,000 calls, 2
  of them this.
- **Calls saved together go out in the order they were said.** A busy talkgroup's calls, held while another
  site's copies went on, were saved and sent to plugins best copy first, so Broadcastify Calls, which plays calls as
  they come, played a page's answer before the page: five calls on a dispatch talkgroup came out 1st, 5th, 4th,
  3rd, 2nd. They're still weighed best first, but now saved oldest first. The finish threads then kept them in that
  order only by chance (a short call was stored and sent while a longer one before it was still encoding), so now a
  talkgroup's calls are all finished by the same thread, and a call that ends before one begun ahead of it on its
  talkgroup (one that missed its terminator and ran on to its timeout) waits for it. On the same system about 1 call in 100 had been saved before
  an earlier call on its site and talkgroup.
- **SoapyRemote radios found on the network.** SoapyRemote servers announce themselves (`_soapy._tcp`); the
  recorder finds them as they appear and lists their radios in a SoapySDR source's **Device** list without a
  search, with the arguments that open them (the server, its driver and serial, over TCP). A **SoapyRemote**
  row shows each server and how many radios it offers, or why they can't be listed. **Find** now keeps the
  server in a remote radio's arguments too (it was left out).
- **Found on the local network.** While the built-in interface listens on more than this computer
  (`server.bind`), the recorder announces it over mDNS / Bonjour as a `_trunk-pro._tcp` service, so apps on the
  same network list it without an address typed in: by `server.name`, else the computer's name, and two
  recorders on one computer with one name as *name (2)*. Its TXT record says its install id, version, API
  version, whether it's HTTPS and the `server.hostname` a certificate is for. Setup → Access → Direct
  connections turns it off and names it. Not in a container.
- **P25 simulcast control channels and calls no longer lose frames to a weak carrier angle** (#342). Since 0.5.2
  (#251) the CQPSK receiver follows its carrier estimate across the quarter-turn edge whenever frames sync, which
  weak simulcast like #228's needs; but where the estimate only flickers across that edge from noise, it could end a
  quarter turn out until the transmission was over (a simulcast control channel in the regression corpus lost 45
  messages in 1.4 s, and calls lost frames). Phase 1 now runs a third CQPSK receiver, beside the plain and equalised
  ones, that follows only a steady angle, and keeps whichever decodes. While the modulation is being detected it
  starts only once CQPSK leads, and it shares the others' matched filter: nothing on a C4FM channel, about 7 % more
  CPU on a CQPSK one.

- **P25 voice channels take their control channel's modulation.** With `modulation: auto`, each voice channel
  detected for itself, running both kinds of receiver for its first ~7 s, longer than most calls. Now it runs only
  the kind its site's control channel was found to be, from the start of the call (a site's control and voice
  channels are modulated alike): on a C4FM site, the two CQPSK receivers no longer run on every call. Replaying
  the regression corpus took 38 % less CPU on a busy P25 site and 12 % on a multi-site one. Conventional channels
  still detect for themselves.

- **Short tones from the audio: low ones kept, speech left out; tones under 2 % apart are one.** A tone's first and
  last 20 ms readings, their window half on it, are left out of its frequency's steadiness as they were of its
  level's: on a tone near 340 Hz they are off by up to 1 %, and a 643 Hz page's A tone, steady to 0.1 %, was lost
  to its first. A tone under 0.3 s with a voice's pitch at ½, ⅓ or ¼ its frequency (within 30 dB of it, and a
  peak over the hiss) is a held harmonic of speech, not a tone: on saved P25 and DMR calls, nearly all of the short
  tones heard in the audio were. And tones from the audio less than 2 % apart are now one tone (an alert whose
  reading moved 1.8 % at 1 kHz was two); from tone frames, their 31.25 Hz step still decides.
- **A stream's pauses aren't gaps.** An internet stream's server sends its audio in bursts: a 16 kb/s scanner
  feed sends 0.7 s at a time, up to 1.6 s apart. Every pause of over 1 s was filled in with a second of silence
  (on a capture of one feed, 29 % more audio than came; a call could keep up to half a second of one as a hole),
  and its delivered rate, measured over 5 s, was off by up to 20 %, so it kept warning *Delivering 0.01 of 0.01
  MS/s*. Now a stream is filled in after 5 s of quiet and its rate is measured over 30 s. The warning and the RF
  page's card give a stream's rate in kS/s (*Delivering 7.01 of 8 kS/s*).
- **An RTL-SDR by its device index** (gofaster, #336/#337). A source can name its dongle by its place among those
  plugged in (`deviceIndex`, counted from 0, as Trunk Recorder's `rtl=0`, which an import now brings over) instead of
  its serial. Setup's **Dongle** list shows each dongle's index (*Index 1 ·*) and offers dongles with no serial, or
  another's, *(by index)* instead of greying them out, still saying the `rtl_eeprom` to run for a serial that stays
  put. `trunk-pro capture`, `survey` and `rolloff` take `--index N`; `trunk-pro devices` shows each index. A dongle
  with no serial that the app is recording from is shown as recording, not "in use by another program".
- **Several RTL-SDR sources on First available.** Each opened the first dongle in USB order, so the second failed
  ("RTL-SDR device or USB resource is busy"), and one could take a dongle another source names. Now each takes the
  first dongle no other source names, past those the sources on First available before it take, among those plugged
  in each time it opens, and one another program has open is passed over for the next. Setup's hint says which each
  takes (*Source 2 on First available takes Index 1*). The desktop app and the browser version alike.
- **Listen: signals on calls.** A call that carried one of its system's signals (a page, an alert tone) shows each
  by name on its row in Listen's calls and on the display. The filter box finds calls by a signal's name or ID, and
  **Signals only** (there once a system has signals) lists just the calls that carried one (#289).
- **Listen: find calls by radio.** The filter box over the Listen page's calls finds a call by a radio that talked
  on it too, by its ID as shown (an MDC1200 radio's in hex) or by its name or talker alias, as well as by talkgroup
  or what was decoded from it (#180). A radio typed whole (its ID) or by 3 or more letters of its name is looked up
  in the call store too, as its page on the dashboard asks: its stored calls are listed, and **Load older** goes on
  through them. A store without the **Radio call history** index says so, and the box finds the listed calls alone.
- **An Events page.** Every event the recorder keeps, newest first, filtered by Problems, by the page it's
  about (Radio system, Decode, RF, Plugins, Platform), by system and by words, and saved as CSV. Lately on the
  Overview opens it, and each Radio system page lists its own system's events. Events are still kept in memory
  (a restart starts over), but more of them: 1000, and 500 new talkgroups and radios apart, so a new system's
  thousands of radios can't push out its troubles.
- **A trouble that comes and goes is one row.** A start and its end (a control channel lost and back, a plugin's
  warning and ok, a problem and gone…) are one episode on the wire (`episode`, `sinceS`, `ends`, `times`), shown as
  one row with how long it lasted. One back within 15 minutes the same way goes on, counted: memory pressure or
  heat at its line all day is one row, ×40, not eighty. An interface keeps one start and one end per episode
  (docs/api).
- **Active calls stay put.** On a busy system the Radio system page's Active calls no longer shove the page around:
  newest first, each call keeping its place while it's on the air (recording ones are no longer sorted first), in
  a box that grows but doesn't shrink while shown, and scrolls past its cap. Its title counts them; **Recording
  only** leaves out those not recorded. Lost calls, Out of band and Encryption heard scroll the same way.
- **Pages with close tones, and long tones that waver, are found.** A Quick Call II page whose A and B are
  neighbours (140/141: 321.7 → 339.6 Hz, 18 Hz apart) was never a two-tone page: tones heard in the audio had to be
  25 Hz apart, a Phase 2 tone frame's step. From the audio they now need 2 % (Quick Call II's closest are 2.7 %).
  And a long tone was dropped when one of its 20 ms readings strayed past 0.6 % of its frequency, as a real
  encoder's tone now and then does: the longer the tone, the likelier (a page's 3 s B tone, DC Fire's 1010 Hz
  alerts). A tenth of them may now stray. `toneSteadyDb` is about the level only, and didn't help either.
- **Why a call's copy was kept, on the dashboard and in the call JSON.** Each call in the Listen list and on a
  talkgroup's page folds out its reception: % clean, signal, SNR, how it ended, the radio it came in on, and, for a
  call heard on several sites, a row per site's copy with its clean audio (what copies are ranked by), errors,
  levels, whether its site is preferred, and what became of it: kept because of **Most clean audio**, **Preferred
  site**, **Fewest errors** or **Heard first**, kept too for **Audio of its own**, or **Duplicate**. The call JSON's
  `sites` (ids and names) is replaced by `copies` with the same, per copy (SDK `CallCopy`, `CopyFate` among the
  fates). The engine judges every copy before any is told, so each saved copy lists them all.
- **Node health reports list every radio a site is heard on** (blantonl, #335). A site's `radios` had only its
  control channel's radio, so one whose voice channels reach beyond that radio, on a second SDR, left the second out
  (Broadcastify's Node Health page showed one of two). A site now says the radios its calls' copies were recorded
  on since recording started (`SiteScope::voice_sources`, in `status` and `totals`; counted with its other copy
  figures, the same radio each call's `copies[].source` names), and its report lists them too.
- **SDK 0.22.0** (`trunk-recorder-plugin`): `CallRecord::copies` (`CallCopy`) replaces `sites` (`SiteRef` is gone):
  a plugin that read `sites` reads each copy's `site_id` and `site`. `System::targets` already does, so uploaders
  sending a site's calls to an account of its own need only the bump. `CopyFate` and `Fates::copy`;
  `SiteScope::voice_sources`. A call from an older recorder reads with no copies.
- **A quiet Capacity Plus site is no longer taken for a failing one.** A DMR Capacity Plus or Hytera XPT rest
  channel, a DMR site whose kind isn't known yet, and an LTR repeater send only while there are calls. Their decode
  rate is now messages per second on the air (the new series `cc/onAirMs`): the log's check against
  `log.controlWarnRatePerS` and its `Control Channel Decode Rates:` summary, and the `underUsual` problem and the
  usual it compares with, judge them once they have been on the air 5 s, rather than reading quiet as decoding
  nothing. And a site that has decoded is no longer "Control channel lost" while it's quiet (an LTR site, still,
  after 30 s without its idle bursts); only when it keys up and nothing decodes, or never decoded at all. Control
  channels that always send are judged as before. Plugins' `decode_rate` and the dashboard's rate chart are
  unchanged: messages per second of the clock.
- **DMR counts a decoded embedded link control as a good block.** A failed one was already counted lost, so during
  calls a DMR site's share of blocks lost (the dashboard's, and its "poor control channel" problem) read worse than
  it was. The messages and calls decoded don't change; a site's lock light now also stays on through a call's
  link control.
- **A control channel's usual rate is its usual at this time of day.** The `underUsual` warning compared the last
  30 s with the average of the last day's quarter hours, busy and quiet alike, so a site that sends more while busy
  (a Capacity Plus rest channel carrying grants) could read "under its usual" in a quiet spell after activity. It now
  compares with the same quarter hour on earlier days (up to a week), starting from the dashboard's history: with the call
  store its last day, earlier runs' included, so a restart keeps it. Without the store (and in the browser build),
  a quarter hour has no usual until this run has measured it on an earlier day.

- **SDK 0.21.1** (`trunk-recorder-plugin` on crates.io): `Status::problems` with the SDK's `Problem`, `About` and
  `What`; `Hello::sources` / `Setup::sources` and `Setup::source(id)`; `SourceScope::id` and `title`;
  `VoiceReport::acelp`. Each is new on the wire and read as empty from an older recorder. Rust code that builds these
  structs field by field, without `..Default::default()`, needs the new fields.
- **Plugins are told what's wrong.** The `status` topic (every 5 s) carries `problems`: the list the dashboard
  shows and `GET /api/v1/problems` answers (sources, sites and systems while recording; the computer, its disks,
  folders and clock; the call store; the plugins), less those of systems and sites the plugin is off for. A plugin
  that alerts on the recorder's health (a control channel lost, a radio dropping samples, a disk filling) reads it
  from there, with no access token and no polling. The SDK has the types (`Problem`, `About`, `What`), now the
  recorder's own: `trunk_app::problems` judges into them. A kind a newer recorder adds reads as `Other`.
- **TETRA sites' node health reports are whole.** A TETRA site's report (Broadcastify's node health, and the
  dashboard) now has how much of its main carrier was decoded (`cc.airSym`, `cc.symbolRate` 18000: the control
  channel's "on air" share), the time without frame sync (`cc.syncLossSym`), the receiver's phase error
  (`cc.phaseErrDeg`), and its calls' voice frames (`voice.acelp`, SDK 0.21.1). The dashboard's coverage and the gain
  tuner's score now work for TETRA too.
- **The recorder's clock is checked against a TETRA cell's.** A cell that sends its network time
  (D-NWRK-BROADCAST) is now heard: the recorder's clock less it is `clock.systemOffsetMs` in node health reports, as
  a P25 system's SYNC_BCST time is. It counts in 2 s steps, so it is timed by when it steps: to about a quarter second.
- **Plugins know the radios by name.** `hello` (the SDK's `Setup`) carries `sources`, each radio as `totals` tells it
  (`SourceScope`), which now also has its `id` (what a problem about it and `GET /api/v1/problems` name it by) and its
  `title` as Setup shows it ("Source 2 (roof)"). `Setup::source(id)` finds one. A plugin telling of a radio's trouble
  names it as the user knows it.

## [0.6.2] — 2026-12-01

- **Decoding load holds steady again.** Since 0.6.0 it fell to 0 % every 5 s, and with several radios swung between
  them: each status took only the windows that had just closed, and natively one of those was the browser build's
  thread, which does nothing there. It's now the busiest thread's last window, every radio's, every time.

## [0.6.1] — 2026-12-01

- **The macOS command-line build runs again.** In 0.6.0 the `trunk-pro` in `trunk-pro-0.6.0-macos-universal.tar.gz`
  was killed the moment it started: it carried the app's signature, which doesn't hold outside the app. It's now
  signed and notarized on its own. The app (DMG) wasn't affected. If you update with a script that runs the new
  binary before swapping it in, it stayed on 0.5.3 and takes this one.
- **LTR reads its idle bursts and stays locked between them** (#321). An LTR site with no traffic sends only a short
  burst now and then; a lone word in one is believed when its carrier came up for it and went within half a second,
  and a site stays locked for 30 s between them (2 s elsewhere). Checked on the reporter's captures: every channel
  learned matches RadioReference.

## [0.6.0] — 2026-12-01

**Upgrading: update your plugins too.** What goes between the recorder and its plugins changed (SDK 0.19.0, below),
so a plugin built for 0.5.3 or earlier doesn't work with this version, and the plugins now listed don't work with
0.5.3. Every official plugin has a release for this version: after updating, use **Update** on each plugin's card
(Plugins page). From SDK 0.20.0 on, a plugin keeps working when a newer recorder adds names it doesn't know.

New in this version: TETRA trunked mode (#265), stopping one system without the others, auto squelch, lost calls
on the dashboard, one list of what's wrong (`GET /api/v1/problems`), and undo for changes that need a restart.

- **The SDK names TETRA (SDK 0.21.0, for #265).** `SystemKind::Tetra` (`tetra`), `VoiceMode::Tetra` (`tetra`),
  `Codec::Acelp` (`acelp`: 137 bits a frame, and 30 ms of audio where IMBE's and AMBE's are 20; `Codec::samples()`
  says how many at 8 kHz, 240 or 160), `NotRecorded::NoDecoder` (`noDecoder`, "No decoder": the codec a call's
  voice needs isn't set up, TETRA's without its tables) and `CallEnd::Released` (`released`: the control channel
  said the call is over, as TETRA's release does), so the recorder's TETRA (#278 and its second part) can tell
  plugins what it is. Nothing on the wire changes for what's there. A plugin on SDK 0.20 reads a TETRA system's kind
  as `Other`, its voice mode, a `noDecoder` reason and a `released` end as none, and passes over its `voice` messages (ACELP frames)
  with one warning. In a Rust plugin, a `match` with no wildcard on `SystemKind`, `VoiceMode`, `Codec` or
  `NotRecorded` or `CallEnd` needs the new arm, hence the minor version.
- **Tone detection keeps a tone that fades, and its steadiness is a setting per system** (from aknitt-rsos's #322).
  Tone detection kept a tone only if its level stayed within 6 dB, so a tone that faded or dipped was missed whole:
  on patched analog talkgroups, a QC2 page's A and B tones were lost in some transmissions, and on DC Fire's P25
  dispatch so was the long 1,010 Hz alert tone. The limit is now 12 dB by default, and Setup → Recording has **Tone
  steadiness, dB** (6–20; per system, like the audio levels) for trunked and conventional systems alike. On 6,000
  saved calls (P25 fire dispatch and AM airband), 12 dB found the alert tones 6 missed for one short false tone in
  speech, and 20 found nothing more. A system whose speech reads as tones can set 6, the limit before. See
  [Recording](docs/configuration/recording.md).
- **A plugin keeps working when a newer recorder names something it doesn't know (SDK 0.20.0).** The named types
  of SDK 0.19.0 were closed: a recorder that later added a system kind, a frame kind or a page format would have
  sent an older plugin messages it could not read at all, a `hello` among them. Now a name this build doesn't have
  reads as its type's `Other` (`SystemKind`, `FrameKind`, `TapData`, `PageFormat`, as `UnitWhat`, `Topic` and
  `ProductData` already did), an optional one (`reason`, `end_reason`, a tap chunk's `voice_mode`) as none, and a
  log line's level as `info`; the rest of the message is delivered. A message that still can't be read (a vocoder
  this build doesn't have) is passed over with one warning for its type of message, where every such line was
  logged, and the plugin carries on. In a Rust plugin, a `match` on `SystemKind`, `FrameKind`, `TapData` or
  `PageFormat` needs an `Other` arm, and 0.19.1's `CallEnd::known` / `NotRecorded::known` are the one `known`, for any such name. A plugin's
  own settings are still checked strictly (a log level that isn't one is refused). What a plugin tells the
  recorder (`Outcome`, `State`) is unchanged: a newer plugin's new answer still needs the recorder that knows it.
- **SDK 0.19.0: what a plugin changes.** The entries below marked SDK 0.19.0 change what goes between the recorder
  and a plugin, so a plugin built on 0.18 or older needs this recorder's SDK, and one built on 0.19 needs this
  recorder. In a Rust plugin: `Manifest.subscribe` holds `Topic`s (`Topic::CallConcluded`, `Topic::Tap(tap)`,
  `Topic::Product(kind)`) where it held the `topic::` string constants; a `unit` event is matched on `what:
  UnitWhat`; `Level::Warn` is `Level::Warning`; `SystemInfo.kind` and a site's `protocol` are `SystemKind`, a tap
  chunk's `voice_mode` is `Option<VoiceMode>`; `CallInfo.reason` is `NotRecorded` and `CallRecord.end_reason` is
  `Option<CallEnd>`; a call a service turned away is answered `Outcome::Declined`; and a plugin that wants the WAV
  lists `wav` in its manifest's `audio_formats`. A plugin in another language follows the same spellings in JSON.
  SDK 0.19.1: a call's `end_reason` or `reason` with no name in this version (a record or a plugin's saved queue
  written before these spellings, or a newer recorder's) is read as none rather than failing the whole call; the
  recorder's store reads its rows by the same rule.
- **Stop one system without stopping the others** (#268, from jschmall's #305). Before, a system's **Record** switch
  turned off while recording only took effect after a Stop and Start, which stops every system. Now, while
  recording, the switch (Setup's **Record**, or the new **Stop** / **Start** on its dashboard card) acts at once:
  its calls in progress end and are saved and the other systems keep recording, with no restart. Its card stays,
  reading **Not recording**, and raises no control-channel alerts or problems. **Start** has it hunt again. Its
  radios stay open; to free one, release it (0.5.3). A system that was off at Start still waits for the next Start
  (restart banner). See [Stopping one system](docs/guides/dashboard.md#stopping-one-system).
  - **API:** `setSystemEnabled` (`system`: a short name, `enabled`) flips the same switch;
    `status.systems[].enabled`.

- **A source's statistics go by its radio.** Its series were kept by its row (`src/<id>/…`), so moving a radio to
  another row, or putting another radio in it, mixed two radios' history. They go by the radio now: its kind and the
  serial it opened (`src/rtlsdr-00000200/…`), or a radio on the network's address without a login
  (`src/spyserver-pi.local:5555/…`, a SoapyRemote server's, a stream's host and path). A capture file, a radio that
  gives no serial, and radios that say the same serial (dongles left at `00000001`) go by their row's id (`src/<id>/…`),
  so no two share one. A radio on USB has its key once it opens; resumed onto another radio, it has that one's from
  then on, its series starting afresh. The recorder says each source's `key` and `device` in `status.sources[]`, and the
  dashboard reads its figures by it; `sourceDrops`, `sourceClipping`, `sourceQuiet` and `sourceRecovered` carry the
  radio as `device` (`kind`, `serial` or `address`) beside `source`; a plugin's `Totals.sources` lists a source once
  its key is known. `receiveOn`, `tuneGain`, `releaseRadio` / `resumeRadio`, `callDropped.source` and the problems
  list still name the row by its id. **What changes:** a running install's source history under `src/<id>/…` isn't
  carried over (each radio's starts afresh under its own key); a client reading `src/<id>/…` reads `status.sources[].key`.

- **An EDACS ProVoice transmission ends when its frames stop.** ProVoice sends no terminator, so with conversations
  off its calls ran on to the call timeout and never ended as `terminator`. Its channel now says a transmission is over
  once its frames have stopped for half a second, as an analog channel does when its squelch shuts. **What changes:**
  with `conversationMode` off, an EDACS ProVoice call ends then (`end_reason` `terminator`), not on the timeout.
- **The page writes a frequency one way.** The dashboard showed 4 decimals, Setup 5, the FCC license table 4, a
  channel table 5 with its zeros cut and the directory import its own; one helper (`formatMhz`, 5 decimals, as the
  log) shows them, and a frequency in a text field is written as the recorder writes one in a file (`mhzCell`, 4 to 6
  decimals). The roll-off profiler's frequency, an FCC license typed in and a RadioReference CSV are read as every other
  field is (`hzOf`: MHz, or Hz). **What changes:** the dashboard's frequencies have a fifth decimal.
- **A file name format is judged by one set of rules, the recorder's.** Setup's editor refused names Windows can't
  keep (`con`, a trailing dot or space, `:`), folders that go nowhere (`/` first or last, `//`, `..`) and unknown time
  codes, while the recorder checked only its tokens and braces, with its own list of them. The editor now reads a
  format through the recorder (`filename::parse`, by WebAssembly), and the recorder checks all of it. **What changes:**
  a hand-edited config whose format breaks one of those rules is told so at Start (as a warning, since it had it
  already) and an edit that brings one is refused; an unknown token is said `Unknown token {x}.` per token.
- **A call's products sidecar that can't be written is said, as its own files are.** The `.products.jsonl` beside a
  saved call was appended outside the recordings folder's writer, so a failure went unsaid. It goes through the folder
  now (`Folder::append`): logged, `folderUnwritable`, counted. A voice or control tape (`.sigmf`) writes through
  `trunk_app::files`, so its error says what failed and how to fix it.
- **EDACS writes frequencies as everything else does.** Its log lines and control channel messages said "857.0500
  MHz" where every other protocol says "857.05000 MHz": one helper (`trunk_core::mhz`) writes them all now. EDACS and
  LTR learn a channel from the air by one rule of votes (`Votes`). Nothing else changes.
- **A watched site's detail is one shape, whatever its protocol (`WatchedDetail`).** The Decode page's DMR, NXDN and
  LTR panels were a struct, a JSON shape, a type and a component each. Now `decodeDetail`'s `sites[].watched` is one
  shape (the site's `kind`, its `facts`, each frequency's `role`, `number`, `other` code and `calls`, the rest of its
  `channels`, `unknown` numbers, DMR's `sysCode`), drawn by one panel. **What changes:** `decodeDetail.sites[]` has
  `watched` in place of `dmr`, `nxdn` and `ltr` (an alternate interface reading those must follow), and an IQ
  capture's `trp:state` sites carry it as `watched` too.
- **A site lock for DMR Tier III and LTR-Net / Passport, and one table of what each kind of system is.** What a
  kind's sites state about themselves was written four ways (each control channel, Setup's lock, the site check, the
  Decode page), which disagreed: the recorder heard a DMR Tier III site's network and site and an LTR-Net site's
  number, but Setup offered no lock for either, and the Decode page showed a SmartNet or EDACS site P25's NAC and WACN.
  It's one list now (`identity::site_fields`), and the kind's table (`SystemKind::info`, written into
  `web/src/systemKinds.gen.ts`) carries it with Setup's name for the kind, whether it can be shared with the directory
  and how long a survey listens for it. **What changes:** Setup's **Site lock** offers network and site for DMR and site
  for LTR; a lock field a site never states (a Capacity Plus site's network, an LTR Standard site's number) is ignored,
  where an LTR Standard site locked by hand held its grants for ever. The Decode page shows each kind's own fields
  (NXDN's as SysID, Site, RAN). The site check of an LTR system no longer takes another kind's control channel on its
  frequency for its site (the survey can't decode LTR). The survey's `lookFor.type` is still the kind's name.
- **What a call's voice does to it is one rule, trunked or conventional (`CallManager::heard`).** Trunked calls and
  conventional ones each took their voice into the recording, named its talker, found its tone patterns and played it
  live their own way. **What changes:** an encrypted transmission of a trunked call that isn't decrypted is no longer
  played live (the `audio` topic, live listening), as a conventional call's wasn't: it isn't saved either.
- **A P25 control channel's coverage is one series, `cc/coverage`.** The share of its air decoded was worked out from
  `cc/airSym` by the gain tuner (over 4800 typed in) and again by the Decode page (over 48, as a %). The recorder now
  writes it once a second as `<site>/cc/coverage` (%, over the symbol rate its control channel says); the Decode page
  shows it and the tuner scores by it. **What changes:** the Decode page's coverage chart starts from this version's
  history (`airSym` stays, for what was stored before).
- **`GET /api/v1/problems`: what's wrong now, the dashboard's list.** An interface, the Trunk Monitor app or a status
  board can read the recorder's judgement (`{ problems }`: the recording's, then the computer's, the store's and the
  plugins'; listen access isn't told the plugins') instead of drawing its own lines through the series. New route; nothing
  else changes.
- **The call store's and the M4A encoder's problems are on the list, not only in the log.** A call store that couldn't
  be opened was said in the log and as an `error` message to each connection; its writer stopping, a batch of writes,
  the daily backup or retention failing, and calls to be kept as M4A with no encoder (or encoding off) were only log
  lines. Each is now a problem in `host` (`storeOff`, `writerStopped`, `writeFailed`, `backupFailed`, `retentionFailed`
  about the store; `noEncoder` about the computer), on the Computer page's light, and a `problem` / `problemGone` event
  as it comes and goes; the failures clear at the next success. **What changes:** a connection to a recorder whose
  store is off no longer gets the `error` message in its greeting: `host.problems` has `storeOff`.
- **What's wrong with the computer and the plugins is the recorder's judgement too, in each `host` message.** The
  Computer page and the lights judged memory (90% and 97%, the pressure stall, the OS's word), CPU over 90%, heat over
  80 °C, a Pi throttled, the hosts checked, a disk 10% and 5% from full and the RAM spool 25% and 10% from full in the
  page, while the recorder had its own lines for its events (a disk at 5% only, the spool's own) and none at all for
  the rest; a plugin's health (can't run, a service down, its own word, over 5% of calls failed) was the page's alone.
  The recorder now judges them all (`trunk_app::problems::host` and `plugin`): each `host` carries `problems`, about a
  folder, a disk, the computer, the clock or a plugin, which the dashboard shows. `diskLow`, `spoolLow` and
  `spoolRecovered` are the list's edges; memory, CPU, heat and a throttled Pi are events now, `problem` and
  `problemGone` (new `monitorEvent` kinds, carrying the problem). **What changes:** `diskLow` comes at 10% free too (as
  a warning; `bad` under 5%), the meters' zones are the recorder's lines (memory's were 85%/95%), a plugin's failed
  share is its last hour's (it was since start or this browser's Reset counts), and a RAM spool deleted while running
  is a warning for a day after (it was until this browser's Reset counts). A listen-only connection's `host` leaves out
  the plugins' problems, as it has no plugins list. `host` has a new field, `problems`.
- **What's wrong with a source, a site or a system is the recorder's judgement, sent to the page as one list.** The
  dashboard drew its own lines through the series to colour its lights (a source's drops, clipping over 0.5%, peaks at
  full scale, its frequency error over 2 ppm, its rate 5% off; a site's control lost, 10% and 30% of its messages lost,
  60% of its usual rate; a system's calls lost for want of a recorder or a band in the last 5 minutes), while the
  recorder drew some of them again for its events (clipping, drops, quiet) and never heard of the rest. The recorder
  now judges them all once (`trunk_app::problems`): each `stats` message carries `problems`, each `{ about, level,
  what, since }`, naming what it is about by id (a source's `id`, a site's or system's config `id`), its `kind` and
  figures, and `info` (a suggestion), `warning` or `error`. The dashboard's lights, cards and figures show that list and
  judge nothing, and the source events (`sourceDrops`, `sourceClipping`, `sourceQuiet`, `sourceRecovered`) and the control
  channel's (`controlLost`, `controlRegained`) are its edges. **What changes:** the gain tuner's verdict (no gain better
  than the one it has) is the recorder's now, so a radio it vouches for no longer raises `sourceQuiet` while the
  dashboard showed it fine; clipping and drops are judged over 10 s for events as for the lights (an event came on a
  single second's); a control channel's usual rate is this run's last day (it was the stored history's, so a fresh
  start has none for 90 minutes); a site's control channel figure is coloured by the recorder's problem. `stats` has a
  new field, `problems`; nothing else in the browser protocol changed. `web/src/problems.gen.ts` is written from the
  recorder's thresholds for what the page draws (the headroom meter's full scale).
- **A radio's read loop is one function, `sdr::pump`, and how long a radio may be silent has three names.** Eight
  drivers each wrote the same loop (stop, apply a retune or gain change, stop if the radio was released, read, note
  samples or check the silence), with eight constants for how long no samples is an error (2, 3 or 10 s). The loop is
  `sdr::pump`, which each driver gives its radio and its one read; the limits are `Silence::BLOCKS` (2 s: a USB radio's
  blocks come every few ms), `LINK` (3 s: a socket, a USRP) and `SLOW` (10 s: reads that wait seconds, a bladeRF, SoapySDR,
  an internet stream), each radio's what it was. SoapySDR's count of samples lost from its timestamps, the one that
  notices a driver whose times don't keep to its samples, moved to `sdr` as `Stamps`. Nothing a user sees changes.
- **What gain a source asks of its radio is one answer, `Source::gain()`.** A source's gain was read out of its
  settings at Start (each radio's configuration), again for a gain changed while recording, and once more by each of
  eight drivers to say what it had been asked at open (so "asked vs set" could be said); the rules for an RTL-SDR,
  a USRP and a bladeRF's AGC or dB, an Airspy's table or stages, a HackRF's stages and a SoapySDR radio's elements
  were each written three times. `Source::gain()` is the one, and the drivers no longer have `Radio::gain`: a radio is
  opened asked it (what its driver says it set it to goes with it), a live change is it, and a radio reopened after an
  error is asked the last gain it was set to. The gain types (`Gain`, `Stages`, `Preset`, `SoapyGain`) moved to the
  app's `gain` module with it. Nothing a user sees changes (a SoapySDR radio with an overall gain only, reopened after
  a gain was changed while recording, no longer reads its overall gain back at that open).
- **What a kind of source is, is one table, `SourceKind::info()`, written into the page.** A radio kind's name, which
  field names its radio, its sample rates, the one rate an RTL-SDR runs at dependably, its server's port, whether it
  has a gain and a crystal (a radio) or is a capture file or a stream, whether it is built in or needs a library,
  whether its ppm is whole and what SoapySDR calls it were each kept in the recorder (`kind_name`, `radio_id`'s numbers,
  `rates::of_kind`, `steady_max`, the label's prefixes, a list of names to read a `type` in any case) and again in the
  page (`SOURCE_KINDS`, the rate lists asked of the recorder, 2.4 MSPS and the two ports retyped in Setup). The recorder's
  table (`SourceInfo`) is now the one (the list of drivers SoapySDR has its own source for among them), and `web/src/sourceKinds.gen.ts` is written from it as the system kinds' is; the
  page keeps only its own copy (a new source, hints, how to install a library). A `type` of `"STREAM"` now reads in any
  case as the others do (it was missing from the list). Nothing else a user sees changes.
- **A source is its id, not its label.** A source's label ("RTL-SDR SN 200", what it opens) changed with its serial, an
  address or SoapySDR's arguments, and two on "the first found" shared one; yet its statistics series, events, saved
  AutoTune score, gain tuner and a system's `receiveOn` were all named by it, with a rule here to follow a relabelled
  source and another there to find the nth of a label. Each source now has an `id` (`SourceId`, as a site has), given
  when the config is read or saved, the same through every edit and move, never given again after the source is removed.
  `receiveOn`, source events (`source`), `status.sources[].id`, `tuneGain` and
  `releaseRadio` / `resumeRadio` and a lost call's `source` (`callDropped`) name a source by it; the label and title are only what it is shown as. A radio
  matched to the run's, a capture's receive-on and the tuner's keep need no label rule. **A running install:** a config
  that names sources by label in `receiveOn` is read as one that names them by id, and says so in the log; the
  statistics history of each source starts afresh (its series go by its radio now, not `src/<label>/…`: below), as does a saved
  AutoTune score (kept by id); a client that sent `tuneGain` or `releaseRadio` with a place in the list sends the source's `id`
  (the place `trunk-pro tune --source N` takes is still Setup's). SDK messages keep their wire format: a source's `key` in
  `Totals.sources` is its series' key.
- **A config comes in one way, whoever changes it; one that can't be saved still runs, and is said not to be kept.**
  Startup, the browser's `setConfig` and the recorder's own edits (a plugin or interface added or removed, a call sign
  heard, a gain tuned, Undo, a channel file linked) each did some of the same work: numbering new systems above those
  the call store keeps, re-reading channel files, following a relabelled source, checking the recording rules, how
  people sign in, the HTTPS files and the systems' names. They now all go through `accept`, then `commit_config`, which
  saves, tells every browser and applies it. A change that brings one of those problems is refused whoever makes it
  (a duplicate short name was only caught at Start; one the config already had, hand-edited, doesn't stop an edit that
  leaves it alone, and is warned of at startup). When the config file can't be written the new config runs all the same
  (it was already so for Setup's edits; the recorder's own edits put the old one back), and the failure is told: to the
  browser that set it, or, for the recorder's own edit, to every browser, with Setup's "failed" status, which a failed
  plugin or interface add or remove no longer set. The config is as it was when the recorder next starts.
  A channel file linked to a conventional system is re-read at any of these edits, not only the browser's.
- **"What applies without a restart" is one list, `Config::live_parts`.** The banner's "needs a restart" and its Undo
  each kept a hand list of what a run reads only when it starts (the radios' settings, the systems, the recording
  rules) and what applies while recording (plugins and their delays, sharing, call signs, a source's name); a change
  to one could leave the other behind. Both are now the same function: a config needs a restart when it isn't its own
  `live_parts` of the run, and Undo takes that. Nothing a user sees changes.
- **A topic is one type, `Topic` (SDK 0.19.0, breaking for Rust plugins; the names on the wire don't change).** The topic
  names were string constants in the SDK, hand-matched into the recorder's own flags, and typed again as strings for
  the interface's subscriptions (`unit` was defined twice). `Topic` (`Topic::CallConcluded`, `Topic::Tap(tap)`,
  `Topic::Product(kind)`) is what a manifest's `subscribe` holds (still the names in JSON; one that isn't ours is kept
  as `Topic::Other` and never sent), what `PluginTopics` is made from, and what the interface's `unit`, `voice` and `log` are
  named by. A product now goes only to the interfaces subscribed to topic `product` (the page holds it), as the others.
- **A plugin's "why" counts say when it gave no reason, and when they are the rest, as data (`pluginRuntime.reasons`).**
  A call result with no message was counted under the words "no reason given", and those past the eight kept apart
  under "other reasons", so a plugin that said exactly those words was counted with them. A reason is now `null`
  when none was given, `rest: true` for the others, and the page words both.
- **"Needs setting up" is the recorder's answer, not a second one in the page.** What a plugin is started with (its
  settings, the systems it's on for and their settings) was worked out in one place at start and again, in part, when
  its settings changed; and the page judged separately which required settings were empty. Both come from one
  `Launch` now, and the recorder says which required settings are empty (`pluginRuntime.needs`), recording or not,
  and again when a config change moves them; the page shows that. A plugin that is given its settings anew
  also says again that it isn't given decrypted calls, as it did at its first start.
- **No plugin is known by its id for the WAV it takes.** The recorder wrote the WAV beside an M4A for the plugin
  `upload-script` by its name, because its manifest asked for M4A alone. It goes by the manifest now (`audio_formats`
  with `wav`, as for any plugin), so upload-script's own manifest has to say `["m4a", "wav"]` (its next release
  does); until then it gets the WAV only when the user keeps WAVs.
- **A system's kind, a log level and a voice mode are one closed type each (SDK 0.19.0, breaking).** `SystemInfo.kind` and
  `status`' `protocol` are the SDK's `SystemKind` (`p25`, `smartnet`, `dmr`, `nxdn`, `edacs`, `ltr`, `conventional`),
  a `log` line's `level` and a plugin's `log` message's are one `Level` (`trace`, `debug`, `info`, `warning`, `error`,
  `fatal`; `warn` is still read, and a plugin's `warn` is now sent as `warning`), the recorder's own log levels are
  that type, and a tap chunk's `voice_mode` is `VoiceMode` (left out until known, as before). `status`' `protocol` is
  always present. In the recorder a system's licenses, kind and levels have one conversion each, and a call's
  `voice_mode` and a tap's come from the same names.
- **What a radio does is one event, `UnitEvent` with `what: UnitWhat` (SDK 0.19.0, breaking).** The `unit` topic's event had
  a free-text `kind`, a position was only a log line, an alias reached the browser and not plugins, a SmartNet
  emergency reached plugins and not the radio registry, and three filters decided which control messages count. One
  rule (`Message::unit_what`) makes the event once, and the `unit` topic (plugins and interfaces), the registry and
  the monitor's feed all have it. `kind` keeps its spelling and gains `private_call`, `position` (with `lat`, `lon`),
  `alias` (with `text`) and `other` (a kind a newer recorder tells), and an answer request or private call's
  `talkgroup` is the radio called, with no `alpha_tag`. A radio's emergency alarm refreshes a radio the registry
  knows. A group grant no longer registers or refreshes a radio there (its call's end does), and a message from radio
  0 is no event.
- **The archive knows who owes a report on a call.** It counted results down from the number of plugins a call
  went to, decided at plan time and again at dispatch; a plugin renewed or turned off for the system between, or a
  report from another plugin, could settle a call's files early or never. The call's takers are now decided once
  (their labels), the call is given to those alone, and a result from a plugin that doesn't owe one changes nothing;
  a taker the host can't give the call to after all reports it skipped at once.
- **A plugin is off for a system's calls by the system alone; the gate reads one `About` off every message.** The
  host built what a message is about by hand in ten places and tested "off for this system or site" in four. It is
  now `About::of(message)` and `Scope::off(system, site)`, read by ids. A concluded call used to be left out for a
  plugin off for every site that heard it; it follows its system like a call start, update and end, its audio,
  voice and taps, and `sitesOff` is for a site's unit events, status, totals and log lines. A message of a system
  the run doesn't have goes to no plugin.
- **Every message to a plugin names its system and site by id (SDK 0.19.0, breaking).** The plugin host found a system by its
  number or its name for some messages, and a log line named its system only in words. `log` lines now carry
  `system_id`, `site_id` and the call's `talkgroup` (`system` stays, to show), `tone_pattern` has `site_id`, a
  `totals` channel has `system_id`, and `audio` says `decrypted` as `voice` does. The host reads every scope off the
  ids; the `system` number is for display only, and a log line of a system the run doesn't have is still sent to no
  plugin.
- **A plugin's card counts calls the service turned away apart from calls skipped (SDK 0.19.0, breaking).** A service that
  answered and declined a call as it means to (it has it already, from another recorder) was reported `skipped`,
  the same as a call not for the plugin. `call.result` now has an `outcome` of `declined` (`Attempt::Declined`),
  counted as **Declined** on the plugin's card, in `plg/<id>/declined`, in the minute bars and in **Why declined**;
  it counts as done, as skipped does. A plugin's `state` is the SDK's `State` (which gains `off` and `starting`,
  the recorder's words for a plugin that isn't up) in the recorder, the `pluginHealth` event and the page.
- **Lost calls are on the dashboard.** A system's Radio page lists the calls it lost in the last 30 minutes (**Lost
  calls**: talkgroup, why, length, when), counts the recorded calls not kept by why in **Call outcomes** (**Not kept**),
  and names why a call on the air isn't recorded as the recorder does (**out of band**, **no recorder**). How a
  call ended is on its length in the Listen list and a talkgroup's calls. The names are the recorder's own, one
  table (`fates()` in the SDK).
- **A listen-only connection is no longer told where on the computer things are kept.** The `host` message's
  disks and folders carried their paths and mount points, what the system said of a folder (which names it) and
  Spotlight's note on the recordings folder to every connection; a View connection now gets the figures without them.
- **Every lost call is told the same way, and counted once.** A call whose files couldn't be written, or a
  data-only call nothing was decoded from, was half-reported: it reached the system's `notSaved` count and a
  `callDropped`, but a capture rule on `call.not_saved` never saw it, the log didn't say it, and its site's
  series didn't count it. Now the engine's lost calls and the platform's take one exit: a `call.not_saved`
  fact, a "Call not saved" log line, a `callDropped`, and one count by site (or channel) and reason, of which a
  system's `notSaved` and `notSaved/why/<why>` are the sum (a site's series now include `writeFailed`, `noData`
  and `noise` too).
- **Fixed: a call is saved only when its audio is.** A call whose .m4a failed and whose WAV fallback failed too
  was listed, announced as concluded and sent to plugins as saved. It is now lost (`writeFailed`, its JSON
  removed), and the concluded message, the history entry, `call.end`, the audio count and the plugins' copy
  wait for the audio to be on disk (so they follow an .m4a's encoding, a moment later than before).
- **Why a call wasn't recorded, wasn't kept, or ended is one spelling everywhere (SDK 0.19.0, breaking).** A call's
  `reason` (`CallInfo.reason`), its record's `end_reason`, a lost call's `why` and the series keys had two
  spellings (`unknown_tg` and `unknownTg`, `next_transmission` and `nextTransmission`). Each is now one typed
  enum in the SDK (`NotRecorded`, `NotSaved`, `CallEnd`, `CallLoss`) with one camelCase spelling: a call's
  `reason` is `unknownTg`, `noSource`, `noRecorder`; its `end_reason` `nextTransmission`, `tooLong`. The call
  store's detail keeps the new spelling, so the detail of a call stored before reads as none.
- **Setup's "Couldn't save" no longer goes by the wording of an error.** The browser took any error that began
  "Couldn't save" or "Couldn't delete" for a failed save, so a plugin folder that couldn't be deleted looked like
  an unsaved config. An error now says itself whether it is of a save (`save` on `error`). A license or call
  sign lookup that timed out also forgets its waiting entry.
- **The log says why a call wasn't saved.** Every "Call not saved" line said "no audio, or shorter than the
  minimum", encrypted and hiss-only calls included. It now gives the call's own reason: no audio, shorter than the
  minimum, encrypted, its files couldn't be written, nothing decoded from it (data only), or hiss or a whistle.
- **Fixed: a SoapySDR radio set by gain elements, and a SpyServer, report their gain at open.** A SoapySDR source
  with element gains (LNA, VGA) and no overall gain read back as having none, so nothing said what was asked and
  what was set; a SpyServer's gain step, clamped to the server's highest, was never reported. SoapySDR's gain
  elements are also remembered when the device doesn't list its sample rates, so the gain tuner has them.
- **Fixed: two radios with one label no longer swap a gain or a rule.** The gain tuner saved its result to the
  first source with the label, not the one it tuned, and a capture rule on a source event of a label it didn't
  know fired as if it were the first radio's.
- **Fixed: a survey for an LTR system keeps its type.** The list of types a survey accepted had no `ltr`, so one
  looked for an LTR system as if its type were unknown. The list is now the system kinds themselves.
- **Fixed: a link in the recordings folder can't lead out of it.** Serving a call's file checked the path's parts
  but followed a symbolic link out of the folder; it, an interface's files and its screenshots now go through
  one check that resolves the path first and refuses what ends outside the folder.
- **Fixed: an app's sign-in sent over plain HTTP to an HTTPS port is refused too.** The refusal covered
  `/api/login` and the passkey routes, but `POST /api/app/token` (an app's code and verifier), `/api/app/approve`,
  `/api/app/revoke` and Cloudflare Access's token header got a redirect, so they crossed the network readable
  and were sent again over HTTPS. One rule (`access::carries_credential`) now says what is a credential.
- **Fixed: a View connection no longer learns where the recorder can be reached or where its store is.** The
  `host` message carried the recorder's bind address and every LAN, tailnet and tunnel URL to every connection;
  they are now a `reach` message of their own, sent to control access alone (Setup → Access reads it from there),
  and `GET /api/v1/storage` leaves out `path` for a caller with listen access.
- **Fixed: a product held for a delay no longer counts as a held call.** A plugin delayed for a system that only
  takes products (a transcript, say) held its product as if it were the call, so when the product was dropped the
  call's files could be settled before the plugins that really owed a result had reported.
- **Fixed: a plugin taking `log` is no longer sent lines of a system or site it is off or delayed for.** A line about
  a site with a name of its own ("dcfd/south") matched no system, so it arrived at once and whatever the plugin's
  scope said. Log lines now carry the system's and site's ids, and one about a system the run doesn't have is sent
  to no plugin. Tone patterns go by their system's id too.
- **The dashboard's files are sent gzipped, and kept by the browser.** Nothing was compressed or cached before, so
  every visit fetched every file whole: the WebAssembly the settings run on alone is about 4.8 MB, about 38 s at
  1 Mbit/s. Now a browser that takes gzip gets text, scripts and the WebAssembly gzipped (about 1.7 MB for that one),
  each compressed once, when first asked for. The files under `assets/`, named by their contents, are kept for a year
  (`immutable`); index.html, which names them, is checked again each time (`no-cache`), and its ETag answered
  304 Not Modified while it hasn't changed. See [Remote access](docs/guides/remote-access.md#reaching-it-from-another-computer).
- **Docs: the store's own write settings, on the Pi page.** "Saving the SD card" now names Setup → Data's **Writes:
  Low-write**, **Radio call history** and **Write every, s**, with what each gives up and the store's own figures for
  a busy system on a Pi's eMMC (1.6 GB a day standard, 0.8 without the radio index, 0.4 low-write). They're bytes
  written: how long a card lasts wasn't measured. See [Saving the SD card](docs/install/raspberry-pi.md#saving-the-sd-card).
- **Docs: what pre-roll costs in memory.** Each radio keeps `prerollS` of its samples (0.3 s at least) whatever it
  records; the settings page and the Pi page now say so. At 2.4 MS/s, 0.3 s used about 17 MiB less than the default
  1 s per radio (measured on a Pi 4 and a PC). Trunked calls then start with less of the air from before their grant;
  conventional calls keep their 0.3 s. See [Recording](docs/configuration/recording.md#recording-keys).
- **Docs: don't expose the web interface to the internet** (#290). A new page, [Keeping the recorder
  safe](docs/guides/security.md), says what anyone who reaches the interface can do while signing in is off, and what
  to do instead: keep it on this computer or your network (`server.bind`, a Docker port published on `127.0.0.1`),
  and for remote use go through a VPN, an SSH tunnel, or a reverse proxy with authentication and HTTPS. The README,
  Getting started, Installing and the Docker page point to it.
- **Dropped samples are counted by kind, beside how decoding keeps up.** A radio losing samples said so in one of
  two ways, neither of which told a slow USB bus from a slow computer: the RF page's **Dropped** counted everything
  together, and samples nobody reported were logged as "lost without its driver saying so — the USB bus or the
  computer couldn't keep up". Now:
  - Each radio's drops are counted by kind: **Driver** (reported by its driver: its buffers
    overflowed or USB transfers failed), **Queue full** (the queue to its decoder had no room: decoding fell behind)
    and **Unreported** (reported by nobody, found as the radio's sample clock fell behind the computer's: often USB
    or a busy computer). The RF page shows them under **Dropped**, the status sends them as `lost`
    (`{ driver, queue, unreported }`, beside the total `dropped`), and the stats keep them by the minute
    (`<source>/dropped/driver`, `…/queue`, `…/unreported`), so a past hour can be looked at.
  - Beside them, **Decoding** is the share of the time the radio's decoding thread was busy (near 100 % it can't
    keep up), **Queue** its queue to the decoder at its fullest (each block now says how many were queued as it went
    in), and **Waited** the longest a block took from the driver to the decoder (`decodingPct`, `queuePct`,
    `waitedMs`).
  - A minute that lost samples is summed up in the log once, by kind, with those figures and what the biggest share
    most likely points at; so is a minute that lost nothing but came close (decoding busy 80 % of the time or more, or
    the queue half full or more). That summary is the one loss message: a shortfall nobody reported is no longer
    logged as it's found (every few seconds, for the report this came from).
  - **Decoding load** on the Overview (and the status's `load`) is now the busiest decoding thread's share of the
    last few seconds, the same figure as that radio's **Decoding**; it was the busiest thread's average since Start.
    The Airspy's real-to-IQ conversion, done on its decoding thread, counts in it.
  See [Dropped samples](docs/troubleshooting.md#dropped-samples).
- **Undo a change that needs a restart.** While recording, the "Change requires restart" banner has **Undo
  changes** beside **Restart** (#300, from robertlynch3's #301). It puts back what a recording reads only at Start
  (sources, systems, conventional channels, recording settings) as this one started with them, so no restart is
  needed. Changes that apply while recording stay: plugin settings, sharing, a source's name, the rest of the config.
  The recorder does it (`undoRestart`), so it works from any browser, after a reload, and in the browser version.
- **A weak DCS code still reads.** A DCS word is Golay-coded; the detector read it through one wrong bit, now two,
  so a fading carrier's code is still found (in a noise test, 78 of 112 codes read where 15 did before). Golay
  corrects three, but then a steady 192.8 Hz CTCSS tone reads as a DCS code too. (PR #288 by devicenull.)

- **Auto squelch, and hiss isn't saved.** A conventional channel opened on noise recorded hiss (a squelch opened by
  the band, or by a carrier too far off to hear), and two transmitters on one frequency a whistle: near DCA, 11 of
  14 airband calls at the default squelch, and raising it barely helped, since what opens an AM channel (its
  carrier's line) and a call's SNR don't line up. Now:
  - Each analog call is judged as it ends: speech moves its level (10 dB and more; 5 dB and more even weak under
    hiss), hiss and a whistle hold one. One that held a steady sound isn't saved (`noise` among the calls not
    saved, and in `callDropped`), unless **Hiss and whistles** (`keepNoiseCalls`) is on or the system is **Data
    only**. Tones the recorder names (a two-tone page, MDC, DTMF) count as content, and so does one long tone on FM
    (an alert); on AM it's a whistle.
  - Each conventional channel, analog or digital, learns its squelch (`autoSquelch`, on by default): from how
    strong each opening came in and whether it carried speech (digital: decoded anything), it sits where it would
    let in the fewest empty openings for the fewest real ones lost, a real one lost counting five times. It waits
    for 3 real openings, weighs the last hour, never goes under the system's **Squelch, dB** nor 30 dB over it,
    and now and then (at most every 30 s) lets one under it in to check, so aircraft far and near, or a quiet
    night, bring it back down. The **Decode** page shows each channel's squelch, **auto** when learned; **Auto
    squelch** in a system's panel turns it off.
- **Fixed: calls recorded while the recorder was off are found again with a file name format.** Each start looks
  through the last two days' folders for calls recorded while it was off (a restart, an update), but it looked in
  the default layout's `<shortName>/<year>/<month>/<day>` only. With a `filenameFormat` (the config's or a
  system's), the log said "none of the last two days' … folders are there" and those calls stayed out of the call
  store. Now it looks in the folders the format makes for a day (for each site when it names `{site}`). A format
  that puts talkgroups or the hour above the day has no one folder for it: those calls are still indexed as they're
  recorded, but not looked for at a start.
- **Security fixes** (reported in #290):
  - **Bound to every address, the recorder answers only to its own network's names.** Bound to `0.0.0.0` (as the
    Docker image is), it answered a request under any `Host`, the request DNS rebinding makes. Now the `Host` must
    be an address, a name with no dot, a name in a local network's domain (`.local`, `.home.arpa`, `.internal`,
    `.lan`, `.localdomain`) or a tailnet's (`.ts.net`), the name in `server.hostname`, the host of a
    `server.allowedOrigins` entry, or a name Setup → **Access** found a route by (the tailnet's, Tailscale Serve's, a
    Cloudflare Tunnel's): every route it shows is answered. **Reached by another name in a public domain**
    (`radio.example.com`)? Put it in `server.hostname`. See
    [Why a page gets "Refused"](docs/guides/remote-access.md#why-a-page-gets-refused).
  - **The API example pages escape everything the recorder sends.** `scanner.html`, `wall.html` and
    `talkgroup.html` put some fields (numbers and a call's state among them) into the page unescaped.
  - **A directory import takes only what its dialog shows.** Adding a system from a directory bundle (or a new site
    to one) took the bundle's other settings too: plugins' settings, sharing, keys, recording rules, radios, settings
    this version doesn't know. Now it takes the radio description only: name, type, licenses, directory link, and
    each site's channels and identity. The dialog links the bundle's source only when it's an `http(s)` address.
- **Intel/AMD CPUs with AVX2 take AVX2 copies of a few hot loops, in the same download.** The Airspy's real-to-IQ
  conversion, the channelizer's 8-bit (RTL-SDR) input, the CQPSK and C4FM receivers' filters and the HackRF's input
  are also compiled for AVX2 and FMA, used on a CPU that has them (as rustfft already does for its FFTs). They're
  meant to give the same results, bit for bit, and did in the tests and replays that compare the two. Measured CPU
  time on a Ryzen 9 9950X: 18 % less for an Airspy's real-to-IQ conversion, 5–9 % less for replaying 8-bit P25
  captures at 2.4 and 10 MS/s, and about 2 % less for six P25 channels from float I/Q at 10 MS/s. On an Airspy
  recorder on an Intel Core i5-7260U it made no measurable difference to CPU use. Other CPUs run the portable code as
  before; `TRUNK_PRO_SIMD=portable` chooses it on any CPU. See
  [Environment variables](docs/command-line.md#environment-variables).
- **The P25, DMR and NXDN multi-symbol detector has an AVX2 copy too.** Chosen once per block, on the same CPUs and
  with the same `TRUNK_PRO_SIMD=portable` as the loops above, and meant to give the same results, bit for bit (a test
  and replays compare the two). On the AVX2 path, replaying P25 takes about 7 % fewer instructions and NXDN about 5 %
  fewer. The portable detector does the same as before; the replays it runs in stay within 0.006 % of their
  instructions.
- **Fixed: DMR Tier III grants and channel announcements are taken only when they check.** A grant with absolute
  channel parameters and a C_BCAST channel announcement come as a multi-block message (MBC), whose last block was
  taken on its BPTC alone: one the BPTC corrected wrongly could send a call to the wrong frequency or teach a wrong
  channel, and a header could be paired with another message's block. Now the last block's CRC (ETSI TS 102 361-1
  §7.4) must pass and none of the blocks may be lost (a keyed system, whose CRCs never check, is as before).
- **Fixed: P25 Phase 2 protected MAC messages aren't read.** A voice channel's MAC PDU with its protected bit set
  (its contents encrypted, TIA-102.BBAD-A §4.3) was read as if clear: one could start a transmission with a
  made-up cipher, talker and talkgroup, or name talkers, aliases and positions nobody sent. Now its contents are
  discarded, as a protected TSBK's already were; its clear header still counts (hangtime still ends a call).
- **Fixed: the interface listens on IPv6 with `--bind ::`.** An IPv6 address without brackets (`::`, `::1`), as
  `--bind` or `server.bind`, stopped the recorder at start ("bind address: invalid socket address syntax"); only
  `[::]` was taken. Now both are: `::` is every address (IPv4's too where the system lets an IPv6 socket take IPv4,
  as Linux and macOS do by default), `::1` this computer.
- **An Airspy's real-to-IQ conversion takes less CPU.** Its half-band filter went over each block of samples once
  per tap, 20 times; it now sums a group of outputs at a time over all the taps, one pass over the samples. Each
  output is the same arithmetic in the same order, so the IQ is the same, bit for bit (new tests check it against the
  old loop). The group's size is per code path, the one that took the least CPU where measured: 64 outputs in the
  AVX2 copy and on 64-bit ARM, 16 in x86-64's portable code (and elsewhere). The conversion's CPU time, against the
  code before: 15 % less with AVX2 and 17 % less in the portable code on an AMD Ryzen 9 9950X, 26 % less on an Apple
  M4 Max. Other radios don't use it.
- **Fixed: switching a setting's alternative and back brings its settings back** (#261). On **Setup**, picking
  another alternative dropped the settings only the one left used: a radio's **Kind** (an RTL-SDR made an Airspy lost
  its serial, gain, rate, ppm and address), a conventional channel's **Mode** (FM to AM and back lost its tone and
  bandwidth), and an RTL-SDR's **Connection** (USB and back to rtl_tcp lost its address). Now each keeps what it had
  on each alternative while the page is open (in the browser only), and picking one back restores it. An
  alternative it hasn't had starts as before. They are forgotten with the radio or channel, when the page is
  reloaded, and when the config changes elsewhere.
- **TETRA decoding tools** (the first part of TETRA trunked mode). `trunk-pro tool tetrascan` lists the TETRA carriers in
  a capture with their cells, `tool tetra` prints one carrier's cell, system information and calls (`--speech`: its
  speech frames, which `tool revoice` plays). The speech codec (ACELP, a port of mbelib-neo's decoder) needs two tables from ETSI's
  EN 300 395-2 archive, which don't come with the app: `--tetra-codec` takes the archive. Recording TETRA systems comes
  in a later change. See [Command line](docs/command-line.md#tool-tetrascan-and-tetra).
- **TETRA trunked mode sites** (the second part of TETRA; the first is its decoding tools). A system `type` of its own
  (`tetra`): the control channel, and voice on all four slots of a carrier, the control channel's own among them. A site
  tuned to one of a cell's other carriers moves to its main carrier when a source covers it, and says so when none does.
  A call that late entry names is recorded under its group, not the talker. Neighbouring cells show on the Decode page,
  with **Add**. Find my system finds TETRA carriers and adds them. The speech codec needs ETSI's EN 300 395-2 archive
  (V1.3.3, `en_30039502v010303p0.zip`), which doesn't come with the app: put it in a `tetra-codec` folder beside the
  config; a TETRA system's card in Setup says whether it's found, and calls are recorded from when it is, without a
  restart. Without it calls are followed, and not recorded for a new reason, `noDecoder`. A call ends when the control
  channel releases it (`end_reason` `released`), and, with conversations off, a transmission when its slot stops
  carrying it (`terminator`). See [TETRA](docs/guides/tetra.md).
  - Four slots a channel (`SLOTS`), and frames as long as the codec's (ACELP's are 30 ms).
  - A channel may be wider than its source's others (`Channelizer::add_wide_head`, `ChannelWidth`): they stay as they were.
  - Find my system's candidates carry `tetra: { mainHz }`; `tool revoice` plays TETRA's frames (`.jsonl`, or `.chd`).

## [0.5.3] — 2026-11-28

- **Release a radio while recording, to swap or look at it.** Before, working on one radio meant **Stop**, which
  stops every system. Now, while recording, **Release** on a radio's card (RF page) closes it and the other radios
  keep recording. The card lists what's on it (its sites' control channels, the voice channels it has opened),
  shows **Released**, and its sites show idle **Radio released** rather than a red light (and raise no
  **Control lost** event); a gain tune of it stops. **Resume** opens it again
  at the centre and gain it had (a replacement needs the same serial, or a blank one in its source). It isn't
  saved: Stop or the next Start opens it again. See [Releasing a radio](docs/guides/dashboard.md#releasing-a-radio).
  - **API:** `releaseRadio` / `resumeRadio` (`source`: its `index` in `status.sources`); `status.sources[].released`;
    the `releaseRadio` capability.
- **What plugins make of a call is kept with it** (#283): transcripts, decoded pages, ACARS messages. A plugin
  sends a product of a call (`call.product`); the recorder keeps it in the call store, beside the call's JSON as
  `<call>.products.jsonl`, and in the call wherever it's listed, and passes it to interfaces (`product`) and to other
  plugins (`product.<kind>`). The Listen page and the Radio page's calls show them under the call, and the Listen
  filter searches their text. Products go when their call does. See [Products](docs/developer/plugins/events.md#products).
  - **Data only** (Setup → Archive, `recording.dataOnly`, per system): for channels that carry data, not voice. A
    call is kept only if a plugin decoded something from it, and then without its audio; one nothing was decoded
    from isn't saved (`noData`).
  - **The `am.envelope` tap**: the AM detector's output before the voice filters, for data decoders (ACARS).
  - New plugins for both: Pager (POCSAG and FLEX, on `fm.discriminator`) and ACARS (on `am.envelope`).
  - **To plugins** (SDK 0.18.0, additive): `Host::product` with `Product::of` (a concluded call, by transmission
    id), `Product::of_call` (one concluded long ago, with its path) and `Product::live` (a running call, by the tap
    chunk's `call_id`); the kinds `Transcript`, `Page`, `AcarsMessage`, or any other kept as JSON; `Plugin::product`
    for the `product.<kind>` and `product` topics; `Tap::AmEnvelope`; `StoredCall.products` in a calls page;
    `testing::Output::products`.

- **LTR, LTR-Net and Passport** (#267, thanks @ishelly404): a trunked system of `"type": "ltr"` (Setup: **LTR /
  LTR-Net / Passport**). List every repeater as the site's frequencies; each is watched for the 300 baud status
  words under its voice, and a call is recorded, as analog FM, on the repeater its words name. Which of the three a
  site is comes from its words. Each repeater's LCN comes from `lcnTableHz`, or is learned from its own idle bursts.
  LTR talkgroups A-HH-GGG are numbered AHHGGG (1-05-123 is `105123`); Passport talkgroups are their number. The
  Decode page lists each repeater with its LCN and call. Written from the documented formats, and not heard on a
  real system yet: captures are welcome. See [LTR](docs/configuration/systems.md#ltr).
  - **To plugins**: a call's `system_type` (and a system's `kind`) may be `"ltr"`.
- **Every lost call says why.** A call recorded and then not kept, or followed and never recorded for want of a radio,
  now comes to interfaces as a `callDropped` message, once, as the recorder decides: its talkgroup, frequency, times,
  `stage` (`notSaved` or `notRecorded`) and `why` (`silent`, `short`, `encrypted`, `writeFailed`; `noSource`,
  `noRecorder`), with the signal, noise and voice frames it had, and a failed write's error. A connection's greeting
  brings the last 30 minutes of them (`history.dropped`). `notSaved` now has a series per reason beside it
  (`sys/<short>/notSaved/why/<why>`, and per site and channel), and a call whose files couldn't be written now counts
  as not saved (it was counted as saved). A recorded call whose voice turned out encrypted is now `encrypted` rather
  than `silent`, in capture rules' `call.not_saved` too.

- **A USRP that sends nothing is noticed.** A read that came back at once with no samples and no error counted as
  samples, so a USRP doing that forever was never given up on and reopened: it went quiet without a word. Now every
  radio's read loop asks one question, how long since its last samples (`Silence`), whatever its reads without any
  came back as, and gives up past its limit as before (RTL-SDR, HackRF and Airspy 2 s, rtl_tcp, SpyServer and USRP
  3 s, bladeRF and SoapySDR 10 s). A HackRF read that returns no samples without timing out counts toward that too.

- **A radio behind SoapyRemote streams.** SoapyRemote's server sends from the moment the stream is set up, before
  the radio starts, so a remote Airspy's first reads return 0 samples. A read of 0 was taken as success: the
  stream ended without a word and was opened again at once, which made a new backlog of empty reads, about 8
  times a second, and no samples ever arrived. A read of 0 is now "nothing yet": the reads go on (the log says
  so once), samples arrive on the first open. A SoapySDR radio is given up on (and reopened after the usual
  back-off) after 10 s without a sample, whether its reads time out or come back empty; it was 3 s of timeouts.

- **A P25 site set to `fsk4` reads "C4FM"** (#274, thanks @kevinb361). The modulation shown on the Overview and Decode
  pages counted frames by each receiver's place in the bank, the first two as CQPSK, so a `fsk4` site, whose only
  receiver is C4FM, read "CQPSK" (and the Decode page went to show a CQPSK phase error rather than its eye opening).
  Which kind of receiver carries a signal is now one rule, the receiver bank's, for the Overview, the Decode page, a
  call's frequency error and the survey: the kind detected, or, with both running, the one decoding with fewer
  corrections (frame counts can't tell: the CQPSK receiver decodes clean C4FM about as well), or a site's only kind.

- **`trunk-pro tune` tunes a SoapySDR radio stage by stage, an Airspy through SoapySDR along libairspy's table.**
  It could only move a SoapySDR radio's overall gain, refused one without it, and, with gain stages set, each
  trial was undone at once (the stages are set again after the overall gain). An Airspy through SoapySDR (here or
  behind SoapyRemote: `driver=airspy` or `remote:driver=airspy`) is now searched as an Airspy is, along the
  linearity table (or `--mode sensitivity` / `manual`), each step set as SoapyAirspy's LNA, MIX and VGA elements
  with the values libairspy uses, and never along the overall gain, which SoapySDR fills front first (31 is LNA 15,
  MIX 15, VGA 1; over 45 all the same). Another SoapySDR radio is searched by the gain elements it reports when
  opened, one axis per element by the name its driver gave it (MIXER, TIA, IFGR …), the front first, an AMP never
  set higher than it is. Each trial carries the radio's whole gain, so the setting it had puts every element back
  exactly; a radio with no overall gain and an element the search moves left unset isn't tuned (it couldn't be put
  back), and says which to set. Gain stages also change live from Setup now, as the overall gain did.
- **The gain tuner scores a multi-site system site by site.** A system the radio receives at several sites had its
  sites' control channels added together: P25 coverage summed past 100 % and counted as 100, so one site decoding in
  full hid another decoding half, often the very site the gain is tuned for. Each site is now scored on its own and
  the system's control channel is their average with the weakest site counted twice, as the weakest system is
  across systems; the SNR tie-break is the weakest site's. `trunk-pro tune` and the Tune gain report show each
  site's figures under its system (`county · North`).

- **A source is called as Setup calls it, with its kind; the waterfall's labels don't pile up** (#276, thanks
  @kevinb361). The dashboard named a source by its label, a SoapySDR source's whole device arguments
  (`SoapySDR driver=remote,remote=tcp://…`), which crowded the Decode page's Frequencies table and the RF cards. It
  now calls it by its title and kind ("Source 2 (roof) · SoapySDR", "Source 3 · RTL-SDR"), the label on hover: on the
  RF cards and their waterfalls, the band overview, the Frequencies and Out of band tables, the band-edge hint and the
  RF page's light. Source events (`sourceDrops`, `sourceClipping`, `sourceQuiet`, `sourceRecovered`) now carry the
  source's `title` when it happened, which the Lately feed shows, so an event about a source since changed or removed
  still says which it was. On the waterfall, site names that would print over each other stack to a second row (a
  third that fits in neither shares the row that frees first); an adjacent site's address is no longer printed on the
  trace or the band overview (its line stays, and the readout names any line under the pointer); and calls are tagged
  on a row of their own below the sites, fading after a few seconds.

- **A plugin's settings restart that plugin alone.** While recording, changing a plugin's settings (its own, a
  system's or site's, the systems and sites it's on for, Share decrypted calls) used to restart every plugin; now
  only that one restarts, the others carry on. It finishes what it was already sent and starts again at once with the
  new settings, while what comes meanwhile waits for it. Turning a plugin on or off, a copy more or fewer, or the M4A
  settings still restart them all.
- **One To do list for everything waiting on you** (from #264, thanks @jlutz33). Setup's list (it was *Finish the
  import*) now also has plugin changes held until **Apply**, each with **Show**, **Apply** and **Discard**, and
  **Apply all** (one save, so each plugin restarts once), and **Restart to apply** when a change waits for the next
  Start (the banner it replaces). Each Setup tab counts what's on it, and a pill at the bottom of every page says how
  many (*3 to do*) with **Show** for each in turn. **Show** also opens a folded site section it's in.

- **Setup → Plugins folds each plugin into a card** (#263, thanks @jschmall), like the Systems,
  Conventional and Radios tabs: a chevron, **Expand all** / **Collapse all**, open only when there's
  one. The folded head keeps the **On/Off** switch and the plugin's state.
- **Find my system scans ranges of your own** (#258, thanks @drfruct). Under the bands, **Other ranges, MHz** takes
  ranges such as `420-450, 433.05-434.79`, scanned beside the bands ticked; each end is read as every frequency field
  reads one (MHz under 10 000, else Hz). Setup and the setup guide share the one picker, and remember the bands and
  ranges a scan last started with. On the command line: `--ranges 420-450,433.05-434.79`; to the recorder,
  `surveyStart`'s `ranges` (`[{ loHz, hiHz }]`). Each band reported (`progress.band`, a candidate's `band`, and so
  `band` in `trunk-pro survey`'s `found` lines) is now `{ id, loHz, hiHz }` rather than the band's id, `id` null for a
  range of one's own, and the `survey` message no longer repeats the `bands` it was asked for.

- **Removing asks first, and Cancel is the default** (#266, thanks @gofaster). Remove on a radio in Setup → Radios
  deleted it at once; it now asks. Every question before something is done (removing a radio, site, system, user,
  token, passkey or the proxy, uninstalling a plugin or interface, deleting data or an IQ capture, joining systems,
  quitting while recording) is now the app's own dialog with **Cancel** focused, so Enter, Escape or a click outside
  does nothing. The browser's own box, which these used before, defaulted to OK.

- **Docs: the log on Raspberry Pi OS** (#256, thanks @jjc-wx). Its journal is in RAM only, so `journalctl --user -u
  trunk-pro` finds nothing; the Pi guide and Troubleshooting now give `journalctl --user-unit trunk-pro -f`, and how to
  see the log in colour.
- **A system added after restoring an older config gets an id of its own.** `nextSystemId` stayed above the ids in
  the config, not those in the call store: a config restored from before a system was removed gave the next new
  system the removed one's id, and that system's calls, talkgroup and radio names, registry and history showed as
  the new one's (#280, thanks @jlutz33). New systems are now numbered above every system the call store keeps data
  for, as the config becomes the one running: at the start (a system the file had no id for yet included; it says so
  in the log, and saves the config) and whenever the config is saved. The ids systems already had stay.

- **Each system keeps its own control channel log** (#279, thanks @jlutz33). A system's log, open on its Radio
  system page, got every system's control messages and kept the newest 2,000 lines of them all, so a busy system's
  pushed out a quiet one's within seconds: its log showed a few lines, which then disappeared. The page now
  subscribes to its system's lines alone (topic `log:<shortName>`; `log` still has every system's), so the recorder
  makes lines only for systems someone shows, and the interface keeps each system's newest 2,000 apart.


## [0.5.2] — 2026-11-26

- **Reset counts** (#262). The totals since Start (a radio's dropped samples and errors, calls, a plugin's sent, skipped,
  failed and restarts, the RAM spool's overflows) can be counted from now: **Reset counts** in the top bar, and
  they read **Since 14:05** in place of **Since start**. It's this browser's alone: the recorder, its history and
  everyone else's view are as they were, and **✕** goes back. See
  [Reset counts](docs/guides/dashboard.md#reset-counts).
- **A plugin's card says why calls failed and were skipped.** A Broadcastify node on a site another node already
  uploads showed Sent 0, Skipped 466, **Failed 0, none tried yet** and Broadcastify Calls **unknown**: every call was
  answered `SKIPPED---ALREADY-RECEIVED-THIS-CALL` (it's a backup, and nothing is wrong), but nothing said so (forum
  thread 505184, thanks @blantonl). The reason a plugin gives with each result was dropped; the card now counts
  calls by it, **Why failed** and **Why skipped**, this run, most first. **Failed** says **none failed** when calls
  were tried and skipped.
  - **To plugins** (SDK 0.17.0): a `call.result`'s `message` is its reason on the card, counted as it is, so keep
    it short and the same each time (`talkgroup filter`, not `talkgroup 101 filtered out`); a call's own details go
    in a log line. `Attempt::Declined(why)` is for a call the service answered and turned away as it means to (it
    has it already, or doesn't take that kind): it's reported skipped, and the service counts as answering, so its
    status is **up**, not **unknown**. `Attempt::together` ranks it between done and skipped. The Broadcastify
    plugin uses it for `SKIPPED` and unit-to-unit answers (0.2.2).

- **Find my system scans 420–450 MHz** (#257, thanks @drfruct). A **UHF 420–450** band (`uhf-420`), off by default,
  fills the gap between UHF federal and UHF: amateur in the US, but trunked DMR is often there elsewhere. A band id
  the scan doesn't know (`--bands uhf2`) now stops it with *Not a band* instead of being left out.
- **Apps sign in by way of the browser** (#255). An app such as Trunk Monitor opens the recorder's own page; you sign
  in there as you always do (a token, a passkey, the proxy in front) and click **Allow**, and the app gets a token of
  its own, for 30 days. It never sees yours. The page says which app, who, what it may do (an Admin picks **Admin** or
  **View**) and where it returns. Each app is listed under the key in the top bar and in Setup → **Access**, and
  removed with a click; **Sign out everywhere** removes them too. An app can't allow other apps, add passkeys, make
  tokens or change who signs in.
  - For developers it's OAuth 2.0's authorization code flow with PKCE, with nothing to register: an app returns by a
    scheme of its own (`com.example.app:/signin`), a loopback address, a site listed in `server.allowedOrigins`, or
    has the user copy the code. `GET /.well-known/oauth-authorization-server` names the endpoints;
    [API → Apps](docs/api/README.md#apps).
  - It works with the recorder on another computer: the sign-in page's passkey link goes to the address passkeys work
    at and keeps the app's request, and over plain HTTP the page says **Unencrypted**.

- **Internet audio streams** (#111, thanks @steve-horvath). A scanner feed on the internet (an MP3 or WAV address,
  Broadcastify's and the like) can be recorded as a conventional channel: Setup's **Add a stream**, in a conventional
  system's channel table, adds the stream as a source and a row recording it. Its calls are made as a frequency's are
  (the system's call timeout, longest call, pre-roll, plugins, signals and names), its squelch dB above the feed's own
  quiet, and an FM row hears the tones and unit IDs in it, so rows on one stream can be split by CTCSS tone. A stereo
  feed's left and right can be two rows. Decoded by the recorder itself (nothing to install); it connects again when
  it drops, and shows on the RF page with its errors, as a radio does. See
  [Sources](docs/configuration/sources.md#type-stream) and [A stream's rows](docs/configuration/conventional.md#a-streams-rows).
- **Analog calls start where their audio does.** An FM or AM call's start is taken back by the time its audio spends
  in the squelch gate (about 17 ms, more with a long `squelchHangMs`).

- **A call's WAV and M4A are tagged** (#196, thanks @Xer0n). Title (the talkgroup's alpha tag or number), artist
  (the system), date and genre (the talkgroup's group), as players show them, with a comment and fields for scripts:
  `TALKGROUP`, `UNITS` (the radio IDs that talked; absent when none was identified), `FREQUENCY`, `EMERGENCY`,
  `ENCRYPTED`. The WAV has an ID3v2.4 tag; the M4A has iTunes tags, the same whichever encoder made it.
  [Recordings](docs/guides/recordings.md#tags-in-the-audio-files) has the list and a Python example.
- **SmartNet's emergency button is reported** (#253). A site's emergency alarm acknowledgement and an emergency
  PTT come out as `emergency_alarm` unit events, as P25's emergency alarms do. Emergency calls were already flagged.
- **"Running hot" no longer comes from an unconnected motherboard sensor.** The computer's temperature is the hottest
  sensor's, and a motherboard monitoring chip's spare thermistor inputs (a Nuvoton nct67xx chip's AUXTIN0–3) count
  among them. On many boards nothing is wired to some of them, and they read whatever the open input gives: 110 °C on
  an ASRock X299 board whose CPU was at 45 °C, so the dashboard warned "Running hot" all the time. Those inputs
  are left out now; the CPU, drives, GPU and the chip's SYSTIN / CPUTIN still count, so a real overheat still shows.
- **Weak P25 CQPSK simulcast keeps more of its voice** (#228, thanks @samborcia). 0.5.1's fix for a carrier
  estimate a quarter turn out followed the carrier across that edge only while it was steady, and at 5 to 7 dB over
  the noise it isn't: on the reported weak dispatch, 610 clean voice frames (of 828). It's now followed whenever frames
  sync: 670 (of 864). The frequency error a call reports comes from the receiver that decodes the signal best (C4FM or CQPSK),
  not the first one.
- **HydraSDR RFOne: a driver built in, and libairspy and libhydrasdr are no longer used.** An RFOne now works
  with nothing installed, like an Airspy: no hydrasdr-host package, and on Windows no `hydrasdr.dll` or
  `libusb-1.0.dll`. It speaks an Airspy's USB protocol with a handful of differences, so the Airspy's built-in
  driver (`crates/libairspy-rs`) now drives both. **Not yet tested on a real RFOne: please report how it goes.**
  - **RFOne sample rates are 10, 5 or 2.5 MSPS.** The lower ones libhydrasdr decimated to (1.25 MSPS and below)
    are gone: a source set to one is refused at Start with the rates it can run at. Pick 2.5.
  - An RFOne is listed without being opened, so one that's recording stays in Setup's list; and an Airspy source on
    **First available** no longer opens an RFOne (nor the other way), whichever firmware the RFOne has.
  - The libairspy fallback for Airspys is removed, as the built-in driver has held up. On Windows an Airspy given
    a libusbK or libusb-win32 driver with Zadig has to go back to WinUSB.
  - `TRUNK_PRO_AIRSPY`, `TRUNK_PRO_AIRSPY_NATIVE`, `TRUNK_PRO_AIRSPY_LIBRARY_IQ` and `TRUNK_PRO_HYDRASDR` do
    nothing now. `trunk-pro devices` shows `Airspy: built in` and `HydraSDR: built in`.
  - The Docker image no longer carries libairspy, and an RFOne works in it.
- **Signal taps: data from part-way through a channel's receiver, to files and to plugins** (#136, #212, thanks
  @steve-horvath and @connorjfarrell). One way out for everything a voice channel makes on the way to a call's
  audio, with whatever is known about it beside it:
  - `fm.discriminator`: an analog FM channel's demodulated signal before de-emphasis and the voice filters, 16-bit
    at 22,050 Hz, for `multimon-ng` and other pager and data decoders (POCSAG, FLEX).
  - `voice.air`: each digital voice frame (P25 Phase 1 and 2, DMR, NXDN, EDACS ProVoice) as it came off the air,
    error-corrected and not decrypted, with its place in the superframe, its errors and the encryption it is under
    (P25's ALGID, key ID and MI; DMR's privacy header; NXDN's cipher, key and IV).
  - `voice.frames`: each digital voice frame the vocoder was given, after error correction and decryption, with
    its errors and what the vocoder made of it: to hear a transmission through another vocoder
    (`trunk-pro tool revoice`) or in MimoSDR.
  - `voice.errors`: no data, only each voice frame's corrected errors and what the vocoder made of it.
  - **To files**: **Setup → Recording → Advanced → Signal taps** (`recording.taps`), for every system or some.
    Each transmission is a file of its own beside the system's calls: a `.wav` for samples, and a `.jsonl`
    sidecar for every tap (the stream, then a line for each frame or note).
  - **Save vocoder frames is now the `voice.frames` tap** (breaking). The `recording.captureFrames` setting, its
    switch in Setup → Recording and `replay --capture-frames` are gone: add the tap instead (`replay --taps
    voice.frames`). A config that still has `captureFrames` is read as before and the key ignored. What changes:
    a file per **transmission** rather than per call, named as every tap's is
    (`<start>_<freq>-tap_<n>.voice.frames.sdr` and `.jsonl`) and not tied to the call's archive rules; every frame
    vocoded is there, for calls the recorder didn't keep too; the `.jsonl` sidecar is written for every mode
    (NXDN and ProVoice included) and its lines are the frames `tool revoice`, `tool tones` and `tool p25synth
    --voice` read; the `.sdr` (P25 and DMR) no longer names the NAC, WACN, system ID or talkgroup alias in its
    header. Voice decrypted with your keys is marked `decrypted` and reaches only plugins allowed decrypted calls.
  - **To plugins** (SDK 0.17.0, additive): a plugin subscribes to `tap.<id>` and that turns the tap on; nothing
    to set up. `Plugin::tap(TapChunk)`, with `TapData`, `TapNote`, `AirFrame`, `FrameErrors`, `TAPS`; a chunk says its
    call, who is talking, its `voice_mode` and whether it is `decrypted`. Setup lists
    the taps plugins take beside the saved ones.
  - Off, a tap costs nothing, and calls are recorded as before either way. More taps can be added without new
    plumbing (`docs/developer/architecture.md` §4.10).

## [0.5.1] — 2026-11-25

- **A plugin's list it fills in itself is shown, not edited** (#242, thanks @aknitt-rsos). A list in a plugin's
  settings marked `readOnly` (channels or destinations it looked up from a service, say) had the same Add, Edit,
  Remove and on/off controls as a list you type in, though the plugin rewrote it on its next sync. It's now counted,
  each item its title over its whole line (`x-title`, `x-summary`), opened with **View** to all its fields as the
  plugin has them (its buttons still there), and it scrolls within its own height. A list that isn't `readOnly` is as
  before.

- **Airspy R2 / Mini: a driver built in** (#225). An Airspy now works with nothing installed, like an RTL-SDR or
  a HackRF: no `brew install airspy` or `libairspy0`, and on Windows no `airspy.dll`, `libusb-1.0.dll`,
  `pthreadVC2.dll` or Visual C++ 2010 runtime (#219). The driver is libairspy ported to Rust
  (`crates/libairspy-rs`, our fork of [libairspy-rs](https://github.com/jasonherald/libairspy-rs)).
  - Airspys are listed without being opened, so one that's recording stays in Setup's list.
  - libairspy, when it's installed, is still used for an Airspy the built-in driver can't open (on Windows, one
    given a libusbK or libusb-win32 driver with Zadig); the log says so. `trunk-pro devices` shows
    `Airspy: built in, and libairspy 1.0.10`.
  - `TRUNK_PRO_AIRSPY_NATIVE=0` goes back to libairspy alone. Please report anything that needs it.
  - HydraSDR RFOnes are unchanged (libhydrasdr).
- **P25 CQPSK simulcast that decoded nothing, or calls cut short, now decodes** (#228, #233, #234, thanks
  @samborcia for the analysis, the patch and the recordings). On simulcast whose phase steps take the long way
  round, the receiver's carrier estimate read hundreds of Hz out with the carrier on frequency; past ±600 Hz
  (Phase 1; ±750 Hz Phase 2) every symbol came out a quarter turn off and no frame synced, with the signal 16 to
  22 dB over the noise. The receiver now also finds the sync word turned a quarter, a half or three quarters and
  corrects, as OP25 does, and follows a steady carrier across that edge. On the reported dispatches: 2.0 s of 27 s
  recorded → all of it, and 8.8 s of 21 s → all of it; weak dispatches (5 to 7 dB over the noise) that decoded
  nothing or a sixth now decode. The reported frequency error reads true (it said 460 to 630 Hz). The tapes are
  regression tests.
  - **DMR on spectrally inverted IQ decodes.** It never locked: DMR's voice syncs inverted are its data syncs, so
    the polarity is read from each burst's slot type or EMB instead.

- **Conversation mode off: a transmission ends on its terminator, and multi-site copies are judged by their audio**
  (#240, #231, thanks @VoltTech21).
  - **Ends on its terminator.** With `conversationMode` off a call is one transmission, but it ended only once the
    control channel had stopped mentioning its channel for `callTimeoutS`, unless the next transmission's audio came on
    that channel first. So about half of all calls waited out the timeout, and reached plugins late, on any signal.
    Now a transmission ends on its terminator: P25 (Phase 1 TDU, Phase 2 end of PTT), DMR (its terminator's link
    control) and NXDN (TX_REL, DISC). Analog (SmartNet, EDACS, conventional FM and AM) has none, so it ends once its
    squelch has been shut for half a second. Trunked and conventional alike. Its voice channel is kept, so a
    transmission right after it on that channel is a call of its own from its first audio, and nothing of it is lost.
    A channel nothing more comes on goes without a word. With conversations on, nothing changes.
  - **Duplicates judged by audio.** A transmission heard on several sites was sometimes saved twice under one
    `transmission_id`. A copy was a duplicate only while the kept copy's time took in its own, and that time ran to the
    last control-channel mention. A site whose copy waited out the timeout, or heard the next talker's grant, so
    stretched its copy past the kept one. Copies are now compared by when their audio was heard (within half a second),
    and by the talkers in it: only those with half a second of its audio, not the next talker's grant as it ends nor a
    key-up before another radio took over.
  - **Duplicates found across calls.** Sites whose calls begin out of step (one missed a transmission, or its grants
    come early) could have a copy grouped with the transmission before, so the same audio was saved under two calls
    and two ids. A copy is now also weighed against the copies saved lately of the same talkgroup, and joins the call
    begun nearest it.
  - **One `transmission_id` per transmission.** Copies of one call took their id's radio from their own first talker,
    so two saved copies could differ. They now all name the best copy's.
  - **`end_reason`** (SDK 0.16.1, additive). Each call's record, trunked or conventional, says why it ended: `terminator`, `squelch`,
    `next_transmission`, `timeout`, `too_long`, `reassigned` or `stopped`. So does the log's **Concluding Recorded Call** line (`Ended: …`).

- **Setup: radios that can't be told apart, or another source's, say so, every kind alike** (#235, thanks
  @blantonl). A second RTL-SDR with no serial, or a serial another has, was offered in the **Dongle** list but
  snapped back to *First available* when chosen. Now any radio found (RTL-SDR, Airspy, HydraSDR, HackRF, bladeRF,
  USRP, SoapySDR) that can't be told apart from another of its kind is greyed out, *(no serial)* or *(same serial
  as another)*. For a dongle the list gives the `rtl_eeprom -d 0 -s 00000002` to run (a serial none has, with only
  that dongle plugged in); for the others (clones) it says **First available** uses one. A radio another source
  names says whose (*(Source 1's)*), and while another source is on **First available** the list says it may take
  any of them. The setup guide's radio cards no longer drop a dongle it can't tell apart without a word, and the
  scanner's spare radios, the import's dongle swap and every picker go by the recorder's one rule for which
  radio a source names.

- **Setup: Direct connections and Reachable at** (#237, thanks @blantonl). Setup → **Access** switches
  `server.bind` between **This computer only** (`127.0.0.1`) and **Other devices too** (`0.0.0.0`), from the
  next start; it was `--bind` or the config file only. **Reachable at** lists every way to the recorder it finds
  this run, as links: this computer, each network's address, the tailnet's (by its MagicDNS name), Tailscale
  Serve and Funnel, Cloudflare Tunnel hostnames (from cloudflared's metrics server) and `server.hostname`; those
  open to the internet are marked. It says when a `--bind` overrides the setting, when a change waits for a
  restart, and, while sign-in is off, that anyone who can open them can change settings. From a browser that
  came in directly, it asks before choosing **This computer only**. The Interfaces page's **Listening on** is
  the address listened on this run, not the config's. See
  [Remote access](docs/guides/remote-access.md#reaching-it-from-another-computer).

- **A file that can't be written says where, why and what to do, wherever it is** (#236, thanks @blantonl). A plugin
  or interface install refused for want of permission said only the OS error (*Permission denied*, *Access is
  denied*). It now names the folder, says it's beside the config file and why the user Trunk Recorder Pro runs as
  must be able to write there, and how to fix it. The same words now come from everything that writes, as they did
  only for the recordings folder: saving the config, the call store, the log file, sign-in, held calls, a plugin's
  data folder, IQ captures and the RAM spool. Permission denied says whose folder it is, who Trunk Recorder Pro runs
  as and the `chmod` or `chown` to run; macOS privacy, a read-only or full disk and a folder that's gone are told
  apart; on Windows, a folder under Program Files says to keep the config elsewhere. The log file and a plugin's
  data folder failing were silent: now they're said. See
  [Where plugins live](docs/plugins/README.md#where-plugins-live).

- **GPS positions from DMR radios** (#221, thanks @n71fs). A radio's position is kept on its entry in the call
  JSON (`lat`, `lon` in `srcList`) and reported as a position event, as P25's are:
  - the GPS a DMR or Hytera radio sends while it talks (embedded in its voice), XPT included;
  - Hytera location reports sent as data (a radio's position between calls, talkgroup 0), as text or, experimentally,
    compressed (only the north/west form seen so far is read);
  - Hytera radio registration and offline messages, as registrations.
  Reports sent as data are put together from CRC-checked rate-1/2 short data on each slot. See
  [DMR GPS](docs/developer/protocols/dmr-gps.md).

- **Trunked DMR fixes** (#220, thanks @taclane):
  - **Fewer empty recordings on Tier III.** A Tier III site repeats a call's grant (Late Entry) every few seconds,
    through its hang time, which can be longer than the call timeout. Each repeat started a new call with no voice
    (22–25% of recordings on one site). A site's calls are now held as long as it's heard repeating, and empty
    recordings on that site went to 5%.
  - **A Tier III site with Hytera radios stays Tier III.** It was switched to XPT, which cut its radio IDs to 16 bits.
  - **Radios placed over the voice channels.** A DMR or NXDN site's channel table, and a new **Voice channels** field
    in Setup, now count when Auto places the radios, and the source advice judges an Auto source where Start would put
    it. DMR's watched list is now labelled **Watched frequencies**.
  - **Site labels.** A DMR site read `site ?-4`; a Tier III network's now reads `net 12 · site 4`.

- **A shorter message for what's left out** (#216, thanks @jschmall). With several systems set to receive on a source
  that isn't one, the message names each with the label it gives, and lists the sources there are once instead of for
  each. And when that leaves nothing to record, it says only that, not "Add a system with a control channel".

- **"Gain may be low" is a suggestion, not a warning** (#222). A source whose samples stay tiny keeps its green light;
  its card suggests *Gain may be low · peaks … dBFS* with the way out (Tune gain, or raise it in Setup), and the event
  feed says it as info. And a source that carried a call in the last day isn't called quiet at all: a source on a few
  rarely used voice channels hears nothing for hours, and its samples stay small at a working gain. Gain too high
  (clipping) still warns, since clipped samples lose calls.

- **DMR, NXDN and EDACS control channels have a history like P25's and SmartNet's** (#218, thanks @taclane). Their
  sites now record the control channel's offset, eye opening, signal, noise and SNR, so the Decode page's charts show
  them.

- **Making two systems one keeps their uploads apart** (with broadcastify 0.2.1, TrunkRecorder/trunk-plugin-broadcastify#16).
  **Make them one system** dropped the merged system's plugin settings, so its Broadcastify system ID was lost and
  its sites uploaded under the other system's ID, labeled as the wrong site. Plugin settings a site can have of its
  own (`site_overrides`: Broadcastify's API key and system ID) now go to each site that moves, and a plugin off for
  the merged system stays off for its sites. The confirm names the plugins whose other settings are dropped.

- **Plugin notices** (SDK 0.16.0, additive). A plugin can say something that stays true while it runs (a setting
  to fix) with `Host::notice(key, state, message)`, shown on its card under its status: a later `status` (the
  recorder's "running", an upload queue's "ok" once retries clear) no longer replaces it, and the plugin's health
  is the worst of the two, so a recovering queue doesn't add a health event each time. `clear_notice(key)` takes
  one away; they go when the plugin stops or restarts.

- **Node health reports never have an empty window** (SDK 0.16.0). A plugin started while recording had long been
  under way had one totals to go on, and its first report's window ended where it began (Broadcastify answers
  `400 window.end must be after window.start`). `Reporter::report` now waits for the next totals.

- **Plugins are told the names of a call's patched talkgroups** (SDK 0.15.1, additive). `CallInfo.patched` lists the
  talkgroups patched with the call's own, each with its alpha tag (`TalkgroupName { talkgroup, alpha_tag }`), as the
  dashboard's calls list them.

## [0.5.0] — 2026-11-23

**Before you update:** the recordings folder (`recording.captureDir`) must be a full path, such as `/data/recordings` or
`~/TrunkRecorderPro`. A relative one (`recordings`) now stops Start, with a message saying so: change it in Setup →
Recording first. The default, and the Docker image's, are already full paths.

- **A system set to receive on a source that isn't one no longer stops the rest** (#216). It's left out of the run,
  and so is a conventional channel set so; everything else records. The log and the dashboard's banner say why, naming
  the sources there are ("…isn't one of the sources ("RTL-SDR SN 1", "SoapySDR driver=remote,…")"). And a source's
  label edited in Setup (its serial, address or SoapySDR args) is followed by every `receiveOn` that named it.

- **An Airspy on Windows: what it needs, and why it didn't load** (#219). `airspy.dll` needs `libusb-1.0.dll` and
  `pthreadVC2.dll` beside it, from the same `x64` folder of Airspy's airspy_host_tools, and `pthreadVC2.dll` needs the
  Visual C++ 2010 runtime; Setup's hint and the docs said only `airspy.dll`. A driver that's there but won't load now
  says why (Windows' reason, and for a missing DLL or a 32-bit one what to do) instead of only "LoadLibraryExW failed",
  and a DLL beside `trunk-pro.exe` is seen there whatever folder the app was started from. Setup shows that reason
  outright (it was behind the ⓘ, under "not installed"), with the steps for the computer the recorder runs on only,
  and they wrap.

- **Every plugin can be off for a system or site.** One that takes `totals` (the Broadcastify plugin's node health
  reports, from its next release) couldn't be, and was on for every system with a warning in its log. Now it's sent the
  figures of the systems and sites it's on for: the others' sites, channels and series are left out, and the radios',
  shared by systems, stay. SDK: `Manifest::per_system` and `topic::per_system` are gone, and `PluginInfo.perSystem` with
  them; `health::Recorder::of(&setup.host)` gives the recorder's name as the node health spec has it.

- **Plugins answer a service's HTTP status alike** (SDK). `http::Failure::from_status` reads a status once for uploads
  and health reports: `429`/`503` busy (waiting as long as `Retry-After` says), `408` and other `5xx` retried, `401`/`403`
  refused, `404`/`405`/`410` nothing there, any other `4xx` rejected. `Attempt::from_status` makes an upload's outcome of
  it, and the new `Attempt::Wait` holds the call back as long as the service asked (at most an hour). A health report
  answered "not found" now backs off to hourly instead of stopping for the run (the node health spec says so too).

- **Long source labels fit** (#210). A SoapySDR source's label is its device arguments, which have no spaces to break
  at (`SoapySDR driver=remote,remote=tcp://…`), and it pushed the layout wider. It's now cut off where it doesn't fit,
  with the whole label on hover: in Setup's **Receive on**, and in the dashboard's card titles. In a channel's source
  list, which can't be cut by the browser, it's shortened in the middle.
- **SoapySDR over SoapyRemote: no false drops or clock re-anchors** (#209). SoapyRemote stamps only the first read of a
  network buffer that's split over several reads; the rest of it was left out of the count, so the next buffer looked
  late by that much. That was about 4.5% of an RTL-SDR's samples "dropped" (filled with silence), and the clock was
  re-anchored every few seconds, which made DMR control channels flap. The unstamped reads now continue the one before.
  Timestamps that run at a steady multiple of real time are noticed over the first second, logged once (with a hint for
  SoapyRTLSDR before 0.3.4, which counts bytes, so its run at twice real time), and ignored, as with a driver that has
  none. That's judged over windows of samples, not read by read: behind SoapyRemote, most of an old SoapyRTLSDR's reads
  keep to the count and only each of its buffers jumps ahead.
- **Airspy R2 / Mini in Docker.** The Docker image now has the Airspy's driver (libairspy, about 230 kB), so Airspy
  sources work in it as RTL-SDRs and HackRFs do (#207).

- **The recordings folder is a full path.** A relative `captureDir` (`recordings`) meant one folder to the recorder and
  another to each plugin, which runs in a folder of its own, so every upload failed with "can't read" (#211). A relative
  recordings folder or IQ capture folder now stops Start with a message saying so, and Setup shows it under the field.
  `~/…` is the home folder's, expanded when the recorder reads its config. A Trunk Recorder config's relative
  `captureDir` isn't imported (a note says so). Plugins are always given full paths.

- **FRS/GMRS privacy codes beside tones.** On an FRS/GMRS channel (462.550–462.725 and 467.550–467.725 MHz), Setup's
  channel rows, the codes heard on a frequency and the call list show the privacy code radios call a tone: `151.4 Hz #24`.
  Codes 1–38 (CTCSS) are the same on every brand; a DCS code shows Motorola's number, `D023N Moto #39`, since other brands
  number those differently. A DCS code by another name (D047I) gets its code too. (PR #205 by devicenull.)

- **Interfaces can follow what radios do.** A connection that subscribes to the topic `unit` gets a `unitEvent` each
  time a radio registers, deregisters, affiliates, reports its location, acknowledges, asks for data, answers a call
  alert or sends an emergency alarm. Each carries the system, site, radio and talkgroup with their names: the same
  event plugins get on their `unit` topic. Listen-only connections may subscribe. The recorder builds these only while
  someone takes them. (From PR #110 by auggiesoft, which first asked for a unit activity feed.)

- **The guard band moves as it's changed.** In Setup → Radios, stepping or typing the guard band moves the coverage bar
  and the roll-off plot's edges straight away; it's saved once the field is left, as before (Escape puts it back). The
  roll-off plot and the field show the same guard band, so a value typed while the plot is open shows there too. (#105)

- **Radios on the network: RTL-SDRs through `rtl_tcp`, and SpyServer.** An RTL-SDR on another machine is an RTL-SDR source
  with the `address` of its `rtl_tcp` server (Setup → Radios → **Connection**: **rtl_tcp**): the same gain, AGC, bias-T, ppm,
  rates and gain tuning as one on USB, its gain set to the nearest step of the tuner the server names (R820T, R828D, E4000). An
  Airspy R2 / Mini / HF+ (or an RTL-SDR) served by Airspy's `spyserver` is a `spyserver` source: I/Q at a decimation stage the
  server offers (a rate it doesn't is refused with the ones it does), as `cu8`, `cs16` or `cf32` like a capture file's, with the
  server's gain step (set live) and digital gain divided out; a second client of one server keeps to the window of the first.
  Nothing to install, and they work in Docker; the desktop app only (plain TCP). When a saved config names one, the recorder
  asks it what it is, and the list of radios carries its model, rates and gain steps: Setup offers its rates (a new SpyServer
  starts at its highest) or says it isn't answering, and the gain-tuning tool walks its steps. A survey step waits longer on
  these, for what the link has queued from before a retune. Importing a Trunk Recorder config takes `rtl_tcp=host:port`.
  (PR #208 by gofaster.)
- **RTL-SDRs on USB have a bias-T switch** (desktop app), for an LNA on the antenna cable of an RTL-SDR Blog V3 or V4.
- **Sample rates to the kHz.** A radio's rates read 2.048 and 0.625 MSPS, not 2.05 and 0.63.

## [0.4.1] — 2026-11-22

- **The recordings folder is checked, and a failure to write says why.** At startup and whenever the folder changes in
  Setup, the recorder writes a file of its own there and deletes it. After that, every call's files go through the same
  path, so a folder that stops taking them partway through a run (a drive unplugged, a share gone, a disk full) is
  caught by the next call. The log says why the first time, in plain words, with what to do: permission denied (who
  owns the folder, and who the app runs as), blocked by macOS privacy, a read-only disk, a full disk, a file in the way,
  or a drive that isn't mounted. After that it counts the files not saved, and the first call saved afterwards says the
  folder works again. The dashboard's computer light turns red, Platform → Disks shows why and how many files weren't
  saved, the event feed has it, and Setup → Recording shows **Writable** or **Can't write** under the folder (Onboarding
  too). A folder that vanished isn't made again on the disk beneath it, so a drive that's gone doesn't quietly fill the
  system disk. A call the RAM spool can't take goes to the recordings folder instead of being lost.
- **The gain tuner tells close calls apart by SNR.** Where a control channel already decodes in full at every gain, the
  tuner can't score one gain over another by decoding. It now picks the gain that lifts that control channel's SNR by more
  than 2 dB (and clearly more than the measurement's spread), since that margin is what a fade takes. When a tuning finds
  nothing better than the gain the radio has, the "Gain too low" warning goes away and the RF page says **Best as it is**.
  Changing the radio in Setup brings the warning back. The warning now quotes the minute's average peak, which is what it
  decides on.
- **Setup → Access is its own tab.** Signing in guards the whole recorder (dashboard, API, call audio, every interface
  port), so it no longer sits under Recording.
- **Channel CSV: a frequency under 10 000 is MHz** (#195), with or without a decimal point. Excel saves `147.000` as
  `147`, which was read as 147 Hz.
- **DMR: the rest channel is marked "rest" on Hytera XPT too.** The DMR panel marked it "rest" only on Capacity Plus;
  XPT's free repeater read "control".
- **The browser version no longer offers HackRF** as a kind of radio in Setup, since only the desktop app can open one.
- **Docs reorganised and checked against the code.** Getting started and the guides explain how and why. The reference
  lists every key, flag and message, and the developer pages cover the internals. Each topic has one page, and the
  others link to it. Screenshots in the docs are taken from the app itself, in light and dark, and retaken at each
  release.
- For developers: `client.js` keeps `phase.restartNeeded`, and clears `status` and `sources` when a run starts.
  `protocol.ts` defines `GET /api/session`'s answer (`ownPasskeys` included). `tool snr` accepts `--kinds` and
  `--transmissions`. `tool corpus fetch` lays out each capture's folder as well as downloading it.

## [0.4.0] — 2026-11-21

- **Sign-in, optional** (#174). Off by default; off, nothing changes. Users in `server.auth.users`, each **View**
  (`listen`) or **Admin** (`control`), signing in with an access token (shown once; the config keeps its SHA-256), a
  passkey, or a proxy that vouches for them (Authelia, Authentik, oauth2-proxy, `tailscale serve` by header; Cloudflare
  Access by its signed token). A request gets the lower of its port's access and its user's role, so one sign-in covers
  the dashboard and every interface. **HTTPS** (`server.tls`, PEM certificate and key) covers every port, with renewed
  files picked up within a minute. View users see no Setup, Plugins or controls, and are sent only the config their pages
  show: every config field is named as shown or withheld, so a new one isn't sent until it's decided. When each user
  last signed out everywhere, and each passkey's count, are kept in `access-state.json` beside the config, not in it.
  `trunk-pro access` manages users from the command line (and is the way back in after a lockout). See Server, Log and
  Monitor → Access in the configuration docs.
- **Gain alerts** say the verdict first, then what was measured, then the fix only to someone who can make it
  (`Gain too high · 2.1% clipping — Tune gain`).
- **Plugins: a system sets only what a plugin offers** (#191, SDK 0.13.0). A plugin names the settings a system may set
  again for itself (`system_overrides`: an uploader's server, say); a system's card offers those and no others, and
  none is the default. Settings a system saved that the plugin doesn't offer are ignored, and its card in Setup →
  Plugins lists the systems with them, to **Remove**.
- **Plugins on or off, system by system** (#191). **Systems** on a plugin's card in Setup → Plugins (`systemsOff`):
  nothing about a system it's off for reaches it, and the recorder doesn't wait on it for that system's calls. For every
  plugin that takes only what's one system's (all but `totals`), MQTT among them (TrunkRecorder/trunk-plugin-mqtt#10).
- **Plugins: systems and sites by id; settings for each site** (#192, SDK 0.14.0). Sites get an id as systems do, and
  plugins are told both (`system_id`, `site_id`, on events and in the call JSON, beside the names), the same through
  renames. A system with several sites has a row for each on its card, with the settings the plugin lets a site set
  again (an uploader's account for that site), and **Sites** turns a plugin off for one. A recorded call's `sites` lists
  every site it was recorded on, the kept copy's first, so an uploader sends a call wherever a site that heard it goes.
- **The plugins, released with these:** OpenMHz 0.1.10 and Broadcastify Calls 0.1.9 (a site's own account in its row;
  Broadcastify also sends `tg`, which conventional nodes need), Rdio Scanner 0.1.8, simplestream 0.1.6.
- **Inside** (#190): systems known by id through a run, one call path for trunked and conventional calls, one table of
  what each kind of system is, one watched-site control channel for EDACS, DMR and NXDN.
- **A rule's capture says what set it off.** `trp:trigger` holds the event's facts as the rule's condition saw them (a
  call's system, site, talkgroup, frequency, slot, times, radios, recorder, and for a call not saved why — `silent` or
  `short` — with its audio and voice frames, good and bad), and when it fired, seconds into the capture and Unix ms.
  `trp:state` holds what a replay can't tell: recorders in use then, and each DMR / NXDN site's channel table and
  carriers as learned so far. Conditions can name the new call facts too (`call.not_saved`, `frames`, `unit_ids`, …).
- **Live and replayed figures compare like for like.** A capture's `trp:live` now says which part of it it counts
  (`from_s`, `to_s`) and, with a look-back, covers all of it, not just what came after the rule fired. `replay` prints
  each site's control channel blocks over that part ("As live counted"), `replay --summary FILE` writes them as JSON, and
  `tool submission` reports them beside live's for each site (`sites`, `live_good` / `replay_good`, …).

### Updating

- **Plugins' per-system settings.** A system's overrides of a setting its plugin doesn't name are ignored: update the
  plugins (above) with this release. OpenMHz's **Separate sites** and Broadcastify's **Sites of their own** are no
  longer read: give those sites their accounts in their rows on the system's card.
- **Held plugin items** (delayed calls) from before this release are dropped, and a multi-site call's copies share one
  `call_num`.

## [0.3.9] — 2026-11-20

- **A newer release, said in the sidebar** (#173, from jlutz33): once a day, and at start, the recorder asks GitHub for
  its latest release; when it's newer than the one running, **v… available** beside the version links to it. Nothing is
  downloaded. On by default; **Check for updates** on the Platform page's Network card (`monitor.checkUpdates`) turns
  it off, and "What the recorder connects to" lists it.
- **Node health reports** (`docs/api/node-health.md`, draft): a common way for a recorder to tell a call-collecting
  service (Broadcastify Calls, OpenMHz, …) how well it hears each node it uploads, every 5 minutes at a random point of
  its own, so a service fed by several recorders for one system or channel can prefer the one hearing it best, and can
  tell a recorder that's up but quiet from one that's down. Trunked sites: control channel time decoding, blocks decoded
  and lost, share of its air decoded, SNR, phase error, calls announced and why any weren't recorded, voice frames lost
  by codec. Conventional channels: time heard, open and closed, levels, calls and transmissions no row took. Radios:
  dropped samples, clipping, frequency error. Counts, not scores: a service weighs them its own way.
- **Plugins: the `totals` topic** (SDK 0.12.0): every series the dashboard charts, as running totals since recording
  started, every 10 s, with the sites, conventional channels and radios they're of. The SDK's `health` module makes a
  node's report of them and keeps its schedule (random phase, jitter, a failed report's window carried by the next,
  backing off when the service is busy, the interval the service asks for).
- **Calls counted where they're heard.** Each site counts its own copies of calls (a call heard on two sites counts at
  both) when they end, by what finally became of them (one refused as an unknown talkgroup and recorded once patched
  counts as recorded), with the frames each decoded, saved or not; each conventional frequency counts its own. A system's
  figures on the dashboard are the sum of its sites' and channels', and a site's card shows its own voice. Grants on a
  channel never turned into a frequency are counted (`noFrequency`, shown as "No channel table"). The series:
  `<site>/calls/…` and `<site>/voice/<codec>/…` replace `sys/<name>/why/…` and `sys/<name>/voice/…`, so those charts
  start again from now.
- **DMR and NXDN sites say what they are.** A DMR site's identity is its colour code, and on Tier III and Capacity Max
  also its network and site (the System Identity Code in C_ALOHA and C_BCAST, read on control channels only: the
  Capacity Max capture's is network 1, site 16), which `expect` can lock. An NXDN site's is its RAN, and on Type-C also
  its system and site. The Decode page shows them on one line with the calls, a DMR site's also with its code, model
  and which category of radio may use it (#185, from taclane: `decodeDetail`'s `sysCode`), and status, plugins and
  node health reports carry them. In node health reports, two sites set up for one site on different radios (the same
  identity) are its receivers (`receiver`: each one's radio). Plugins: `SiteIdentity` is the SDK's, shared by the
  config's site lock, status (`SystemStatus::scope.identity`, an `identity` object in the JSON) and `totals`.
- **Hytera XPT** (#164, from n71fs): receive-only, decoded like Capacity Plus: list the site's repeaters in
  `dmrChannelsHz`; the free repeater is its rest channel, a call setup teaches a repeater's number, and calls take
  Hytera's 16-bit radio and talkgroup IDs. Once a site is known to be XPT every listed repeater is its, whatever its
  colour code (a set `colorCode` still filters). See the [Hytera XPT guide](docs/guides/xpt.md). Not yet confirmed on
  real captures: the setup's slot and repeater fields and the status banks' slot states.
- **DMR talker aliases** (#164): a radio's name sent over the air, once all of it has arrived, names the radio (as P25
  and NXDN aliases do). On the one real capture so far only the first blocks ever arrive, so none has been saved yet.
- **RTL-SDR Blog V4L** (#183, from penguinzephyr): its R828S tuner and two-input HF upconverter, with HF tuning and the
  input switch. Tested by its contributor.
- **Unit names: hex IDs after `0x`** (#186, the last of #167): `0x1C13,Medic 13` names radio 7187, the way MDC1200 IDs
  are programmed; a bare number stays decimal, so existing files read as before. A download is always decimal, which
  Trunk Recorder reads. An ID after `0x` that isn't hex names nothing and counts as **unreadable** on the Unit names
  card.
- **Node health reports: one format for every recorder.** After reviewing what SDRTrunk and SDRTrunk VCE can measure,
  still version 1, all additive: a node's report covers whole sites (a site can be in several nodes' reports), several
  receivers on one site (`receiver`), MPT1327, LTR, LTR-Net and Passport, each protocol's unit of control message,
  `symbolRate` in baud, rest channels, `cc.syncLossSym`, `cc.merDb`, `voice.*.missing`, `calls.recorded` defined, the
  reasons `data` and `noFrequency`, conventional `noiseDb` optional, and the answers a recorder acts on. Example reports
  in `docs/api/node-health/` are the conformance cases; the SDK's report types read and write each unchanged.
- Node health reports: a radio says the correction AutoTune applies on top of its ppm (`ppmApplied`), so a service can
  tell a radio being corrected from a mistuned one, and the recorder says how its clock is kept (`clock.sync`: `ntp`,
  `gps` or `ptp`, from chrony or systemd-timesyncd; `none` when the system says it isn't synchronized).
- **Tuning a radio's gain by what it decodes, while recording** (`trunk-pro tune`, the interface's `tuneGain`). The
  recorder tries gains on one radio, following a plan for its kind: an Airspy or HydraSDR along its linearity (or
  sensitivity) table, or in manual its LNA, then mixer, then VGA kept low; an RTL-SDR along its tuner's gain table; a
  HackRF's LNA, then VGA, its amp last and only with the LNA low; a bladeRF's, USRP's or SoapySDR radio's overall gain.
  Each setting is scored by the control channels of the systems on that radio first, then their voice frames lost, the
  weakest system counted twice; a setting that clips is refused. Since a control channel's decoding drifts from minute
  to minute by more than a step of gain moves it, each candidate is compared with the best so far by turns over a few
  rounds, and kept only when it is better by more than twice the rounds' spread. A setting that loses a control channel
  is given up at once, and with `--systems` one that costs another system on the radio more than `--protect` points is
  refused. The candidates go on the radio as trials, never saved: the radio goes back at the end, or `--apply` saves the
  best. Site status says which source each control channel is on (`source`).
- **P25 Phase 2 voice: receiver diversity**, as Phase 1 has. Phase 2 voice channels run a second receiver (CQPSK with the
  CMA equaliser, without decision feedback) beside the first, and each AMBE codeword is taken from whichever copy decodes it
  better. On Phase 2 simulcast systems of both Harris and Motorola infrastructure, about a fifth to a quarter fewer voice
  frames are lost (Harris: 15.5 % → 11.6 %; Motorola: 4.5 % → 3.6 % and 8.7 % → 6.7 %), and no call decodes worse, for
  about 0.2 % of a core more per open Phase 2 channel. It follows the bank's equaliser setting. See
  [research/p25-phase2-diversity.md](research/p25-phase2-diversity.md).
- **A call on the other slot of a TDMA voice channel already open keeps its start.** A new voice channel replays a second
  of air (pre-roll), but a call put on the free slot of one already open (P25 Phase 2, DMR) lost what aired before the
  control channel's grant reached the recorder: its first voice and talker. Every slot is now vocoded, and a slot's
  outputs while no call is on it are kept, a pre-roll's worth; a call put on it takes the latest not named for another
  talkgroup. In a Phase 2 capture, such a call went from 1.3 s to 1.9 s. Vocoding a slot nobody records costs about
  0.2 % of a core while it carries voice.
- **P25 Phase 2 voice heard before the scrambling is known waits for it** (up to 2 s), instead of being dropped: the
  first calls after the recorder starts, before the control channel names the WACN and System ID, keep their start.
- **A conventional channel can be `auto`: whatever is on it.** For a frequency that may carry analog or
  digital, FRS and GMRS's say, the mode `auto` (`any` in a channel file; **Auto** in Setup) runs analog FM
  and the P25, DMR and NXDN receivers on it together and settles on the one that hears its protocol: a
  digital one once it has decoded a couple of frames of voice or two of anything else only a checked frame
  carries, else analog FM two seconds after the channel opened. The call is recorded as what it settled
  on (`voice_mode`, talkgroup, NAC / colour code / RAN as for a channel of that mode), with its analog
  audio whole. Its **Bandwidth** is its analog receiver's (16 kHz for GMRS's 20 kHz channels). It is one
  row to a frequency, without a code, and costs more CPU than a channel of one mode while it is undecided.

## [0.3.8] — 2026-11-14

- **NXDN Type-C: more of a weak control channel decoded, and its loss counted honestly** (#170). A frame whose LICH was
  lost is now tried as CAC too (its CRC decides): on a contributor's captures, one Green Mountain capture went from 1,378 to
  all 1,495 frames and a weak one from 466 to 563, with grants heard sooner. Loss counts the frames the control channel
  sent, as P25 counts lost TSBKs: the slots of a fade too deep for the receiver to follow count as lost (the weak capture:
  563 of 1,495, 38 %, where it said 466 of 792). `tool nxdn` prints the same count beside its per-frame ones.
- NXDN: the framer finds a control channel's frames again after a fade. Its symbol timing could slip in the fade, and on
  the slipped grid the repeating idle frames could pass as valid every time, so it never looked for the sync again.
- **MDC1200 IDs are shown in hex** (#167): four hex digits wherever the dashboard shows a radio (Calls, Listen, the
  Radios card and a radio's page, Tones), its decimal on the radio's page too; the Radios search finds `1C13`, `0x1C13` or
  `7187`. Each call source keeps the signalling its ID came in, and the call JSON's `signal_system` says `MDC1200` or
  `FLEETSYNC`. What's saved stays decimal.
- **Tuning advice keeps RTL-SDRs at 2.4 MSPS.** Past that, an RTL-SDR silently loses blocks of samples once a second
  dongle streams beside it, so advice never goes higher (a rate set by hand stays) and Setup warns about one set above
  it. A centre typed in is advised only within its land mobile band (VHF low, VHF high/220, UHF/T-band, 700/800/900).
- **The IQ corpus keeps captures that decode nothing** (#170). Its check deleted any capture nothing could be decoded
  from, so the ones a no-audio capture rule makes, of the calls that failed, were the ones thrown away. It now checks
  that each recording is a radio's IQ (its spectrum isn't flat as random or compressed bytes are, its samples are
  centred and finite) and keeps it whatever it decodes to, for debugging and for decoders still to be written.

## [0.3.7] — 2026-11-13

- **NXDN Type-C: control loss is the control channel's** (#170). A site's decode rate counted every watched carrier's
  frames, so a voice channel's frames, and a few after each transmission, counted as control messages lost: the dashboard
  and replay showed about 15 % loss where the control channel lost 5.5 %. It now counts the control channel's CAC frames only.
- **NXDN Type-C registrations are decoded** (#170): REG, REG_C, REG_COMM and GRP_REG (message 0x20 and its family, laid out
  as SDRTrunk reads them). Radios' registrations, groups and deregistrations count for units as P25's do: the unit pages,
  plugins' `unit` topic.
- `replay`'s summary names each protocol's own control blocks and site identity (NXDN: CAC frames, SysID and site; DMR:
  blocks; EDACS: messages), not P25's TSBKs, NAC, WACN and RFSS for every protocol.
- **`client.js`: `rec.queryCalls(query)` searches the recorded calls.** The method was called
  `calls`, the name of the array of calls on the air, which replaced it on every `TrunkClient`:
  `rec.calls({ … })` threw `rec.calls is not a function`. `rec.calls` is still the calls on the air.
- **RadioReference paste: rows with a live feed or an encryption badge are read** (#171). A feed's ONLINE badge stuck to the
  number ("4407Online") and an ENC badge that broke a row in two after its mode lost those rows; the Category column is read
  too. One statewide system's paste read 658 of its 922 talkgroups; it now reads all 922. A partly encrypted talkgroup
  (`enc`) stays `Te`, recorded.
- **The dashboard reads as figures, not sentences.** Numbers stand on their own with short labels coloured by status; the
  Data tab's writing settings are a Normal / Low-write choice, the Radios suggestions are figures with Apply all, and the
  rare explanation is behind an ⓘ.
- **An RTL-SDR's gain is set as librtlsdr (and Trunk Recorder) set it** (#163). TRP turned a gain into the R820T's LNA and mixer steps as if
  each step were the same size, so some gains landed on another step than Trunk Recorder's: 34 dB was set as 36.4 dB, 28 as 29.7 and 36.4 as
  37.2. It now uses librtlsdr's measured steps and the nearest of its gains (34 dB: 33.8). The survey's gain suggestions are now the gains
  they name.
- **Every radio says what gain it's set to.** As it opens and as a gain changes while recording, each radio reports the gain it actually runs
  at: read back from a bladeRF, a USRP or a SoapySDR device, and from the steps RTL-SDR, HackRF, Airspy and HydraSDR drivers set. When that
  isn't the gain Setup asks for (the radio's nearest step, or its range at that frequency), the log says so, the RF page shows "set to …" beside
  the gain, and a capture's `diagnostics.json` has it.
- A SoapySDR device's stage gains are no longer undone by a gain changed while recording.

- **Plugins can take a call's voice as vocoder frames.** The `voice` topic (SDK 0.11.0: `Plugin::voice`)
  sends, beside each live `audio` chunk, the frames it was made from, FEC-corrected and in order: IMBE (P25
  Phase 1, ProVoice) or AMBE+2 (P25 Phase 2, DMR, NXDN), each with its bit errors and what the vocoder made
  of it, and the call, talkgroup and who is talking. A plugin can relay them to a digital voice network,
  such as MMDVM hotspots for DMR, P25 or NXDN radios, without decoding to audio and encoding again. Voice
  goes where live audio goes: not to a plugin delayed for the call, and decrypted voice only to plugins
  with `shareDecrypted`.
- **Interfaces can take a call's voice as vocoder frames too.** `listen` takes `voice: true` (and
  `audio: false` for the frames without the PCM): a `voice` message then comes just before each live audio
  chunk, carrying the `voice` topic's chunk as plugins get it. client.js's `listen({ voice, audio })`.
- A call's `.frames.jsonl` (NXDN's frame capture, and `tool sdr --frames`) names each frame's vocoder
  output `kind` (it was `out`) and no longer has `pos`: frame k starts k × 20 ms into the call.

## [0.3.6] — 2026-11-10

- **DMR calls on Motorola systems with restricted access (RAS) are no longer all marked encrypted.** RAS sets a bit in a call's
  link control that was read as encryption, so their audio was dropped or never recorded. A call is now encrypted only when its
  link control's privacy option says so, and RAS private calls are recorded.
- **Capturing a control channel or a call for a bug report is one click.** The RF page's capture card (now **Capture what TRP
  receives**) records one site's control channel for 30 or 60 seconds, the next call on a system or talkgroup, or every radio, and
  says whether it shows a problem. Before, a control channel or call could only be caught by a capture rule set up ahead of time.
  Rules are still there, under **Capture automatically when something goes wrong**.
- A DMR site's control channel captures are each named for their own frequency, not all for one.
- **The recorder no longer checks public DNS servers to see if the internet is up** (#148). It used to connect to
  `1.1.1.1:443` and `dns.google:443` every 15 s, and networks that watch for DNS over HTTPS flagged that as DoH. Now it
  checks nothing by default. The Platform page's **Connections** go by what the plugins already report about the
  services they send to (Broadcastify Calls, OpenMHz, an MQTT broker…), which costs no extra traffic.
- **Choose what to check, and how often,** on the Platform page's Network card: **Hosts to check** (`monitor.checkHosts`,
  such as your router) and how often (`monitor.checkEveryS`, 15 s by default), and the **Time server**. All of them now
  apply at once instead of at the next restart. `monitor.probeHosts` is gone: a list set there is ignored, so set it again
  as `checkHosts`. [What the recorder connects to](docs/configuration/server-and-log.md#what-the-recorder-connects-to)
  lists everything the recorder contacts, and when.

## [0.3.5] — 2026-11-09

- **A call heard on several sites is now one call to plugins and stats, from its first copy's start to its last copy's end.** Before, it was
  reported as ending when the first copy did, could be reported as not recorded while another site recorded it (MQTT published `call_ignored` for
  it), and grants reaching two sites in the same block could hide the call altogether.
- **Conversations off: what one transmission said no longer carries to the next.** An emergency or encryption flag stayed on every later
  transmission of the channel. A talker the air hasn't named yet still counts as encrypted if the last one was.
- **A plugin that falls behind no longer loses a call's start or end,** which could leave a call listed as active.

- **Plugins were never told some multi-site calls ended.** With Conversations off, or when a call reached its maximum length, a call carried on from another site's copy kept that copy's mark. Plugins saw it start but not end, so MQTT's `calls_active` grew until a restart. Recordings weren't affected.
- **Live audio could echo on multi-site systems** (#151). When one site kept a long call while another split the same talkgroup into new calls, plugins got both copies at once. Live audio now comes from one site at a time for each talkgroup, however the sites divide it into calls.
- **Choose where captures go** with **Save captures in** on the RF page's capture card (`diagnostics.captureDir`), so a capture can
  go on a faster disk than the recordings.
- A capture's `diagnostics.json` now records, second by second, each radio's lost samples beside its write queue and slowest
  write and what the disk was doing, to help find the cause of drops during a capture.
- `trunk-pro tool corpus run` now says which calls changed and how, and counts missing control messages by type, in its log and in a
  `.report.md`. A call that gets over half a second shorter is a regression. A new call, or one that runs longer, is `changed` rather than
  `improved`, since it may be a false one.

## [0.3.4] — 2026-11-08

- **Clearer waterfalls** when reviewing a capture: a stronger colour scale, and channel recordings are scaled to what's inside the
  channel's filter.
- `trunk-pro tool corpus` now reads its list of captures from [trunkrecorder.pro/corpus](https://trunkrecorder.pro/corpus), where
  maintainers manage it. `tool corpus promote` and its workflows are gone.

## [0.3.3] — 2026-11-08

- **Capture a known-good sample.** While recording, a card on the RF page records what every radio receives for 30 to
  120 seconds, as SigMF files in `iq-captures/` under the capture directory, with what's needed to decode them again.
  `trunk-pro replay <folder>` plays one back with no other options. See
  [Recordings](docs/guides/recordings.md#capture-a-known-good-sample).
- **A public corpus of recordings.** **Review and send…** on a capture shows what would be published, and sends it only if
  you agree, to [trunkrecorder.pro/corpus](https://trunkrecorder.pro/corpus). The recording and a sanitized description of
  your computer become public for anyone to download and decode. Names, keys, plugin settings, serial numbers and paths are
  left out. See [Recordings](docs/guides/recordings.md#sending-a-capture-to-the-public-corpus).
- **Capture rules.** The RF page can record automatically when something goes wrong: a control channel lost or failing,
  poor calls, a granted call with no audio, clipping, or one healthy sample a day, within a daily limit. They only save
  files on your computer. Rules are JSON with a condition in [CEL](https://github.com/google/cel-spec), and can look back at
  what was received just before. See [Recordings](docs/guides/recordings.md#capture-rules).
- **Regression tools for developers.** `trunk-pro tool corpus` downloads and replays the corpus and compares it with the
  output expected of each version. `replay --tapes` cuts a capture into channel tapes, `tool channel` runs one through its
  decoder alone, and `tool submission` checks a contributed capture.

## [0.3.2] — 2026-11-07

- **HydraSDR RFOne sources** (#116, #127, thanks @auggiesoft). A new source type, `hydrasdr`
  (**HydraSDR** in Setup), drives an RFOne through libhydrasdr 1.1 or newer, installed from the
  [hydrasdr-host release](https://github.com/hydrasdr/hydrasdr-host) (see Other radios).
  - Its gain is set as an Airspy's: a linearity or sensitivity step, or each stage by hand with AGC on
    the LNA and mixer. Gain changes apply while recording.
  - It runs at 10, 5 or 2.5 MSPS, or a lower rate the library decimates to.
  - **Input** picks ANT, CABLE1 or CABLE2 (`rfPort`). The bias-T is on ANT only: Setup and Start say so
    before the radio opens, and a source on a cable input puts the radio back on ANT as it closes.
  - `trunk-pro devices` and Setup list RFOnes with their rates, and a Trunk Recorder config with a
    `hydrasdr` device imports as one. The udev rule covers the RFOne's own USB ID (`38af:0001`, firmware
    v1.0.2) as well as the Airspy's, which it has with the v1.0.0-rc2 it shipped with.
  - An RFOne that libairspy opens as an Airspy source's "first" is now called a HydraSDR RFOne, not an
    Airspy R2.
- **Talkgroups' encrypted share is right again after upgrading.** v0.3.1 counts a talkgroup's
  encrypted calls by the hour, but the hours kept by v0.3.0 were read as all clear: a fully
  encrypted talkgroup showed a few percent on the Radio system page (and no ENC badge) until a
  week had passed. The hours kept before now get their share of its encrypted calls, once.
- **RadioReference's partial encryption is read as partial.** Its page marks encryption with a
  word after the mode, `Enc` for full and `enc` for partial (some clear traffic). A paste took
  both as full, so a mostly-clear talkgroup marked `enc` became `TE`/`DE` and its clear calls
  weren't recorded; it is `Te`/`De` now, and recorded. A badge copied glued on (`TEnc`) no longer
  becomes the alpha tag, and a number with `Online` glued on (`8009Online`) is no longer dropped.
  **A table pasted before needs pasting again** (or the talkgroup's Mode changed to `Te`/`De`) for
  its partly encrypted talkgroups to be recorded.

## [0.3.1] — 2026-11-07

- **Edit a talkgroup's or a radio's names on its page** (#130, #135). On the **Radio system** page,
  open a talkgroup and click **Edit names** (**Name it** when it has none): its alpha tag,
  description, tag and category are saved as you leave each box. Tag and Category suggest the ones the
  system uses already. Open a radio to give it a name of its own; it goes ahead of any patterns in
  the unit names, so it wins. Both apply at once, even while recording, to the live display, the
  calls and plugins. The lists stay read-only, so a stray click can't rename anything.
- **Each talkgroup and unit name says where it came from**: loaded from a file (by name), copied
  from RadioReference, the systems directory, a Trunk Recorder import, or edited by hand, and when.
  Only the last change is kept. A talkgroup's or radio's page says it under its heading, and Setup
  counts them ("212 RadioReference · 3 edited"). Loading a file again only changes the rows whose
  names it changes; Ignore isn't a name. **If a file would replace names you edited by hand, Setup
  asks first.** Setup → Data exports the origins with the talkgroups.
- **Unit names are kept in the store, like talkgroups**, not in the config, so naming a radio no
  longer needs a restart. Setup's **Unit names** field loads, downloads and clears them as before;
  the menu of which names come first stays in the config (`unitNames.mode`). **An existing
  `unitNames.csv` moves into the store by itself** at the first start (the file it's written to
  beside the config is then kept as `<shortName>.unit-names.csv.imported`). Setup → Data counts,
  exports and deletes them.
- **The store upgrades in place**: talkgroups, talker aliases, the radio registry and the dashboard's
  history are kept.
- **A system can prefer one of its sites** (#128). A multi-site system's **Preferred site** (in its
  Sites group) keeps that site's copy of a call heard on several, for every talkgroup that names no
  site of its own, as a talkgroup file's Preferred Site does for one: while it has at least 90 % of
  the best copy's clean audio. Off by default.
- **For interfaces and other tools:** unit names come in `unitNames` messages (rows of `unit`,
  `name`, `origin`) and are set with `setUnitNames` and `setUnitName`; `unitNames.csv` is no longer
  in the config. Talkgroup rows carry `origin`, `setTalkgroups` takes an optional `from`, and
  `talkgroupEdited` says the `origin`. `client.js` has `unitNameRows`, `setUnitNames` and
  `setUnitName`. The plugin SDK is 0.10.0 on crates.io.

- **Export and delete what the store keeps (#140).** Setup → Data has a new card, Export and
  delete, for every system or one:
  - Each table downloads as a CSV file: calls, transmissions, talkgroups, talker aliases, radios
    heard (with their IDs, names, first and last heard), talkgroups heard and the dashboard's
    history. The file is named for the system (or `all`), the table, and the date and time.
  - Ticked kinds are deleted: calls, talkgroups, talker aliases, the radio registry, the dashboard's
    history. They go from the store and from what the running recorder holds. Recordings stay on
    disk, and deleted calls aren't indexed again from them at the next start.
  - Systems removed from the config are listed while the store still keeps their data.
  - Removing a system now asks whether to delete its data too. Yes is the default.
  - **Compact DB** gives the space deleted data left inside the store back to the disk (SQLite
    `VACUUM`, PostgreSQL `VACUUM FULL`), and says the store's size before and after.
  - For other tools: `GET /api/v1/export/{table}` (`?system=<id>`), and the `dataSummary` and
    `deleteData` commands.
- **Setup suggests each source's center and sample rate** (issue #139). For centers typed in as well as
  Auto ones, and for sample rates: whatever reaches every system's needs, then more channels (listed,
  and what each system was heard granting this week, by its calls), then with fewer radios, then at a
  lower total rate (less CPU and USB), without an RTL-SDR past 2.56 MSPS unless that reaches more. Each
  source's card says what to set, and **Use** takes it (back to Auto when Auto would put it there).
  **Apply all** takes them all; the RF page says when there are suggestions, and Start's message names
  the settings that reach what's missed. See [Suggested settings](docs/configuration/sources.md#suggested-settings).
- **Placement needs what Start needs.** A conventional system's channels, and a DMR, NXDN or EDACS site's
  frequencies, are all needed: Auto places a radio over the ones still missing before busier channels
  elsewhere (it took one channel as enough, while Start wanted every one).
- **The radio registry's size and history are settings.** It used to keep 20,000 radios per
  system on every machine, forgetting the least recently heard past that, and a statewide system
  fills that in days. `radioQuery` also returned 5,000 rows at most.
  - `storage.registryRadios` (default 20,000; `0` for no cap) is the radios kept per system.
    Talkgroups and pairs follow it.
  - `storage.registryDays` (default 365; `0` for never) forgets what hasn't been heard for that
    long. That's saved to the store as anything else that goes.
  - Both are in Setup → Data and apply at once, in both builds. Platform → Storage shows each
    system's registry against them.
  - A `radioQuery` `limit` goes up to the cap, and its `summary` gives the caps (`caps`).

- **Plugins can follow a call as it runs.** The `call.update` topic (SDK 0.10.0: `Plugin::call_update`)
  sends a call again whenever any of it changes before it ends: another radio talking (its `sources`
  gain it), an emergency, encryption, a patch, whether it's recorded. TRP had these all along (its own pages use
  them); only `call.start` and `call.end` reached plugins, so one showing who's talking learned of
  the second talker only once the call was over.
- **Plugin settings can be sliders.** A number marked `x-slider`, with a `minimum`, `maximum` and
  `multipleOf`, is drawn as a slider in those steps with its value beside it (a volume in 0.5 dB steps),
  saved once it's let go, as Setup's gain sliders are.
- **Plugins can take TRP's log.** The `log` topic (SDK 0.10.0: `Plugin::log_line`) sends each line
  TRP logs, at the log's level, as the console prints it, with its time, level and system: a
  plugin can pass the log on, to MQTT or a chat channel. A plugin isn't sent its own lines.
- **A plugin can save its own settings.** `settings.save` (SDK 0.10.0: `Host::save_settings`, answered to
  `Plugin::settings_saved`) saves some of a plugin's settings as if they were typed in on its form: the
  config is written, every browser's form shows them at once, and the plugin gets them back as
  `settings`. A plugin that sets itself up from elsewhere (a chat bot's own setup commands) keeps the
  form in step, and one can fill in names for the IDs a user gives. A save that would restart the
  plugin is refused (it takes settings as it runs, runs as one copy, has no per-system settings, and
  keeps what it needs set), the same rule that decides whether a user's edit restarts it. Fields marked `readOnly` are shown on the form, not edited; a read-only web address
  has a button that opens it in a new tab (labelled by `x-open`) and one that copies it.
- **Talkgroups and radios are named one way everywhere.** The Radio pages named a radio by the
  aliases heard alone, ignoring a system's unit tags and their mode (user names first, aliases
  first, user names only), so they could show an alias the calls didn't. Plugins' unit events and
  the Decode page's patches and carriers named a talkgroup from the system's talkgroups alone,
  missing what a conventional row names it. Both now go through the one name book the Radio pages
  use.
- **A tone names its talkgroup, as its call does.** Plugins' `tone_pattern` events took the
  talkgroup's name from the system's talkgroup list, which a conventional system's channel names
  aren't in, so a page there came with no name ("TG 1") while its recording had one. The tone now
  takes the name its call has, and the log line and the dashboard's event feed name it too.
- **A control channel is alive only when it says so, every protocol alike.** One rule for a good block
  (something decoded cleanly, an idle one too, or a message): DMR's idle control blocks now count, so its
  site stays locked between calls. A watched site of another system no longer counts as locked or feeds
  AutoTune, and an EDACS site whose control channel goes quiet is lost after 1.5 s, as DMR's and NXDN's
  are, where it stayed "locked" forever. An EDACS site is believed once its ID has been heard three
  times in a row, not from the first (a misread one could say it was another system).
- **On a P25 system, a Phase 1 voice channel naming another talkgroup ends the call there**, as Phase 2's does: the
  site gave the channel away by a grant not heard, and the next talkgroup's talkers and cipher would
  otherwise be taken for the call's.
- **DMR and NXDN share their channel rules.** A frequency is one channel everywhere it's learned (a DMR
  channel announcement could leave two channels on one frequency, and a kept table was read back without
  the check); a voice carrier counts as the site's by the same rule (NXDN took any carrier before it knew
  the site's RAN).
- **Call times follow the computer's clock while recording: no more "Stop and Start again".** A
  recording runs on its own clock, the clock at Start carried on by one that never jumps. On macOS
  that clock runs at the crystal's rate rather than the corrected one, so on a busy, long-running Mac
  call times crept seconds away from the right time (a red Platform light past 5 s) until the next
  Start. Now the times given out (calls, their talkers, unit events, status, plugins) are corrected
  to the clock as it is now, on every platform. A call keeps the correction it began with until it
  ends, so its length, its talkers' times and its copies' shared name (multi-site) hold even when the
  clock is stepped during it. The drift is still shown on the Platform page, but no longer warns.

- **Conventional calls follow the system's recording rules, as trunked calls do.** A talkgroup the
  talkgroup file marks Ignore isn't recorded (its call is still shown), nor an unlisted one with
  `recordUnknown` off (a row's own name lists it); `conversationMode` off makes each transmission a
  call; a call past `maxCallS` carries on in the next with its talker; a call ends `callTimeoutS` after
  the recorder last heard it, not up to 0.4 s early by the air's clock; and a capture's last frames
  bring their talkers, cipher and decryption with them, not only their audio.
- **"Decrypted" and "encrypted" are one rule each.** Live audio, tone patterns and the saved call say
  the same about a call's decryption (a call's last tone pattern could say otherwise); a grant or update
  saying a call is encrypted leaves that transmission out of the audio, as the voice's own link control
  does.
- **"Change requires restart" is the recorder's call, and right.** The recorder holds each edit against
  the config the run started with and tells the page, so the banner no longer comes up when the recorder
  learns an FCC call sign mid-run, and is right in a page opened after the edit (the browser build's worker
  does the same). A gain changed while recording goes to the radio it names even after sources were moved
  in Setup, and a source added in the same save no longer holds it back. A run's error clears when the
  recorder starts again, from another browser too. A conventional system with no channel on no longer
  has its key source read at Start.
- **A source can have a name.** `name` on a source (**Name** in Setup) is shown beside its number, as
  "Source 2 (Whip)", wherever a source is named: Setup, the RF page, the survey, to-dos and the log (which
  now count sources from 1 everywhere, as Setup does). It only names it: renaming one while recording takes
  effect at once, with no restart, and pins (`receiveOn`) keep naming the radio by its label.
- **A call's `source_num` is the radio it was heard on.** It was always 0; now it is the
  radio's position in `sources` (counting from 0: Setup's Source 1 is 0), in the call JSON, the call
  store, plugins' calls and the file name's `{source_num}`. A call on a system or channel kept on a
  source names that source, though another reaches it too.
- **A system or a conventional channel can be kept on particular sources.** `receiveOn` on a trunked
  system (**Receive on** in Setup, with two or more sources) names the radios, by label (`"RTL-SDR SN 200"`),
  its control channels and voice channels may be received on; on a conventional channel (a **Source** column
  in its table) it is that frequency's. Empty, as before, is any source that reaches it. A pin follows its
  radio when sources are moved; one naming a radio no longer there stops Start (rather than another
  standing in). Auto placement, Start's checks, Setup's coverage chips and the dashboard all go by it.
- **Auto mode places every radio a wide site needs.** Start's auto centres, the first-run guide and the
  survey's suggested centre are one placement: control channels first, then the most channels still out
  of reach, then a spare alongside the others. A site wider than one radio (an 800 MHz P25 system needing
  four RTLs at 2.4 MSPS) gets them all, where sources after the first used to be left without a centre.
- **The dashboard notes a source nothing needs**: one that reaches no listed channel the others don't, and
  that no call has used this run, says it can probably be removed.
- **AutoTune's "Set correction to" is offered once.** It's the recorder's figure, against the ppm the radio
  runs with, so clicking it again doesn't move it again; a new ppm says it applies from the next Start.
  The dashboard and Setup show each source's own radio's settings and measurements after sources are
  added, removed or moved, and the restart banner knows a page opened after an edit.

## [0.3.0] — 2026-11-01

- **A plugin slow to describe itself is asked again, not written off.** On a busy or just-booted
  machine a plugin can take longer than 10 s to answer `--describe`; it's now asked again with 30 s,
  and a run out of time isn't remembered (it's asked once more next time) as a broken plugin was
  until it changed. When it fails, the message says what it printed and wrote to stderr, and how
  busy the machine was (CPUs; on Linux the load average and uptime).
- **RTL-SDR dongles with an Elonics E4000 tuner open natively.** The built-in driver
  (`rtlsdr-nusb`) now drives the E4000 as well as the R820T and R828D, so these dongles no longer
  need a SoapySDR source. It runs the E4000 at zero IF, as librtlsdr does; its IF filters follow
  the sample rate, and a manual gain is the nearest of librtlsdr's steps from -1 to 42 dB (prefer
  manual: the tuner's own AGC sits low). It covers about 52–2200 MHz except a gap near
  1090–1230 MHz where its PLL doesn't lock; every P25 band is clear. Tuning to the gap is an
  error, as before for frequencies a tuner can't reach. The tuner code is ported from osmocom
  librtlsdr's `tuner_e4k.c` and is GPL-2.0-or-later (`crates/rtlsdr-nusb/LICENSE-GPL-2.0`).
  `cargo test -p rtlsdr-nusb --test hardware e4000 -- --ignored` checks an attached one.
- **Live audio in stereo, through an interface's own sound chain.** `client.js`'s
  `LivePlayer` has `pan` (left -1 to right 1) beside `gain`, both settable while playing
  (`player.pan = -1`; they glide, no clicks), and `skip()` drops the call playing. It
  plays into the page's one audio output, `audioOut()`, or into an `output` node an
  interface builds on it (an EQ, a visualizer's analyser, a master volume), so players
  mix: a player per call or per talkgroup, each with its pan, hears several calls at once
  (`wall.html?stereo`). The dashboard now plays live audio with this same player, so
  every interface gets its care for Safari (resampled, woken after tab switches) and
  a backlog over 3 s is dropped instead of played late.
- **A call store: every recorded call indexed, and found by talkgroup, radio or time** (#100,
  from #102 and #103 by auggiesoft). Each finished call is a row in `trunk-pro.sqlite`, beside the
  config.
  - A talkgroup's and a radio's Radio page list their calls, a page at a time, as far back as the
    store keeps them, and each plays from there. "Load older" on the Listen page pages back the
    same way, with no 24-hour limit.
  - The latest calls are in every answer at once; the store commits them in batches behind.
  - **`storage.retentionDays`**: how long calls stay in the store, 120 days by default (0: all).
    The recordings and their JSON files aren't touched.
  - **`storage.commitSeconds`**: how far apart the store's commits are under load, 300 by
    default (10 to 3600). Each commit writes whole pages, twice, so fewer is gentler on SD cards
    and eMMC: on the Pi's eMMC a busy system's store writes 0.21 GB a day at 300, 0.61 at 60
    (`db::tests::write_budget`).
  - The first start indexes the calls already in the capture folder, in the background; later
    starts check the last two days for calls recorded while it was off.
  - **Where it's kept** (`storage.backend`): `sqlite` (the default, beside the config: a Pi to a
    mid-size server), `postgres` (a PostgreSQL server, `storage.url`: years of history, your
    own backups and replication). Setup's Recording tab has the choice.
  - A store that can't be opened (a full disk, a server not reachable, another recorder using
    it) is left off: recording, the call list and every query go on from the recent calls.
    Nothing else is kept meanwhile (talkgroups, aliases, the radio registry, the dashboard's
    history); every connection is told.
  - **Systems have ids.** Each system in `config.json` gets an `id` the first time it's read,
    kept across renames and never given twice (`nextSystemId`). The store keeps everything by
    it, so a renamed system keeps its calls, talkgroups and registry.
  - **A call is kept once in the store.** Its record's fields are columns, its radios rows of
    their own, and the lists nothing searches one JSON document. The call's `.json` file stays the
    truth.
  - **Paging by cursor (breaking).**
    - `callsQuery` takes `cursor`, which is the last page's `next`. `callsResult` is
      `{ id, entries, next?, error? }`, and `history` carries `next` too.
    - Calls are ordered by start, then path, and every page is one query.
    - `olderCalls` is gone; the Listen page's "Load older" goes on from the history's `next`.
    - Plugins: `CallsQuery.cursor` and `CallsPage.next`, the request number beside them
      (`Plugin::calls(request, page)`).
    - With the store off, `GET /api/v1/calls` answers from the recent calls (its `error` says
      so), as `callsQuery` does, rather than 503.
    - A talkgroup or radio asked for without a system is looked for in each configured
      system.
  - **A database always: the `files` backend is gone (breaking).** `storage.backend` is
    `sqlite` (the default) or `postgres`, and talkgroups, aliases, band plans, the registry and
    the dashboard's history are always the store's.
    - The store's settings have a Setup tab of their own, **Data**. The dashboard's Platform page has
      a **Storage** view: each table's and index's size, its rows, how they've grown, and what the
      store writes to disk a day (Linux; PostgreSQL: its server's log).
    - **`storage.radioIndex` and `storage.talkgroupIndex`** (Setup → Data: "Calls by radio" and "Calls
      by talkgroup", both on by default) are the indexes behind a radio's and a talkgroup's call list
      (the Radio page, and `callsQuery` / `/api/v1/calls` / plugins asking by `unit` or `talkgroup`).
      Off, that list is its recent calls. On a busy system the radio index is most of what the store
      writes (on a Pi's eMMC, a call a second all day: 1.6 GB a day with it, 0.8 without); the
      talkgroup index is about a third as much.
    - **`storage.lowWrite`** (Setup: "Low-write mode") is for SD cards: no call index (the call
      list is the recent calls), the dashboard's history by the hour only, and a commit an hour.
    - A store that can't be opened is said to every connection, and nothing is kept meanwhile.
    - A talkgroup edit that couldn't be saved is told to the browsers.
    - SQLite copies what can't be made again (systems, talkgroups, aliases and other documents,
      the radio registry) to `trunk-pro.backup` once a day.
  - **Breaking, while in beta: little is carried over.**
    - **Talkgroups are:** each system's `<shortName>.talkgroups.csv` beside the config (and an older
      config's `talkgroupsCsv`) is read into the store at the first start, and the file renamed
      `….imported`. A system the store already has talkgroups for keeps them (its file is renamed
      `….unused`).
    - **So is the config:** `storage.backend: "files"` reads as the default (SQLite), and the
      config is saved without it (the old one kept as `config.json.before-sites`).
    - **Nothing else is.** The other flat files (`radio/`, `*.units.csv`, `*.bandplan`,
      `conventional.heard.json`, `tune.json`, `sharing.json`, `stats/`) aren't read; they're left as
      they are. Talker aliases, band plans and the radio registry are learned again on the air. A store of another schema version is set aside (SQLite: renamed
    `.v<n>-<time>`; PostgreSQL: its tables made afresh) and a new one started; the call list is
    rebuilt from the recordings' `.json` files.
  - **Talkgroups are kept in the store as rows**, one per talkgroup with its columns typed (a
    call's talkgroup name is a SQL join away). An Ignore or name change writes only that row and
    commits at once. **Load CSV…** and **Download** in Setup are the import and export. A
    downloaded file keeps each row's order, the comment line directly above it and any columns
    of its own; other comment lines and the original delimiter aren't kept (it's written with
    commas). Talker aliases are rows too (`units`), and only the ones that changed are written.
  - **The dashboard's history goes back a year, not a week** (`storage.statsDays`, 365 by default;
    0 keeps it all). The Platform, RF and Decode pages' charts offer 30 days, 90 days and 1 year,
    as far as the store keeps. Each series is kept by the hour, and only the last day by the
    minute in memory. A longer chart asks the store for its hours and gets a few hundred points a
    series whatever the span, so neither the recorder nor the browser holds the history. On the
    Pi's eMMC the store writes about 17 MB a
    day for it. `hello.capabilities` has a new `history`; `statsQuery` takes `30d`, `90d` and `1y`.
  - **What a recording learns between runs is kept in the store too:**
    - the radio registry;
    - talker aliases;
    - band plans;
    - conventional codes heard;
    - AutoTune's scores;
    - sharing's state.

    The radio registry is appended as each
    15 minutes' changes and written whole once a day, instead of whole every 15 minutes. On the
    Pi's eMMC a busy system writes 0.10 GB a day instead of 0.44 (`db::tests::registry_write_budget`).
    The browser version saves the registry in the same shape, so a registry it saved before
    starts afresh.
- **Reporting views in the store:** `calls_report`, `transmissions_report` and `stats_report`
  give calls, radios and the dashboard's hours with names and timestamps, for the `sqlite3` shell,
  Grafana and the like (docs/configuration: "The store"). PostgreSQL's big tables are vacuumed
  and analysed sooner.
- **Calls by talkgroup, radio and time, for interfaces and plugins:** `callsQuery` on the
  WebSocket (`client.js`: `rec.calls({ … })`), `GET /api/v1/calls`, `/api/v1/calls/<path>` and
  `/api/v1/storage` over HTTP (`docs/api/calls.openapi.yaml`), and for plugins `calls.query`
  (Plugin SDK 0.9.0: `Host::calls`, answered to `Plugin::calls`). One query behind them all.

### HackRF

- **HackRF One is a source of its own** (`"type": "hackrf"`), driven directly over USB like an
  RTL-SDR: nothing to install, and it works in Docker. Gain by stage (`lnaDb` 0–40 in 8 dB steps,
  `vgaDb` 0–62 in 2 dB steps, `amp`, off by default because it overloads near strong signals),
  `biasTee`, `ppm`, `autoTune`, 1 to 20 MSPS. It needs firmware 2021.03 or newer; an older one is
  refused when opened, with a message to update it (`hackrf_spiflash`). A SoapySDR source with
  `driver=hackrf` still works, for a rad1o or SoapyRemote — and on Windows, where the built-in driver
  isn't available yet. The Linux udev rule now covers HackRFs
  (`1d50:6089`, `1d50:604b`) and the USRP B206mini (`2500:0023`).

### RTL-SDR

- **Smaller USB transfers by default**: 128 of 16 KiB (2 MiB in flight) instead of 8 of 256 KiB.
  The advice, and the log warning, to set `bufLen` to 65536 with 4 or more dongles on one bus is
  gone; `bufLen` and `buffers` are still there to override. Trunk Recorder's `buflen` still
  imports.
- **A retune or gain change no longer disturbs the signal.** The dongle's output is halted for a
  moment and only the tuner is changed, without the demodulator reset that used to dent the signal
  for hundreds of milliseconds. The chip's own count of dropped samples is read at each halt and
  reported.
- **A USB stall is recovered in place**, not by reopening the dongle. Requests the chip refuses are
  retried (some Linux hosts refuse demodulator writes without a recent read), and a PLL that won't
  lock tries the neighbouring divider. Writes known to wedge a dongle until power is removed are
  refused by the driver.
- **Fixed: after a retune, every block re-reported the samples dropped so far** (a running total
  read as each block's own), so the decoders were fed that much silence again and again. Mostly
  seen in the survey, which retunes.

### USRP

- **`wireFormat`** (**Wire format** in Setup): `sc16`, `sc12` (B200 / B210 / B200mini / B205mini)
  or `sc8`. Left blank, a B2xx on a USB 2.0 link above 8 MSPS gets `sc12`; the link speed is
  detected and logged, with a warning when `sc16` is used at a high rate on USB 2.0.
- **A bigger receive buffer**: `num_recv_frames=1024` (about 260 ms at 8 MSPS; was 256), also for
  SoapySDR `driver=uhd`. Device arguments can still set their own.
- **No sidebands around strong signals on a B2xx.** When UHD would run the master clock at the
  sample rate (sidebands 270–310 kHz either side of strong carriers), it is doubled, unless the
  device arguments set `master_clock_rate`.
- The B206mini needs UHD 4.9 or newer (Debian trixie's package is 4.8).

### Every radio

- **Opening a radio has a deadline** (5 s for an RTL-SDR, HackRF or Airspy; 15 s for a bladeRF or
  SoapySDR device; 30 s for a USRP), as does a driver's search. A radio whose firmware is stuck now
  says "isn't answering (its firmware is stuck): unplug it and plug it back in, or power-cycle its
  USB hub", and no longer keeps other radios from opening.
- **A stuck USB stream is noticed.** An RTL-SDR or HackRF that sends the same samples over and over
  (the waterfall stands still), or far more than its sample rate, is reopened.
- **A slow computer no longer overflows a radio's own buffer unseen.** If the queue to the decoder
  is full, the block is dropped there, counted as dropped samples and the gap filled.
- **Real-time priority** for receive threads (and the driver's USB threads) on macOS and Linux. On
  Linux it needs `CAP_SYS_NICE`; if refused, the log warns once with
  `sudo setcap cap_sys_nice+ep $(which trunk-pro)` (again after each update). File capabilities
  make the loader ignore `LD_LIBRARY_PATH`: if UHD or SoapySDR are found only through it, name
  them with `TRUNK_PRO_UHD` / `TRUNK_PRO_SOAPY`, or skip `setcap`.
- **A USB transfer refused for lack of memory on Linux explains `usbfs_memory_mb`** and how to
  raise it.
- **The sample clock behind call timestamps uses a phase-and-rate loop**, and each source's status
  reports `clockPpm`, the radio's crystal error against the computer's clock. The RF page shows it.
- **Device discovery no longer probes an RTL-SDR the app is recording from**; it shows as
  "recording" (fixes the "interface is busy" log entries of issue #106).

## [0.2.11] — 2026-10-27

- **Saving never holds up recording or a click.** Large systems on slow disks (SD cards) waited on
  whole-file writes: an Ignore click could take seconds, and the recording paused while talker
  aliases, heard codes or the radio registry were written.
  - Everything kept beside the config is now written on a thread of its own. If a file is
    queued several times, only the latest copy is written.
  - A talkgroup edit is told to every browser right away, and its file is written afterwards.
  - The conventional codes heard (`conventional.heard.json`) are written once a minute instead
    of after every call.
  - Talker aliases, sharing and band plans are written within 10 s of a change. The radio
    registry is still written every 15 minutes.
  - Everything is written when recording stops.
  - The browser version saves on the same schedule.
  - A page that connects gets the latest heard codes from memory, not from the file.

  What's next for storage, including SQLite, is in `research/storage.md`.

- **An Ignore click, or a talkgroup's name edited, changes just that row.** Before, the whole
  talkgroup file was sent, rewritten and sent to every browser. The new `setTalkgroup` command
  and `talkgroupEdited` message are in the API docs, and `client.js` handles them. Several clicks
  in a row end where the last one left it, also with another browser editing at the same time, and
  an edit made while the connection was down is sent again.
- **Setup says whether your changes are saved.** "Saving…", "All changes saved" or "Couldn't save"
  shows beside its tabs. A file the recorder couldn't write in the background is reported too.
- **Plugin settings that would restart a running plugin wait for Apply.** Discard drops them.
  Plugins that take settings while running, and anything changed while not recording, save at
  once.
- **The Airspy gain sliders are saved once you let go**, not at each step dragged through.
- **The radio registry tracks what changed per row**, for storing it a row at a time later.
  `research/storage.md` measures the ways to store it on the Pi, including issue #100's SQLite
  design (`tools/storage-bench`).
- **Settings are saved once you finish typing, not per letter.** A text setting in Setup (a name,
  a short name, a path, a plugin's settings…) is saved when you leave the field or press Enter.
  Escape puts it back. Before, each pause in typing was a save: a system's short name typed as
  "fire4a" renamed it to f, fi, fir… on the way, moving its talkgroup file each time, and a
  plugin's settings restarted it on each pause. Switches and menus still act at once.
- **Phase 2 and DMR `.sdr` files play in MimoSDR.** A Phase 2 frame's symbols were stored as the
  dibit rather than its quadrant, so MimoSDR's player (and anyone else's) misread most of them; and
  frames our vocoder repeated or muted were stored as heard, so other players played them. They're
  now marked unheard, for the player to conceal: Phase 2 frame by frame, DMR a burst (three frames)
  at a time. Phase 1 files were already right. `.sdr` files saved before this keep the old Phase 2
  layout; `trunk-pro tool` still reads only the new one.
- `sdr-stream` (the `.sdr` container) now comes from crates.io instead of a pinned git commit, the
  same code. It declares Rust 1.99, so **building from source needs Rust 1.99 or newer**.
- A test plays our `.sdr` files through MimoSDR's own player (`sdr-decode`) and checks each call's
  loudness follows ours: synthetic Phase 1, Phase 2 and DMR calls always, and with
  `TRP_SDR_DIR=<dir>` every recorded call in a directory (`cargo test -p trunk-core --test mimosdr`).

- **Which sites of a system can be heard here** (from #95, by Bill Johnson). Find my system can look
  for a system you know of instead of sweeping the bands. It listens to just that system's
  frequencies and says, site by site, which it heard: **Heard**, **Another site**,
  **Unconfirmed**, **Not heard** or **Not checked**, with why, coloured by how well each decoded.
  - **Check sites** on a system in Setup → Systems. Afterwards, **Turn off the sites not heard**.
  - **Check which I can hear** in the directory import. Afterwards, **Import the sites heard…**.
  - **RadioReference sites exports** (`trs_sites_NNNN.csv`) import through Setup → Systems →
    **Import…**: choose the kind of system, and optionally tick only the sites within some miles of
    a city or ZIP code.
  - **Licensed systems no one has shared** are now found by listening to their licensed frequencies
    rather than sweeping whole bands.

  Every frequency checked is probed, whether or not a carrier stands out there, with only the
  system's kind of receivers (about a third of the CPU), and its carrier is metered. A wide radio's
  probes are shared out over half the computer's cores. **Listen to each frequency for** sets how
  long: 5 s by default, 1 minute for DMR. The sites are judged together: a frequency several sites
  list confirms none by itself, and a DMR site of another kind of trunking than the rest is a
  neighbour, not the site. Command line: `trunk-pro survey --freqs 451.175,452.175 --type dmr`.

- **Scanning on a spare radio while recording.** Find my system can scan with a radio that's plugged
  in but no source uses, while the others keep recording. It's listed under **Radio** as *(spare)*,
  and a check started while recording uses one. A radio a source names is refused. `trunk-pro
  survey --radio '{…}'` scans with any radio, written as a source in `config.json`.

- **The survey recognises EDACS control channels**, and their site ID, alongside P25, SmartNet, DMR
  and NXDN.
- **Talkgroups, chosen the same way everywhere.** The uploaders (OpenMHz, Broadcastify, Rdio
  Scanner) have a **Talkgroups** menu on each system's card: **Every talkgroup**, **Only some** (with
  **Except these**) or **All but some**, with the lists shown only when they apply. Lists take
  numbers, ranges (`1000-1099`) and patterns (`507*`), with commas, spaces or semicolons between;
  the form flags an entry that isn't one of them, and the plugin won't start with one. **Breaking:**
  lists saved without a menu choice no longer apply; choose **Only some** or **All but some** on the
  card. Trunk Recorder's talkgroup list names (`broadcastifyAllow`, `…Whitelist`, …) are no longer
  read from a plugin's settings. **Import Trunk Recorder config…** sets the menu from the allow / deny lists it brings over. See
  [Choosing talkgroups](docs/configuration/plugins.md#choosing-talkgroups). OpenMHz 0.1.7 gains
  talkgroups; Broadcastify 0.1.7 and Rdio Scanner 0.1.6 move to the menu.

- **A delay for all but some talkgroups.** A plugin delay's **Talkgroups** is the same menu: every
  talkgroup, only some (less any excepted), or all but some (`exceptTalkgroups`). "Thirty minutes
  for everything on dcfd but 1001" is one rule.

- **Fixed: a range typed with spaces** (`1000 - 1099`) in a delay or a signal's talkgroups was saved
  as three entries, and matched nothing. It's one range now, as the recorder reads it.

- **Plugin SDK 0.8.0:** `Talkgroups` (the menu and its lists, for a `SystemConfig`),
  `TalkgroupFilter::parse`, `filter::talkgroup_list` and `check_talkgroup`, and the form's
  `"x-talkgroups"` hint. `TalkgroupFilter::describe` reads "only 507*; except 50799" / "all but 9".

- **The waterfall reads the frequency under the pointer.** Hover over a source's spectrum or
  waterfall to see the frequency there. Near a signal, the readout snaps to its peak and says how
  far over the noise floor it is. It works on the waterfall's history too, so a conventional
  channel that keyed up and went quiet can be identified without taking the recorder offline.

- **A switch for the network checks** (#37). The Platform page's Network card has a **Checks**
  switch (`monitor.networkChecks`, on by default): off, the recorder stops connecting to the
  internet check hosts every 15 s and asking the time server every 15 minutes, for a computer whose
  connection something else already watches. `probeHosts` and `timeServer` are kept for when it's
  turned back on. Applies at once.

## [0.2.10] — 2026-10-25

- **EDACS and SmartNet control channels lock every time** (#76). The 2FSK receiver (SmartNet,
  EDACS, ProVoice) keeps each tone's level as the mean of the symbols decided on its side. After a
  strong transient (a channel's first moments, a burst of interference several kHz off) those levels
  could settle wrong and never recover: one pulled most of the way to the other, or one past the far
  tone, the midpoint far off the carrier, a quarter to half of the bits wrong. EDACS (three samples a
  symbol) got there from its own start-up: no messages from a strong control channel, or no ProVoice
  audio, about one channel in fourteen, and the engine tests failed on Linux on aarch64 (Raspberry
  Pi). SmartNet got there after a strong burst off frequency. The levels are now watched against
  the quantiles of the last symbols, which don't depend on the decisions, and start again from them
  when they've walked away. On healthy signals nothing changes: the reference captures replay
  identically and weak-signal decoding is the same. The level fit is shared with the C4FM receiver
  (P25, DMR, NXDN), whose levels already start again from the quantiles every block.

- **Multi-site: the best copy of each transmission** (replaces #75; thanks to photounit for
  working out the problem). A system's sites don't always agree on what a call is: one keeps a
  voice channel through a conversation while another grants each transmission its own, so their
  copies didn't line up: transmissions were uploaded twice, or dropped with a shorter copy. Now:
  - **Conversations** (`conversationMode`, per system, on by default) can be turned off: each
    transmission is then a call of its own on every site, and the best copy of each is kept.
    Setup suggests it for a system with several sites.
  - A copy is dropped only when the copy saved holds all of it (the same time and talkers,
    decoded at least as well); anything else is saved too: better a duplicate than a
    transmission lost. A conversation has one copy from each site, so copies never chain.
  - Every call JSON has a `transmission_id` (`<shortName>-<talkgroup>-<radio>-<start ms>`), the
    same on every copy of one transmission saved.
- **The RAM spool in the service's own folder** (#88). Run as a systemd service with
  `RuntimeDirectory=` (the shipped `trunk-pro.service` now has it, with
  `RuntimeDirectoryPreserve=yes`), the Linux spool is `spool` in that folder under `/run` (using
  at most half of it) instead of `/dev/shm`, where systemd's `RemoveIPC` deleted it whenever
  someone logged out of the account it runs as, with the calls waiting in it for their uploads.
  docs/install/linux.md has a section on running it as a system service of your own.
- **Plugins can have a page of their own, buttons, and settings that change without a restart.** A
  plugin's manifest can ask for a page (`page`), listed under Plugins in the navigation, where its
  lists of settings are cards of their own, each item one line until opened, beside its log; for
  buttons elsewhere, such as a **Notify** on each of a system's signals in Setup that adds an item
  to its settings (`contribute`); and to be sent new settings as they change (`live_settings`)
  rather than every plugin restarting. Settings forms can tick systems, signals and lists of
  choices, name another list's items (`x-ref`, following renames), title and fold list items
  (`x-title`), and have buttons (`x-actions`) that ask the running plugin to do something, such as
  send a test, and show how it went; items can sum themselves up (`x-summary`), fields show only
  when they apply (`x-when`), and tones can be typed in with ▶ (`x-tones`). SDK 0.7.0:
  `Plugin::action`, `Plugin::settings`.
- **Plugins hear radios' and talkgroups' names** in their live events, looked up as each event is
  sent (as a call's JSON has them): a call's radios (`sources[].tag`), radio activity (`tag`, and
  the talkgroup's `alpha_tag`) and tone patterns (`src_tag`). No need to remember them from calls.
- **Airspy sample rate fixed** (#74, by photounit). The rate is now set by its IQ value even though
  real samples are streamed, so libairspy sends it as an index, which every firmware takes. Before,
  the doubled rate was sent by value, which firmware before v1.0.0-rc7 refuses. Worse, a Mini at
  3 MSPS asked for 6 (its first rate), so it ran at twice the rate it was set to.
- **Each radio says what it is and the rates it runs at** (#90, by auggiesoft). Setup lists an
  Airspy as "Airspy R2 · SN …" or "Airspy Mini · SN …" (from its firmware string: both report the
  same board id) and offers the rates that Airspy runs at. A bladeRF and a SoapySDR device say so
  once a source has opened them. Picking a different radio moves the rate to one it runs at, and a
  rate it can't do is flagged in Setup. A source refuses such a rate with one message for every
  kind of radio: "this Airspy R2 runs at 10 / 2.5 MSPS, not 6: pick one of those in Setup →
  Radios". A new Airspy source found by the setup guide starts at one of its rates.
- **Radios open one at a time.** libairspy (and librtlsdr, libhackrf) find a radio by opening every
  one of theirs, and skip any they can't open, so two sources starting together, or a device search
  beside one, could miss a radio (`AIRSPY_ERROR_NOT_FOUND` until the retry). Opens and searches
  for Airspy, bladeRF, RTL-SDR and SoapySDR radios now share one lock (the one SDRplay radios
  already used). An Airspy is opened to ask its model once per run, not on every page load.
- `trunk-pro devices` shows each Airspy's model and rates (and a bladeRF's once known).

- **Setup's FCC licenses fold.** A system's (or conventional system's) **FCC licenses** section
  folds to its name and a line ("20 frequencies, 5 call signs: …"); it starts folded once it has
  more than six, and remembers being opened or folded in this browser, as the cards do.
- **Pages, alert tones, DTMF and Morse IDs as call metadata** (#82, by taclane; #86). Every call's
  voice is searched for in-band tones: P25 Phase 2, DMR and NXDN tone frames name them exactly (as
  the vocoder plays them), and P25 Phase 1 and analog calls are measured. The call JSON lists them
  (`tones`) and what they make up (`tone_patterns`, each with `text` in words: a two-tone page with
  its timing format and likely paging codes, a long tone, a warble, a DTMF or KNOX string, a Morse
  ID). Each system's page has a **Tones** card listing what was heard, with ▶ to play it in the
  browser (again to stop) and **Add** to name a pattern as one of the system's **signals** (`signals`
  in its config, edited in Setup under the system's **Signals**). A tone counts as a signal's within
  ±1.5 % when measured in the audio and ±(15.7 Hz + 0.5 %) from tone frames, widened by its
  `extraTolerancePct`; the editor says what that comes to and which paging tones (any plan's) it would
  take in too. Calls that carry a signal list it (`signals`), the dashboard's event feed shows it, and
  plugins subscribed to `tone_pattern` hear every pattern as it ends, with the signals it is (one heard
  in decrypted voice only by plugins with `shareDecrypted`). Start refuses a signal it can't use.
  `trunk-pro tool tones` reads them out of saved calls (`.sdr`, `.frames.jsonl` or `.wav`).
- **In-band signalling is one path.** Analog unit IDs (MDC1200, FleetSync), CTCSS/DCS and the new
  tones are each a detector a call runs over its audio, and a call's recording is one type,
  trunked or conventional. Talkgroup lists everywhere (delay rules, signals, plugin filters) take
  numbers, ranges either way round and patterns alike: plugin filters now take ranges too.
- **Breaking, plugins:** SDK 0.7.0. The topic is `tone_pattern` (`TonePatternEvent`, the call JSON's
  `TonePattern` with the call's context); `TonePattern` gained `text`. KNOX signals are `knox: true`
  (no `KNOX ` prefix in `digits`).
- **A chart's values on hover sit beside the crosshair, not on the line** (#79). They covered
  the very peak you were trying to read; now they're to one side of it (the left past the
  middle), in the half of the chart away from the line. The activity-by-hour heatmap's tooltip
  likewise opens toward the middle instead of running off the card's edge.
- **A RAM spool deleted while running is made again, and said** (#88). On Linux, systemd's
  `RemoveIPC` (on by default, Raspberry Pi OS included) deletes a user's files in /dev/shm when
  their last login ends, so a recorder started over SSH lost its spool when that session closed:
  every call after was reported as **The RAM spool was full** and the spool's meter and charts
  went. It's now made again (a try a minute while that fails); calls turned away meanwhile
  aren't counted as full; a `spoolRemoved` event, and the Computer card and Platform page say
  how to stop it: `sudo loginctl enable-linger $USER` with the user service, or `RemoveIPC=no`
  in /etc/systemd/logind.conf.
- **On the air counts while calls are on the air.** A call's air time (`airMs`) was counted
  when it ended, all in that minute: a channel held open an hour drew a spike of 3600 s/min.
  It now counts a second at a time. The Decode page's **Calls** chart (conventional) reads
  On the air, s/min (every channel's together: 60 is one channel busy the whole minute) off
  its own scale on the right, and a chart's scale no longer stretches to a line's highest a
  minute when it doesn't draw that band. A talkgroup's airtime by hour is likewise spread over
  the hours its calls were on, not all in the hour each ended.
- **Charts in two units read each off its own scale**: Signal and demodulation's eye opening or
  phase error is on the right, beside SNR in dB. Dropped samples, Clipping, Lost /s and a
  plugin's Failed a minute show their band, so a short burst isn't averaged away.

## [0.2.9] — 2026-10-24

- **Add a system from the directory.** A system's page in the systems directory opens it in
  Trunk Recorder Pro (the web version, or the desktop app at its address), or downloads it
  for **Setup → Systems → Import…** (formerly "Import Trunk Recorder config…", which still
  takes those). Either way you see what comes first: its sites, licenses and named
  talkgroups, its short name, and, if you already have the system, updating it instead
  (nothing of yours is replaced). It keeps its directory link, so sharing it adds to the
  same record. See docs/guides/from-the-directory.md.
- **Which frequencies were out of band.** A system's Radio system page lists the frequencies of
  calls no source covered, in the span: how many calls, by hour, the last, and the nearest source
  with how far past its usable edge each is. **Out of band** in **What happened to calls**, and a
  warning of calls out of band (the Overview's system card too), open it. A warning that says
  where what it's about is listed links there. Kept between runs, in the radio registry.
- **Sharing says which voice channels were out of band**: each voice channel shared carries
  `outOfBand`, how many of its grants no source here covered.
- `radioQuery` `freqs`: `rows` are the frequencies with a call recorded (the Decode page's);
  `outOfBand` is new.
- **Sharing no longer rewrites the config.** A system's `directory` link is just its record's ID
  (and each site's `directoryId`), written once, by its first share. The record's version and
  when it was last shared are kept beside the config in `sharing.json` (the browser version keeps
  its own), so a config in git doesn't change every hour, and an edit in Setup isn't refused
  because a share saved the config meanwhile.
- **DMR calls have their frequency error** (`freq_error` in the call JSON), conventional and
  trunked: it was always 0. A conventional DMR channel's `autoTune` now corrects its source,
  as the docs said it did.
- **Trunked DMR, NXDN and EDACS sites measure their control channel's frequency error** for
  AutoTune and the dashboard's frequency error, as P25 and SmartNet sites do. They measured
  nothing from it before: a DMR radio's error went unmeasured, and an NXDN one's came only from
  calls.
- **Phase 2, DMR and NXDN tones no longer drop out on a weak signal.** A tone frame was recognised
  only if four unprotected bits at its end were zero, so a single bit error there lost it and the
  tone faded out for a frame. A tone frame is now recognised by its Golay-protected signature alone,
  as TIA-102.BABA-A §16 has a decoder do. A frame damaged past reading in the middle of a tone
  repeats the tone (up to 3 times, then fades, and stays faded while the damage lasts) rather than
  the speech from before it.
- **Choosing a location for Identify is a map.** Move it so its circle (5 km across) is roughly
  where you are: only your general area is needed. Or find a place by city ("Arlington, VA"),
  ZIP code or coordinates, or use your browser's location. The map is the systems directory's,
  from trunkrecorder.pro (its tiles, fonts and style), loaded only when the picker opens. In
  Setup's Identify, Share, the survey and the Setup Guide.
- **Setup shows a system's FCC licenses section only once a frequency has a license**
  (Identify, the air, or the config). **Sharing needs an FCC call sign**, for now: switching
  Share on without one opens Identify, and Share turns on only if a call sign is kept. A
  Motorola P25 system's call sign heard on the air counts at once; one found by Identify while
  recording does too.
- **Charts say what they show.** A chart of one line now shows its label
  and unit, as a chart of several does: the Clock card's ("this computer's
  clock against pool.ntp.org, ms"), the plugin queue and age at delivery,
  the internet connect time and a channel's frequency offset.
- **Charts drawn at their real width:** a chart's labels and dots are no
  longer stretched sideways on a wide screen (time charts, and the RF
  page's band and channel plots), and a y axis never shows two ticks that
  read the same (the Clock chart's "37, 37, 36, 36").
- **The radio systems' clocks read plainly** on the Clock card: "3.0 s
  behind them" (the system's clock against the calls' time) under a heading
  of their own, so they aren't taken for the time server's offset in ms.

## [0.2.8] — 2026-10-22

- **The clock, on the Platform page** (#61): how far off this computer's
  clock is, measured by one SNTP query to `monitor.timeServer` (default
  `pool.ntp.org`) every 15 minutes, and whether the operating system says
  its time service has it synchronized (Linux, macOS). The light turns
  amber at 250 ms off or when the OS says unsynchronized (red at 5 s), with
  an event. It only watches the clock: chrony, systemd-timesyncd, ntpd or
  macOS keep it. No new dependencies, no privileges; in a container it's
  the host's clock. A time server that doesn't answer (UDP port 123 is often
  blocked) isn't counted as the internet down.
- **How long calls take to reach each plugin's service** (#61): on each
  plugin's card, the age at delivery (from the call's end to the plugin's
  success) over the last 5 minutes or the hour, its parts (held by delay
  rules, waiting, the plugin's own upload) and the hour's longest. The same
  for every plugin (Broadcastify Calls, OpenMHz, Rdio Scanner, a script);
  measured by the recorder, by its own clock. Plugins built on SDK 0.6 tell
  their upload time apart; older ones show the age alone.
- **`clock_off` in a call's JSON** when the clock was off as it ended (250 ms
  or more, or the operating system said it wasn't synchronized).
- **The clock calls are stamped by, judged** (#61): calls keep the clock they
  started with, so a correction during a recording doesn't reach them. The
  Clock card now says how far that is from the clock now, and the warning
  goes by it ("Stop and Start again to stamp them by it").
- **Radio systems' own clocks** (#61): P25 Phase 2 systems broadcast their
  time to 7.5 ms (SYNC_BCST). Each site's offset from the call times is on
  the Clock card and in the site's status. Without an answer from the time
  server, the systems that vouch for their time are the reference.
- **The time service on the Clock card** (Linux: chrony, systemd-timesyncd):
  the server it follows, its stratum, when it last synchronized.
- **`monitor.clockWarnMs`** sets the clock warning (250 ms by default), and a
  jump of the clock is an event.
- **Plugin SDK 0.6.0:** `call.result` takes `took_ms`
  (`Host::call_result_took`; `CallQueue` sends it), and `CallRecord` has
  `clock_off`.
- **Share a system with the community directory** ([trunkrecorder.pro/directory](https://trunkrecorder.pro/directory/)):
  a switch in each system's Basics (`"share": true`). While it records, the recorder shares what it
  heard: the sites, their control and voice channels, neighbours, call signs heard on the air, and
  the talkgroups granted (numbers, how often, where, encrypted or not). Not talkgroup names or
  anything else typed in, and not a location. It shares after 5 minutes of decoding, then as it
  hears new talkgroups or voice channels (at most hourly), otherwise daily. Setup shows the last
  share and links to the system's page; the directory's IDs are kept as `directory` and each site's
  `directoryId`. P25, SmartNet, DMR and NXDN; desktop and the browser build.
- **Colours never look like a status light.** Green, amber, orange and red
  now mean only OK, a warning or a problem. Systems and chart lines share
  one palette of blues, teal, violets and magenta, and a system's mark is
  square where a light is round (#40).
- **A light names what it's about.** With several systems, radios or
  plugins, the navigation's lights say which one is in trouble: "ipscpend:
  Calls are being missed…". The Radio page shows the light and why on that
  system's card, its button in the picker and its "What happened to calls".
  The Overview's system cards include missed calls, and "Missed, 24 h" says
  which systems missed them (#41).
- **Two SDRplay radios in one process:** a second RSP source no longer
  fails with `SelectDevice() failed`. SoapySDRPlay3 opens one SDRplay API
  session per process, which can select only one radio, so trunk-pro now
  opens one more session whenever a source with `driver=sdrplay` in its
  device arguments opens while another radio is in use (as SDRTrunk does),
  including after Setup's Restart. Two radios on one USB bus
  can still run out of bandwidth: 3 + 3 MS/s failed in testing, and
  2.5 + 6 MS/s worked. A source at 2 MS/s or
  below runs its radio at 6 MS/s; use separate USB controllers if a
  pair doesn't fit.
- **Conventional systems on the dashboard** (#71): a conventional system has
  a working card on the Overview (its calls this run and in 24 h, and its
  channels) and on Decode (its calls, and each channel's mode, name, offset
  and quality), and it's in the status (`status.systems`).
- **AutoTune for conventional channels** (#71): they take up their source's
  frequency correction, as trunked channels do. A source with no control
  channel learns it from calls on the digital rows you turn **AutoTune** on
  for (a repeater output; `autoTune`, or the CSV's `AutoTune` column).
- **Live gain with several Airspys** (#69): checked and tested; an Airspy
  reopened after a USB stall comes back with exactly the gain last set while
  recording.

## [0.2.7] — 2026-10-22

- **EDACS** trunked systems (`"type": "edacs"`): Standard and Networked
  sites (GE / Ericsson / Harris), with their analog FM calls and **ProVoice**
  digital voice. The 9600 baud control channel is decoded (three copies of
  each message voted, BCH corrected; a word is kept only when two of its
  three copies agree), channel numbers turn into frequencies by each site's
  channel list (`lcnTableHz`, an **EDACS** section in Setup), and
  ProVoice's IMBE 7100 frames are decoded and spoken by the P25 vocoder.
  ESK 0xA0 systems are read with `esk`. Extended Addressing isn't decoded
  yet. Every frequency of a site is watched at once, so the control channel
  is found wherever it moves, and each LCN's frequency is checked against
  the air (the carrier that keys when a call is assigned it): a list whose
  numbers are off is corrected. A site is reported in failsoft only when its site ID says so and it has
  stopped assigning calls (some sites set the flag and trunk all the same).
  A site ID is believed once three in
  a row agree. A grant to the frequency the control channel is on is never
  followed. The 9600 baud burst at the start of an analog transmission is
  left out of the audio.
- **bladeRF** sources (optional; bladeRF 2.0 micro xA4 / xA9 and the
  original x40 / x115): used when libbladeRF 2.x is installed (`"type":
  "bladerf"`). Serial, any sample rate to 61.44 MSPS, overall gain or the
  board's AGC, analog filter bandwidth and bias-T; samples USB drops are
  counted from the board's timestamps. Trunk Recorder's osmosdr
  `bladerf=…` sources (and `"driver": "bladerf"`) import as bladeRF sources.
- **Gain changes apply while recording** on RTL-SDRs and Airspys (the
  gain and AGC on or off; an Airspy's preset or stages), and on USRPs,
  bladeRFs and SoapySDR devices (the gain in dB, AGC off), without a Stop
  and Start; the log says the gain each took, and a radio reopened after an error keeps
  the gain it was given. Other radio settings still apply when recording
  starts, which the log says too.
- **Who is licensed on each frequency.** A system, trunked or conventional, can keep an `fcc` map:
  the FCC licensee and call sign on each of its frequencies, in an **FCC licenses** table on its
  card. **Identify** on the card looks them up from a location you give (trunkrecorder.pro's FCC
  lookup; nothing is sent until you ask, and everything works the same without it). The survey's
  **Identify surveyed sites** adds a *Licensed to* column, and the setup guide names the systems it
  finds. Motorola P25 systems fill in their call signs from the air, from the base station ID they
  send on control and voice channels. Plugins get them in `hello`.
- **P25 Phase 2:** a Motorola `$83` MAC message no longer hides the messages after it in the same
  PDU.
- **Restart.** While recording, a Restart button beside Stop starts the run again with the
  settings as they are now. Changing a setting that only applies at start (radios, systems,
  recording options) shows a "Change requires restart" banner. Settings the recorder takes while
  recording (plugins and their delays, the log, a radio's gain) don't raise it.
- **A background tab that falls behind reconnects** (Safari and other browsers that slow
  background tabs instead of freezing them): once it is more than 10 s behind the recorder, it
  reconnects instead of replaying the backlog when brought forward.
- **Conventional rows say what they record and what they file it under**: a row's Tone is now
  **Code** (tone, NAC, colour code or RAN), **Slot** (DMR) and **Match TG** (P25, DMR, NXDN), and
  the most specific row that fits takes a transmission. P25 rows can now split a frequency by
  talkgroup, not just by NAC. An older config's `tone`, and a channel file's `Tone` column, are read
  as the three; RadioReference's `CC1 TS2 TG201` pasted into Code still works.
- **A typed TG Number on a digital row now wins** over the talkgroup the air names (before, it was
  used only when the air named none). Several P25 channels whose radios all send TG 1 can each file
  under a number of their own. An empty TG Number keeps the air's, as before. P25 rows that shared a
  frequency (and filed under their own number) have that number written in on upgrade, so nothing
  already recorded files differently.
- **`talkgroup_ota` in the call JSON**: a conventional P25, DMR or NXDN call keeps the talkgroup the
  air named, also when its row files it under another number. A new talkgroup on the air still
  starts a new call. Plugins see it on `CallRecord` and `CallInfo` (SDK 0.5.1).
- **Shown where calls are**: the console log's `TG:` reads `46012 (air 1)` when a row files the
  air's talkgroup under another number, as do Live calls and the Listen page (`air 1`); the
  archive path has a `{talkgroup_ota}` token.
- **Setup's channel table shows what each row records** as chips coloured by kind — tone / DCS,
  NAC / colour code / RAN, slot, talkgroup, or everything else — opening the row's Code, Slot and
  Match TG to edit; a code that doesn't read is marked. The CSV format's help is an example and a
  table of the columns.
- **A row's names come first**: a conventional call takes its row's names, if the row has any, else
  the system's talkgroup file's for the number it's filed under.
- **Every name on a conventional row can be edited in Setup**: **Edit** opens a row's codes and the
  Description, Tag and Category its calls carry (before, only the Name could be changed without
  editing the config), offering the tags and categories the system uses already. A row's tag and
  category show under its name. **Export CSV** writes them all.
- **The call JSON says what kind of call it was**: `system_type` (`p25`, `smartnet`, `dmr`, `nxdn`
  or `conventional`, as plugins have it), `voice_mode` (`p25`, `p25_phase2`, `dmr`, `nxdn48`,
  `nxdn96`, `provoice`, `fm` or `am`) and, for P25, `nac`: the NAC a conventional channel's frames carried, a
  trunked system's site NAC, in hex as channel files and Setup write it (`"293"`). The archive path has `{system_type}`, `{voice_mode}` and `{nac}`
  tokens. SDK 0.5.1 has the fields on `CallRecord`.
- **The Radio page names a conventional system's talkgroups** as Listen does (from #53's review; it
  showed bare numbers in 0.2.6 too): by the row, else the talkgroup file; a talkgroup filed under the
  air's number is named as its last named call was.
- **Setup keeps a system's card open while its Short name is typed** (from #53's review): a pause
  saved the edit, and the recorder's copy coming back closed the card.
- **P25 Phase 1 voice repeats fewer good frames.** A frame whose FEC corrected a lot of errors
  is repeated only when the errors fall in its pitch word *and* there are many in total, as
  TIA-102.BABA-A §7.7 has it, not on either one (an `||` inherited from op25, which taclane
  found). With noise added to a DCFD capture, the audio comes out closer to the clean decode's
  at every SNR tried. `tool snr --repeat` measures repeat rules.

## [0.2.6] — 2026-10-20

- **A tab woken from the background shows how things are now** (by taclane, #54), not minutes of
  calls and status replayed as if live: one that heard nothing from the recorder for 30 s (it
  hears from it every 2 s) reconnects, and the recorder closes a connection that stops reading
  for 10 s or falls behind, so it reconnects afresh.
- **A call times out from when its last update came in, not when it was on the air** (by
  taclane, #55). A control channel's messages come out some 0.4 s after they were sent (P25's
  diversity bank holds them 0.35 s), so every call ended that much early: a `callTimeoutS` of 1,
  carried over from Trunk Recorder, ended calls about half a second after their last update,
  shorter than the gap between a busy system's updates in hangtime, and split conversations into
  pieces with empty calls between them. `callTimeoutS` now means seconds after the last update
  came in; Trunk Recorder's once-a-second checks end calls up to 2 s later than its own setting.
- **Numbers show as they should**: an SNR, an airtime or a gain no longer reads like
  8.600000381469727 (in a frequency's tooltip on Overview and Decode, a USRP's or SoapySDR's gain
  on RF, a talkgroup's or radio's airtime). A gain the survey finds is saved as 49.6, not
  49.599998474121094.

## [0.2.5] — 2026-10-19

- **The Live page is each system's now**: a system's page under **Radio system** has its
  **Active calls** (with **Listen live** for that system, and its talkgroups and radios linking to
  their pages) in place of the "On the air now" card, and its **Control channel log** at the
  bottom. The Live page, which showed every system's calls and messages together, is gone; links
  to it open Radio system.
- **Platform comes before Plugins** in the side rail.

## [0.2.4] — 2026-10-19

- **Every page that drills down goes back the same way**: a system on Radio now starts with
  "← All systems" and the systems beside it, as Decode does with its sites, instead of a button on
  the right of the system's header. A talkgroup's or radio's page starts with "← <system>"; RF's
  source page with "← All sources".
- **A system's overrides in Setup are two groups**: **Plugins** (its plugin settings and plugin
  delays) and **Recording**, in two parts: **Recording** (what's recorded and kept, loudness) and
  **Archive** (folders and file names, the M4A, and what stays once the plugins are done).
- **Keep .wav and Keep .m4a, each on its own**, in place of **Keep audio** (`audioArchive`) and
  **Also save an M4A** (`compressWav`), on the Recording tab and in a system's Archive override:
  keep the M4A and not the WAV, or both, or neither (`archiveWav`, on by default; `archiveM4a`,
  off). An older config is upgraded as it's read, keeping what it kept. With OpenMHz (or another
  plugin that uploads M4A) on, an .m4a is made for every call either way, and Keep .m4a's hint
  says so; off, it's deleted once the plugins are done. An M4A to keep that couldn't be made
  leaves the WAV in its place, and **Keep when a plugin fails** now keeps every file of the call.

## [0.2.3] — 2026-10-19

- **Listen says why a system is missing** instead of "No recorded calls yet": a system whose calls'
  audio isn't kept (Keep audio off, its own or the Recording tab's) has nothing to play, so its
  talkgroups are left out of the Talkgroups tab, and a card above the calls names it and where to
  turn Keep audio on.

## [0.2.2] — 2026-10-18

- **A radio's delivered rate holds steady** on the RF page (by taclane, #43): it's measured over
  5 s from one buffer's arrival to another's, not over the status tick's second, which counted a
  whole RTL-SDR transfer (55 ms at 2.4 MS/s) in or out of it. Healthy dongles no longer warn that
  they deliver 5% off their rate; one that goes quiet still falls to zero.
- **Reinstall a plugin in place** (by taclane, #38): a plugin's card has **Reinstall** where it
  would say **Update to vX** with nothing newer, taking it again from where it came (the
  registry, its GitHub repository's latest release, or your build's file) with its settings kept.
  Adding your build's file again does the same, and restarts it if it's on. A build of your own
  says **Uninstall** too (its file stays).

## [0.2.1] — 2026-10-18

- **A dashboard card opens what it's about from anywhere on it**, not only its title: a system's
  card on the Radio page opens that system (its "Open …" link is gone), a site's on Decode, a
  source's on RF, and so on. A row of a system's busiest talkgroups opens that talkgroup, and a
  row of who talks on a talkgroup opens that radio. Buttons, links and charts in a card still do
  their own thing.
- **The Listen page's Talkgroups tab opens again** (0.2.0 failed with "s.talkgroups is
  undefined"): the page didn't take the talkgroup files from the store when they moved out of
  the config.
- **Every closed choice in the config is read in any case**, the few that weren't too: a source's
  `type` (`"RTLSDR"`), an interface's `access`, and the log's `level`, `frequencyFormat` and
  `talkgroupDisplayFormat` (`"warn"` is `"warning"`). They're saved in their own case, as before.

## [0.2.0] — 2026-10-18

A release with breaking changes, for interface and plugin authors more than for recording. An
older config is upgraded when it's read (its talkgroups are moved into files beside it), and
recording carries on as before. What to know before upgrading:

- **Update your plugins** from the Plugins page once the recorder is upgraded: the plugins in the
  store are rebuilt on plugin SDK 0.5.0 (OpenMHz 0.1.6, Broadcastify 0.1.6, Rdio Scanner 0.1.5,
  simplestream 0.1.5, Upload script 0.1.4, MQTT 0.1.7). Systems are numbered from 0 now,
  conventional ones too, and the call record names every field, so an older MQTT plugin would
  report a call's signal, noise and frequency error as 0.
- **Interfaces** that use `setConfig`, the talkgroups, the store messages or a site's identity
  need a version made for this one (Trunk City 2000 0.4.0 is; Trunk-tris needs no change).
- **A config written by hand** with a choice the recorder doesn't list (a system `type` of
  "P25x", say) is refused when it's read, where it used to fall back to the default without a
  word.
- **The dashboard needs a browser with WebAssembly SIMD** (Safari 16.4, Chrome 91, Firefox 89 or
  later).

- **Talkgroup files live beside the config, not in it** (breaking for interface authors). A system's
  talkgroup file (Trunk Recorder's CSV format) is `<shortName>.talkgroups.csv` in the config's
  folder, and `talkgroupsCsv` / `talkgroupsName` are gone from the config, so editing one no longer
  sends every system's file to the recorder and back to every connection. An older config is
  upgraded when it's read: its talkgroups are moved out into those files (the log says which).
  Renaming a system in Setup moves its file. In the API the recorder sends `talkgroups { system,
  csv }` for each system on connecting and whenever one changes (`""`: none), and an interface with
  control access changes one with `setTalkgroups { system, csv }`. client.js: `rec.talkgroupFiles`
  and `rec.setTalkgroups(shortName, csv)`.
- **A config edit names the version it edits** (breaking for interface authors). `config` carries a
  `version`, and `setConfig` is `{ config, version }`. If the config changed elsewhere meanwhile
  (another browser saved), the edit is refused rather than saved over the newer config. Every
  `setConfig` is answered to its sender with `configSaved { version, error? }`: `version` is the
  config's now, and `error` says the edit wasn't taken (an old version, or a bad config) or
  couldn't be saved. client.js tracks `rec.configVersion` and sends it; a refusal sets `rec.error`.
- **A connection is greeted with ordinary messages, and `hello` comes last** (breaking for
  interface authors). It used to carry a copy of the config, phase, history, aliases, heard codes,
  radios, survey, events, host, devices and keys, in its own shapes. Now a new connection is sent
  `state`, `config`, `talkgroups`, `units`, `heard`, `history`, `radios`, `survey`, `monitorEvent`
  (each recent event) and `host` (with control access also `devices`, `keys`, `plugins` and
  `interfaces`) like any later change, and then `hello`, which means "caught up" and is just
  `{ version, platform, api, configPath?, surveyBands }`. New messages: `history { entries }` (the
  latest calls, newest first) and `units { system, csv }` (a system's saved talker aliases).
  Wait for `hello` before treating something missing as missing. A listen-only connection gets the
  same messages as before, without plugin settings and key sources. client.js emits `change` once
  at `hello` during the greeting.
- **A conventional system has its own talkgroup file.** Its P25, DMR and NXDN channels name the
  talkgroups they hear by it (Setup shows it on a conventional system with digital channels). They no
  longer borrow the names, or the receiver settings, of the only trunked system when there is one:
  give the conventional system the file instead.
- **Conventional calls have their frequency error** (`freq_error` in the call JSON), measured from
  their decoder's offset as a trunked call's is (P25; analog and DMR receivers don't measure one).
- **Conventional DMR opens its channel as wide as trunked DMR** (6.25 kHz, was 7 kHz): a shade
  fewer bad frames on the test capture.
- **The recorder's own log lines reach the browsers** with their clock time and level (`LogLine.time`,
  `.level`): warnings and errors to every connection, the rest to those watching the `log` topic.
- **Calls are finished by a small pool of threads** that write every file a call's plan says (an
  .m4a made for a plugin too), so the plugins are handed finished files.
- **Plugin SDK: one `CallRecord`.** The call JSON is one typed record from the engine to the file,
  the history and the plugins, where it was a string parsed again four times. Every field the
  recorder writes is named (`freq_error`, `signal`, `noise`, `snr`, `clean_voice_pct`,
  `recorder_num`, `algid`, `key_id`, `color_code`, `ran`, the tone fields, `errorList`…), so a plugin
  no longer finds them in `extra`; flags are written back as 0/1, as the recorder's files have them.
  The files themselves are byte for byte as before.
- **One store for plugins and interfaces** (breaking for control-access interfaces). `pluginStore` /
  `interfaceStore`, `installPlugin` / `installInterface` and `pluginInstall` / `interfaceInstall` are
  `store { kind }`, `install { kind, … }` and `installProgress { kind, … }`, with `kind` `plugin` or
  `interface`; a store's list is `listings`. The Plugins and Interfaces pages share one store panel.
  `trunk-pro interface install` reports progress directly instead of reading it back off a hub.
- **One site identity everywhere** (breaking for interface authors). A site's identity in `status`,
  the survey's candidates and monitor, and the config's `expect` is one shape, `SiteIdentity`: a
  field not heard yet is left out (it was `null` in messages), so test with `!= null`. The survey's
  suggestion carries `identity` instead of `nac`, `sysId`… beside its other fields, and its learned
  SmartNet band plan uses the config's names (`bandplanBaseHz`, `bandplanSpacingHz`,
  `bandplanHighHz`).
- **`hello.capabilities`** says what a recorder can do beyond recording: `service`, `drivers`,
  `plugins`, `interfaces`, `host`, `keys` (the desktop app has all; the browser build none). The
  interface shows what the recorder can do instead of checking which build it is, and the browser
  build answers a command it can't do with an `error` instead of dropping it. client.js:
  `rec.capabilities`.
- **`status` is slimmer** (breaking for interface authors). It's sent to everyone twice a second,
  and each site carried its neighbour list, DMR and NXDN channels and carriers, and each system its
  patches, which only the Decode page's system view reads. They moved to `decodeDetail` (topic
  `decode:<shortName>`): `sites: [{ index, name, adjacent, dmr, nxdn }]` and `patches: [{
  supergroup, members }]`.
- **Setup applies the recorder's own rules.** Why Start would refuse a config, where an automatic
  source is centred, how a stored config is read (and an older one upgraded), and reading and writing
  a channel CSV were written twice, in the recorder and again in the interface, and had drifted:
  Setup let Start be pressed with an RTL-SDR's USB transfer size the recorder refuses, or a channel
  bandwidth or demodulation setting out of range. The interface now runs the recorder's code for
  these (as WebAssembly, which the browser version already used), so they can't disagree. The
  dashboard now needs a browser with WebAssembly SIMD (Safari 16.4, Chrome 91, Firefox 89 or
  later), and says so if it hasn't. The browser version starts from the recorder's default
  config, with the M4A, spool and monitor settings it lacked.
- **A config with a choice it doesn't list is refused when it's read**, as one with a wrong type is:
  a system `type`, a site's `modulation`, `nxdnType`, `nxdnRate`, `defaultMode`, `vocoder`, the M4A
  `encoder`, `unitNames.mode` and `log.color`. They used to fall back without a word (a `type` of
  "P25x" recorded as P25). A listed name is read in any case (`"P25"`, `"QPSK"`), and an empty value
  still means the default.
- **A file name format with a token nobody knows is refused at Start**, the config's or a system's
  own. Setup already said so; a config edited by hand or by another interface wasn't checked.
- **Renaming a system in the setup guide keeps its plugin settings pointing at it**, as renaming it
  in Setup does.
- **A command the recorder can't read is answered.** One with a field missing or of the wrong kind,
  or of a type the recorder doesn't know, used to be ignored without a word (or read with a
  default in place of what was missing); now the connection gets an `error` saying what was wrong.
- **Systems are numbered from 0, conventional ones too.** Conventional systems used to be numbered
  down from 65535; now the systems being recorded are numbered 0, 1, 2…, trunked first, then
  conventional. This is the number `{sys_num}` gives in a file name format and plugins see as
  `system`. The `status` message lists every system's short name by that number
  (`status.systemNames`); the API client's `systemName(status, system)` reads it, and
  `CONVENTIONAL` / `conventionalIndex` are gone (from the plugin SDK too: SDK 0.5.0, since 0.4.0
  on crates.io still has it; a plugin tells a conventional system by its `kind` in `Setup`). There
  is no longer a limit of 256 conventional systems.
  - Inside, a system's talkgroups, rules, unit names and keys are kept once for the whole system
    rather than copied into each of its sites, so a talkgroup file edited while recording reaches
    every site from one place.
- **A conventional DMR call is DMR from its start.** One whose colour code wasn't heard yet was
  logged as a P25 call and its files had no slot in their name; now it is DMR on its slot at once.
  (Inside, a call says what its voice is on — P25, P25 Phase 2 on a slot, DMR on a slot, NXDN,
  FM or AM — in one field, where five fields used to be read in order to tell.)
- **A lost control channel on a named site links to its system.** The `controlLost` and
  `controlRegained` events now carry the system's short name in `system` and the site's own name
  in `site`; `system` used to be "dcfd/south", so the event's link to the Decode page found no
  system.

## [0.1.15] — 2026-10-17

- **A call to a radio isn't taken for a copy of a talkgroup call.** Multi-site matched copies of a
  call by number alone, and a unit-to-unit call's number is the radio called: one to radio 1234 on
  one site and a call on talkgroup 1234 on another, within 3 s, were taken for one call and one of
  them wasn't saved.
- **A system has sites.** Sites of one radio system used to be systems of their own, joined while
  recording (a site group, or the same WACN and System ID on the air), and anything set or counted
  by short name — talkgroups, unit names, recording rules, plugin settings and delays, Ignore, the
  Listen page — went by whichever site a call was kept from. Now a system has a list of sites, each
  a control channel to follow, and everything else is the system's: one talkgroup file, one Listen
  list, one folder, one Overview card (a row per site); the Decode page has a card per site. A call
  heard on several sites is still saved once, now only among a system's own sites; the call JSON
  says its `site`, and `{site}` can go in a filename format.
  - **Setup**: a system's **Sites** (Add site; each with its own Record switch, control channels,
    modulation, protocol settings and site lock). A neighbouring site the control channel announces
    is added as a site of its system, and the survey can add a control channel as a site or replace
    one. Two systems set up apart that the air says are one get **Make them one system**.
  - **Your config is updated on the first start** (the old one kept as `config.json.before-sites`):
    each system becomes a site named as it was, and those joined by a site group or by site locks
    naming one system become one system, with the first one's name and settings; the log says what
    wasn't kept. Systems joined only from the air are offered in Setup.
  - From Trunk Recorder: systems with `multiSite` and one `multiSiteSystemName` are one system with
    a site each.
  - Plugin SDK 0.4.0: `site` on calls, unit events and the call record, `site_name` in status; a
    call is started and ended once for plugins however many sites hear it.
  - The API: `status.systems[]` is one per system with its `sites[]` (control channel, identity,
    decoding); calls carry `site`. `--system name/site` in `trunk-pro replay`.
  - Also fixed on the way: switching on an avoided talkgroup on Listen left it avoided.
- **RTL-SDR USB transfer size** (`bufLen`, **USB transfer size** in Setup): Trunk Recorder's
  `buflen`. Four or more dongles at 2.4 MSPS on one USB 2.0 bus overflow with the driver's
  256 KiB transfers (the control channel goes unreliable first); 64 KiB transfers let them take
  turns. Imported from a Trunk Recorder config's `buflen=` / `buffers=`, and suggested in the log
  and in Setup once 4 or more dongles run at full rate. The RTL-SDR driver (`rtlsdr-nusb`) is now
  a fork in the workspace to allow it.
- **Airspy sample packing.** Airspys now send 12-bit samples packed over USB (`packing`, on by
  default; **Pack samples** in Setup): a quarter less of the bus. An Airspy at 10 MSPS nearly
  fills a USB 2.0 bus by itself; with several radios on one bus, that's what overflows.
- **Losses a radio can't report are caught.** An RTL-SDR has no way to say its FIFO overflowed
  (its USB bus too busy to read it in time). The recorder now notices a source's samples falling
  behind the wall clock beyond its crystal's drift, counts them as dropped and logs "lost without
  its driver saying so", so the dashboard's dropped count and alert cover RTL-SDRs too.
- RTL-SDR and capture-file buffers are reused rather than allocated per transfer.

- **Fewer Airspy drops.** libairspy converted the Airspy's samples to IQ on the same thread that
  drains its USB queue (about half a core at 10 MS/s), and dropped a buffer whenever that thread
  ran ~50 ms late. The recorder now asks for the raw samples and converts them on the source's
  decoding thread, with no allocation per buffer on libairspy's. `TRUNK_PRO_AIRSPY_LIBRARY_IQ=1`
  goes back to libairspy's conversion. Also fixed: drops reported by libairspy were under-counted
  when they came back to back.
- **Sources don't wait on the dashboard.** With many sources, the threads that read status, the
  channel list and the history for the dashboard held the engine while waiting on a busy source,
  and every other source's decoding waited behind them.

- **Each source decodes on its own core.** With many sources one core used to do all the
  decoding while the others sat idle (and samples were dropped once it couldn't keep up). Each
  source now has a decoding thread of its own — its channelizer, its voice and control channels —
  while the calls are followed in one place. Results are the same as before, fed from one thread
  bit for bit; `trunk-pro replay --threads` feeds each source from its own thread, as live.
- **NXDN trunked sites cost far less.** A Type-D site watches every repeater at once; each
  watched NXDN48 carrier now decimates before demodulating, 42 % less CPU with the same decodes.
- **P25 `modulation: "auto"` detects the modulation.** Instead of running the CQPSK and C4FM
  receivers on every channel all the time, each channel runs both until one clearly decodes
  better (a few seconds), then only that one — about 70 % less CPU on a P25 channel. The log says
  what was detected and the setting that skips detecting it; Setup's option reads **Detect**. On a
  weak simulcast signal (9–11 dB) this decodes up to 1 % fewer control messages than running both
  kept doing.
- **Faster 4FSK receivers.** Multi-symbol detection (P25 C4FM, DMR, NXDN) does the same work in
  7–12 % less time.

- **AM channels (airband).** Conventional channels can now be analog AM: VHF airband (118–137 MHz)
  and UHF military air (225–400 MHz). The audio level follows each transmission's own carrier, so
  a fading aircraft keeps its volume; impulse noise is clipped; and a transmitter a few kHz off
  frequency is heard as it is. Pick **Analog AM** in Setup, `"mode": "am"`, `am` in a channel CSV,
  or `--am` on `trunk-pro replay`. See [Airband (AM)](docs/guides/conventional.md#airband-am).
  AM channels listen for the carrier's spectral line as well as the channel's power, which opens
  them about 10 dB sooner, so distant aircraft are heard; the steady whistles of SDR spurs and
  nearby electronics are learned and ignored.
- **Channel bandwidth.** Each FM or AM channel can set its filter width (`bandwidthKhz`, Setup's
  new **Bandwidth** column, the CSV's `Bandwidth kHz`): wide FM for 25 kHz channels, 6 kHz for
  8.33 kHz airband, wider for UHF military air (its default from 225 MHz).
- **Demodulation settings per conventional system** (`demod`, Setup's **Demodulation** group): FM
  de-emphasis on or off, AM level speed and low cut, and the squelch's open delay and hang. A
  longer hang bridges fades on weak signals without keeping the noise after a transmission: the
  squelch now cuts the audio from just before the carrier dropped, whatever the hang.

## [0.1.14] — 2026-10-16

- **Interfaces for people who listen, from an interface store.** Besides its own interface, the
  recorder now serves other web interfaces — a player, a scanner wall, a phone page — each on a
  port of its own, so each is a separate site to the browser. The new **Interfaces** page
  installs them from the interface store ([TrunkRecorder/interfaces](https://github.com/TrunkRecorder/interfaces),
  checksums pinned as the plugin store's are) or a GitHub release, adds folders of your own,
  updates and removes them, and sets their ports; changes take effect at once, no restart.
  `trunk-pro interface …` does the same from the command line. See
  [docs/interfaces](docs/interfaces/README.md). The store shows each interface's screenshots
  (fetched and checked by the recorder) and who made it; plugin cards show their author too.
  The first listed is [Trunkamp](https://github.com/ge0metrix/TrunkAmp) by ge0metrix, a
  Winamp-style player.
- **Listen access.** An interface gets **listen** access unless you give it **control**: it sees
  and plays everything, and can't change settings, start or stop, quit, or manage plugins; the
  config it sees leaves out plugin settings and key sources. The recorder's own port keeps full
  control. Share a listener's interface without sharing the controls.
- **Changed:** interfaces are no longer served at `/ui/<name>/`, `/builtin/` and `/ui/` are gone,
  and `/` is always the recorder's own interface (`server.home` is dropped). `server.interfaces`
  is now a map by id (`port`, `enabled`, `access`, `path`); an old list is read and given ports.
  `--ui <folder>` serves the folder on the next free port and opens it. `/api/interfaces` is
  replaced by the `interfaces` message. The interface panel moved from Setup to the Interfaces
  page.

## [0.1.13] — 2026-10-16

- **P25 decoding checked against the TIA-102 standards.** The control channel, Phase 1 voice,
  Phase 2 and encryption were gone through against the standards' own message layouts and test
  vectors, which the tests now follow. What you'll notice:
  - **Phase 2 calls hold together.** Grant updates for both slots of a TDMA carrier now come
    through, so a call being followed no longer ends and starts again partway.
  - **Phase 2 calls joined late name their talkers.** The source IDs come from the voice channel
    as well as the call's start, so a call heard after it began no longer has an empty `srcList`.
  - **Unit-to-unit calls aren't wrongly skipped.** On some systems every unit-to-unit call was
    taken for encrypted (or an emergency) and skipped.
  - **Telephone interconnect calls are recorded**, with `recordUnitToUnit`.
  - **No more noise from encrypted calls joined late.** Voice heard before it's known whether it's
    encrypted is held until it is, instead of being played as if clear.
  - **A wrong key is caught.** Phase 1 voice a key decrypts to noise is no longer saved as
    decrypted: the log says which key ID doesn't fit, and that voice is left out.
  - **More decoded in weak signal.** Phase 2 signalling survives about twice as many errors, and
    Phase 1 headers and link control use what the error correction already knows is damaged.
  - **Keys:** with keys loaded, encrypted link control is read (talkgroup and talker). A 3DES key
    whose three parts are the same also decrypts DES ($81), as the standard says; DES keys with a
    mistyped (wrong-parity) byte are warned of; from a KFDtool container, a key in both the active
    and an inactive keyset is taken from the active one; a second key for the same talkgroup is an
    error. ALGID $85 is shown as AES-128 and $89 as AES-128 (Motorola).
- **Each radio's own flags in the call JSON.** Every `srcList` entry now has `encrypted`, `duplex`,
  `mode` and `priority` beside `emergency`: what that radio's transmission said of itself (its
  grant, then the voice channel while it talked), so one talker's emergency isn't another's.
- **Plugins** (SDK 0.3.1, additive): `CallInfo` has `sources`, each radio with those flags, and the
  call's `duplex`, `packet` and `priority`; `SrcEntry` reads the new `srcList` fields;
  `UnitEvent` has `emergency`.

## [0.1.12] — 2026-10-16

- **Import several Trunk Recorder configs into one setup.** With systems already set up, the import
  now asks whether to add the config to them (the default) or replace them, so a setup split over
  several configs (700 MHz, 800 MHz, VHF…) can be imported one after another. Radios and systems
  already here aren't added twice; your Recording and log settings stay. See
  [Running the import](docs/migrating-from-trunk-recorder.md#running-the-import).
- **`srcList` positions are in the audio.** Each source's `pos` in the call JSON is where it starts
  in the saved audio, as in Trunk Recorder, not the time since the call was granted: the gaps
  between transmissions and the transmissions left out (short key-ups, encrypted ones) are no
  longer counted, so a position can't fall past the end of the file.

- **Plugin delays.** Plugins can be given calls late: for a whole system, some of its talkgroups,
  one plugin on every system, or one plugin on one system (`pluginDelays`, at the top of the config
  and in each system). A rule that narrows another replaces it; otherwise the longest delay wins.
  Held calls are kept on disk until they're given, so a restart doesn't lose them; a delayed call's
  live audio isn't streamed. In Setup, under a system's Overrides and on each plugin's card. See
  [Delays](docs/configuration/plugins.md#delays).

- **Key sources.** The config's new top-level `keys` names each keys file once, and a system's
  `keys` names a source instead of a file, so systems on the same radios share one and it is read
  once. A config whose systems name a file is read as one source per file, named after it.
- **Encryption keys from a KFDtool container:** a key source's `file` can be a KFDtool key
  container (`.ekc`), with `passwordFile` naming a file that holds its password. A password file
  others can read is refused. Keys the recorder can't decrypt (key-encryption keys, DES-XL) are
  listed in the log and left out. `replay` takes `--keys-password-file` too.
- **Unlock a key container in the interface.** A container with no `passwordFile` no longer stops
  the start: Setup → Recording → Key containers asks for its password. Unlocked keys are held in
  memory until Lock or the app stops, and reach calls already in progress.

- **Decrypted calls go only to the plugins you allow.** A call decrypted with your keys (its live
  audio, files and JSON) is no longer given to every plugin: turn on **Share decrypted calls** on a
  plugin's card in Setup → Plugins (`plugins.<id>.shareDecrypted`) for each one that should have
  them. Voice of a call that ends in the same moment it is decrypted is no longer taken for clear.
  See [Decrypted calls](docs/plugins/README.md#decrypted-calls).

- **Encryption keys are wiped from memory:** the keys in a system's keyring,
  the keys file's text and its parsed contents, and the cipher's key-derived
  state are overwritten when they are dropped, so a freed page doesn't keep a
  key for a crash dump or a memory scan to find.

- **No CTCSS hum on analog audio.** The voice high-pass now removes every CTCSS tone. The higher
  tones (roughly 150–254 Hz) used to come through as a low hum; a 250 Hz tone was cut by only
  10 dB, and every tone is now cut by 50 dB or more. Voice and two-tone paging tones from 288 Hz
  up are kept, as before.

- **Phase 2, DMR and NXDN tone frames now play as tones:** a dispatch tone-out sent
  as AMBE+2 tone frames (a pure tone or a pair, with a tone ID and a level)
  came out as silence with a click at each frame edge, because the decoder
  took the tone ID for part of a pitch and faded to nothing. It now reads the
  frame by TIA-102.BABA-A §2.10 and plays the Annex T tone at the level it
  names, continuous from frame to frame (checked against the reference
  vocoder's amplitude to within 4 %). A tone frame the FEC damaged keeps the
  tone going if its four ID copies still name it, and otherwise repeats it up
  to 3 times, as voice does. Tone frames no longer count as bad frames. The
  mbelib profile still plays none, as mbelib doesn't.

## [0.1.11] — 2026-10-14

- **Setup, reorganized.** Each Setup tab is now sections of cards, and
  each card's settings are in named groups with a line on what they are
  for: a system's Basics, On the air, Talkgroups and units, Sites and
  Overrides; a radio's Device, Tuning, Gain and Frequency correction; the
  Recording tab's Recorder, Call rules and Advanced (M4A audio, Log,
  Interfaces). Headings step down in size from section to card to group,
  so it's clearer what belongs together. System, conventional and radio
  cards fold to a one-line header (name, type, whether its control
  channel is covered, Record), with Expand all / Collapse all; with
  several, they start folded, and each is remembered in the browser.
  Show, from an import's to-do list or a plugin's system chips, opens the
  card it points into. Nothing about the settings themselves changed.
- **A system can override a plugin's settings.** Each plugin on a system's
  card in Setup now has a section for that system's own values of the
  plugin's settings, such as the server it uploads to; anything left empty
  stays as set for every system. It works for a single copy of a plugin or
  for each of several, so one system can upload to two Rdio Scanner servers.
  In the config this is `override` in the system's settings for the plugin.
  A required setting, such as Rdio Scanner's server, can be left empty for
  the whole recorder when every system that uses the plugin sets it.
- **Plugin SDK 0.3.0.** Each system in `Setup` carries `settings`: the
  plugin's settings with that system's overrides. `CallQueue::start_by`
  gives each server a queue of its own (workers, retries, capacity and
  endpoint status), so a server that's down doesn't hold up the others.
  Breaking: `System` takes the config type too, `System<C, S>`.

## [0.1.10] — 2026-10-13

- **Encryption heard:** a talkgroup's page on the Radio dashboard lists
  the ciphers its encrypted P25 calls used, with each algorithm (ADP,
  DES, AES-256, …), key ID, number of calls and when it was last heard.
  Hover over a talkgroup's **ENC** badge to see the same. A call's JSON
  now has `algid` and `key_id`.
- **Decrypting P25 (experimental):** if you are authorized to monitor an
  encrypted P25 system and hold its keys, give the system a `keys` file
  (ADP, DES, 3DES, AES-128 or AES-256; see Configuration → Systems →
  Encryption keys). Its encrypted P25 calls, Phase 1 and Phase 2, are
  then recorded, decrypted and saved, marked `"decrypted": 1` in the call
  JSON, and can be played in Listen. A key of the wrong length stops
  recording from starting, with a message saying which key to fix.
  Plugins get `algid`, `key_id` and `decrypted` with each call.
  `trunk-pro replay --keys` does the same for captures, and `trunk-pro
  tool p25synth` makes an encrypted test capture with a key of yours, to
  check a setup without an encrypted system on the air. The decryption
  was checked against OP25 and dsd-fme on such captures.
- **Fixed:** conventional channels on a source running below about
  1 MS/s never opened (at 480 kS/s and under, none did): the noise floor
  was measured in slices narrower than a channel, so a transmission read
  as noise. Slices are now at least 30 kHz wide. The analog squelch of
  trunked calls on such sources used the same floor and is fixed too.
  Sources at 1.92 MS/s and above behave as before.
- **Archive settings, clearer and predictable.** The three settings that
  decide what of a call stays in the recordings folder are now under
  **Archive** in Setup's Recording tab: **Keep audio**, **Keep call JSON**
  and **Keep when a plugin fails** (the config keys are unchanged). Off, a
  Keep setting deletes that file once the plugins are done with the call;
  a plugin that skipped a call is done with it, just as one that uploaded
  it. Only a failure keeps the files, with **Keep when a plugin fails** on,
  which is greyed out when both Keep settings are on. Changes: with no
  plugin taking calls, the Keep settings now apply too (before, every call
  was kept whole), and Setup says when that means nothing is saved; a call
  a plugin never answered on counts as failed after an hour (before, it was
  always kept).
- **P25: multi-block control channel messages.** Some sites send part of
  their control channel as multi-block (MBT) messages, which were
  dropped. Those sites now show their WACN and System ID (so a site lock
  and multi-site grouping work), and multi-block grants, patch grants,
  affiliations and registrations are followed like the single-block ones.
  On a site that uses them, control messages a second go up: CLMRN-I
  went from about 12 to 22.
- **Control channel coverage.** The Decode page (a tile on each P25
  system's card, and a chart under Over time) and Find my system show how
  much of the control channel decoded: an estimate from timing, of the
  air decoded against the most the channel could carry. It reads the same
  on every system, unlike messages a second, which are lower where a site
  sends multi-block messages (one takes the air of two or three).
- **P25: manufacturers' messages.** Motorola and L3Harris radios' GPS
  positions, sent while they talk, are kept on the radio in the call JSON
  (`lat`, `lon` in `srcList`). Motorola patch deletes end a patch when the
  site says so; Motorola's base station ID logs the site's callsign;
  Motorola emergency alarms are logged and sent to plugins as unit events
  (`emergency_alarm`); denied and queued requests are logged with the
  reason. On Phase 2, a Motorola patched call names its talker.
- **P25 fixes.** On Motorola systems, a supergroup being set up (and a
  queued request) was taken for a unit-to-unit call, and a patch-add in a
  voice channel's link control for a talker. An L3Harris regroup of a
  radio was taken for a talkgroup patch; an encrypted L3Harris patch is
  now marked. A refused registration or affiliation isn't counted as one.
- **NXDN talker aliases:** Kenwood radios' programmed names are read from the
  traffic channel and shown as each radio's name (`tag_ota`, the Calls page,
  `<shortName>.units.csv`), as P25's are. ASCII aliases only; Icom's format
  isn't read.

## [0.1.9] — 2026-10-09

- **Plugins: more than one copy for a system.** In a system's plugin
  settings, **Add plugin** runs a plugin again for that system with
  settings of its own, for example to upload to two OpenMHz or
  Broadcastify accounts. Each copy runs separately and is shown under
  its plugin on the Plugins page; **Remove** takes a copy away. A call's
  files are deleted only after every copy has finished with it.
- **Listen:** ticking a talkgroup, group or tag in a system that's turned
  off now turns the system back on with just those talkgroups. A system
  that's off no longer shows its talkgroups ticked.
- A new developer guide, `docs/developer/architecture.html`, explains how
  the recorder works with interactive diagrams, with a text version
  beside it.

## [0.1.8] — 2026-10-08

- **Listen**, a new page right under Overview: a scanner over the
  recorded calls, like rdio-scanner. Turn on **Live feed** and each new
  call plays as it's recorded, one after another, with **Hold sys**,
  **Hold TG**, **Pause**, **Replay**, **Skip** and **Avoid** (until let
  go, or 30/60/120 minutes). Pick the systems, talkgroups, groups and tags
  to hear; the choice is kept in your browser. Click any recent call to
  play it, and **Load older** goes back through the last 24 hours.
  Encrypted calls and calls whose audio wasn't kept are left out.
- The **Calls** page is now **Live**: the calls on the air now (with
  Listen live) and the control channel log. Its recent calls table moved
  to Listen.
- **RF → The band** draws one row per band in use (VHF, UHF, 700 MHz,
  800 MHz…), so sources in different bands no longer squeeze each other
  into slivers.
- Recorded calls are served with byte ranges, so Safari can play them.
- **captureFrames** now saves each digital call's vocoder frames as a
  MimoSDR `.sdr` file (DigitalStream) instead of `.frames.jsonl`; NXDN
  calls stay `.frames.jsonl`. `tool revoice` reads either, and `tool sdr`
  prints an `.sdr` file.

## [0.1.7] — 2026-10-07

- **Louder calls:** speech is normalised to about −14 LUFS (−12 dBFS), 4.5 dB
  louder than before, for digital and analog calls alike. Peaks are still
  limited to −2.5 dBFS, so nothing clips.
- `digitalLevelDb` and `analogLevelDb` now go through the limiter: turning
  them up makes a call louder without clipping it (it used to clip anything
  past about +2.5 dB).

## [0.1.6] — 2026-10-07

- **Analog calls** no longer end with a burst of noise (a squelch tail) when
  the transmitter's carrier drops. It was most noticeable on SmartNet analog
  talkgroups. The squelch now closes within a few milliseconds of the carrier
  going away, and the audio is held back slightly so the fade-out finishes
  before any noise is recorded.

## [0.1.5] — 2026-10-06

- **New documentation** in [docs/](https://github.com/TrunkRecorder/trunk-recorder-pro/blob/main/docs/README.md):
  installing on each platform, getting started, a guide for each kind of
  system (P25, SmartNet, DMR, NXDN, multi-site, conventional, tones), the
  interface and dashboard, recordings, plugins, the configuration reference
  split by section, the command line, coming from Trunk Recorder, and
  troubleshooting. The README is now a short overview with links.
- **Windows:** closing the console window, Ctrl-Break, signing out or
  shutting down now saves the calls in progress before quitting, as Ctrl-C
  does (closing the window used to lose them).
- **Upload script:** the WAV is always written for it, so its first argument
  is never a missing file (with an M4A encoder installed and Keep the audio
  off, it used to be).
- A plugin that needs a recorder-wide setting (an API key, say) isn't started
  until it's set; the log and the Health tab say which setting is missing.
- File name formats: `{signal}` and `{noise}` give the call's levels in whole
  dBFS, as Trunk Recorder does (they were always 0).
- Informational protocol notes (a DMR site's colour code and kind, NXDN
  RAN and site, channels learned) are logged as information, not as errors.
- The browser version keeps settings it doesn't know when it saves, as the
  desktop app does.
- **Import Trunk Recorder config** also brings Broadcastify's `broadcastifyOTA`
  and talkgroup allow / deny lists, Rdio Scanner's talkgroup allow / deny
  lists, and the global `defaultMode` (to each SmartNet system).
- Setup: the **multi-site with …** chip groups sites as the recorder does
  (SmartNet, NXDN, and sites grouped by what their control channels
  announce); a headerless talkgroup file downloads with a header row; the
  conventional CSV help lists every mode and the Tone column; the Linux dongle
  hint covers both RTL-SDR USB IDs.
- Dashboard: the RF page's band and the Decode page's **In band** use each
  source's guard band; the setup guide's coverage step does too. Plugin
  Health cards show a plugin's own figures (simplestream's packets sent and
  dropped).
- A call whose uploads never report back within an hour has its spooled files
  moved to the recordings folder at once, instead of staying in the RAM spool
  for another hour.
- `survey` and `rolloff` refuse an unknown `--format` (they read it as cu8);
  `rolloff` on a capture takes `--format`. `--help` lists every command and
  option.
- Linux: `install.sh` creates the `plugdev` group where the distribution has
  none (Fedora, Arch) and adds you to it, so a headless service can open the
  dongles.
- The Docker image is published to Docker Hub as
  `robotastic/trunk-recorder-pro` for each release (`latest`, `0.1.5`, `0.1`).

## [0.1.4] — 2026-10-04

- **NXDN** (Kenwood NEXEDGE, Icom IDAS), at both rates — NXDN48 (6.25 kHz)
  and NXDN96 (12.5 kHz):
  - conventional channels, `"mode": "nxdn48"` / `"nxdn96"`, split by RAN
    and group in the Tone column (`RAN 5 TG 201`);
  - trunked `type` `"nxdn"` systems: Type-C (a control channel; channel
    numbers from `lcnTableHz`, the site's Direct Frequency Assignment, or
    learned from the voice frequencies in `nxdnChannelsHz`) and Type-D (IDAS
    distributed: every repeater watched, calls found by their SCCH);
  - Find my system recognises NXDN control channels and carriers; the
    dashboard shows a site's system and site code, RAN, channel table, the
    channel numbers not known yet, and its carriers;
  - call JSON `"ran"`, file name `{ran}`; `tool nxdnscan` / `tool nxdn` / `tool nxdnsynth`,
    `replay --nxdn48 / --nxdn96 / --nxdn-trunk`.

  Checked on recorded NXDN48 / NXDN96 signals and synthesized control and
  traffic channels; not yet on a live trunked system.
- The 4FSK receiver no longer counts the noise just before a signal comes
  up towards its levels (it decided those symbols late, by the levels of
  the time), so a transmission's first frames decode.
- Building from source needs Rust 1.95 or newer (the workspace is on the
  2024 edition).

## [0.1.3] — 2026-10-04

- **Folders and file names, built by dragging.** Setup → Recording (and a
  system's Recording override) has an editor for `filenameFormat`: drag in
  the call's fields, its start time (local or UTC), folder separators and
  your own text, with an example path as macOS / Linux or Windows would
  write it. The format is checked as you go — unknown tokens, a leading `/`
  or drive, empty folders, `..`, characters or names Windows won't take.
  A format with `\` for folders works as well as one with `/`. Time codes
  take `-` for no padding (`{time:%-m}`), so Trunk Recorder's
  `<year>/<month>/<day>` layout can be written as a format.
- **Talkgroups pasted from RadioReference** in Setup → Systems: copy the
  talkgroup tables from the system's page, paste, check the preview. Each
  category heading becomes the Category. Each system keeps its own list
  ("Copy from…" is gone), and Download saves it as a Trunk Recorder CSV.
  RadioReference's `De` / `Te` (only sometimes encrypted) are no longer read
  as `DE` / `TE`, which aren't recorded.
- **Talkgroup CSVs as Trunk Recorder reads them:** commas, semicolons, tabs
  or `|`, a spreadsheet's byte-order mark, headers in any case, and
  RadioReference's `DEC` / `Group` headings. After loading, Setup says what
  Trunk Recorder itself would refuse (no header row, no Mode or Description
  column, unknown columns) and which rows had no talkgroup number.
- Call rules: "Default (…)" in place of "As Recording (…)", "Reset to
  Defaults", and "Digital / Analog Level Adjustment, dB".
- **RAM spool** (`recording.ramSpool`, macOS and Linux): a call's files that
  only the upload plugins need wait in memory — a RAM disk on macOS, /dev/shm
  on Linux — and reach the recordings folder only when they're kept (an
  upload failed, or Keep the audio / call JSON is on). When it's full, calls
  go to the folder as before. The dashboard shows how full it is, with
  `spoolLow` / `spoolFull` events.
- **Spotlight** (macOS): the dashboard says when Spotlight is indexing the
  recordings folder — disk writes for every call — and how to exclude it.
- **CQPSK phase error** (`sys/<short>/cc/phaseErr`, RMS degrees: under 10
  clean, ~25 noise) as CQPSK's quality figure, where C4FM has its eye
  opening; the carrier offset graph reads correctly for CQPSK.
- **USRP:** a bigger receive buffer (`num_recv_frames=256` unless the
  device args set it) and, on macOS, the receive thread at interactive
  priority — a B200 at 8 MSPS was losing samples whenever the computer was
  busy.
- Dashboard: each source's waterfall is back on the RF page; with several
  systems, Radio system shows each one separately.
- Web build: the screen stays awake while recording (phones and tablets
  froze the tab), and calls can be downloaded as one .zip where there's no
  folder picker (Android Chrome, Firefox).

## [0.1.2] — 2026-10-03

**Breaking: config keys renamed.** Every key now carries its unit, and a
v0.1.1 config won't load until it's updated (the app says which field it
couldn't read). Rename in your config.json:

| v0.1.1 | v0.1.2 |
|---|---|
| a source's `kind` | `type` |
| `controlChannels` | `controlChannelsHz` |
| `voiceChannels` | `voiceChannelsHz` |
| DMR `channels` | `dmrChannelsHz` |
| `lcnTable` | `lcnTableHz` |
| `bandplanBase` / `bandplanSpacing` / `bandplanHigh` | `bandplanBaseHz` / `bandplanSpacingHz` / `bandplanHighHz` |
| Airspy `gain` / `lnaGain` / `mixerGain` / `vgaGain` | `gainStep` / `lnaStep` / `mixerStep` / `vgaStep` |
| `controlWarnRate` | `controlWarnRatePerS` |

Frequencies are in Hz everywhere (the MHz some DMR and SmartNet fields
accepted is gone).

- **Guard band per source** (`guardHz`, default 75 kHz at each edge) in place
  of the fixed 90 % of the sample rate, which left 120 kHz per edge at
  2.4 MSPS and 1 MHz at 20 MSPS. Trunk Recorder left 32–64 kHz, so a config
  with channels near the edge of a source may need its centre moved, or a
  smaller guard.
- **Profile roll-off** (Setup → Radios, offered when a source is added; also
  `trunk-pro rolloff`): listens to the radio for a moment, finds where its
  noise floor sags at each edge, and suggests a guard band — shown on a
  waterfall and spectrum, adjusted by dragging or with a slider, with the
  channels it would leave out. The suggestion is conservative: on an
  RTL-SDR at 2.4 MSPS the floor sags gently and the 3 dB point is
  140–180 kHz in.
- **A dashboard for running the recorder**, in place of the single page:
  - **Overview**: every system at a glance — today's calls, airtime and
    audio, recorders in use, calls missed; a card per system with its
    control channel's rate against its usual, what's on the air, and voice
    quality by frequency; the sources, the computer, the plugins, and what
    happened lately.
  - **RF**: each source's noise floor, headroom and clipping, frequency
    error against the control channels, dropped samples; the band with
    every channel's level above the floor; the waterfall on demand; a week
    of history.
  - **Decode**: control channel messages decoded and lost, the receiver's
    eye opening, P25 framing misses, voice frames lost — per frequency, with
    hints when a pattern points at the RF (a common offset: the source's
    ppm; a bad channel at a band edge).
  - **Radio system**: talkgroups by hour (new, unknown, encrypted, ignored —
    and an Ignore switch that takes effect at once), radios with their
    affiliations and who they talk with, call lengths, what happened to
    calls; a page per talkgroup and per radio.
  - **Plugins**: each plugin's results minute by minute, queue, upload time,
    the services it talks to, restarts.
  - **Platform**: CPU (all, and the recorder's), memory pressure, disks and
    the days of recordings left, internet reachability minute by minute —
    container limits respected, what a platform can't tell shown as such.
- **History**: a week of one-minute figures kept in `<data>/stats/`, and the
  radio registry (talkgroups, radios, frequencies heard) in `<data>/radio/`.
- **Events**: control channel lost / regained, a talkgroup or radio heard for
  the first time, a source dropping samples or clipping, a plugin's health
  changing, the internet going down, a disk filling — in the dashboard, and
  through the `Watcher` hook alert rules will use.
- **API**: `subscribe` (`spectrum` and the control channel `log` now come only
  to connections that ask), `stats`, `host`, `rfDetail`, `decodeDetail`,
  `monitorEvent`, `statsQuery`, `radioQuery` (docs/api).
- **Plugin SDK 0.2**: `metrics` messages (`Host::metrics`); `CallQueue`
  reports its queue, upload time and the service's state by itself.
- Talkgroup file changes (an Ignore flag, a tag) apply while recording.
- A source's last error is shown for 5 minutes after it.

## [0.1.1] — 2026-10-02

- **Faster on Raspberry Pi**: about half the CPU for the same output (the
  C4FM multi-symbol detector, Hamming soft decoding and the CQPSK receivers
  vectorised and shared). On a Raspberry Pi 5 recording a P25 site from one
  RTL-SDR: 5 % of a core with one call, under 1 point more for each further
  call; Trunk Recorder needs 4–6× as much (`docs/performance.md`).
- **Gain control per radio**: an AGC switch on every kind (RTL-SDR tuner,
  USRP, Airspy, SoapySDR); the Airspy's linearity or sensitivity step, or
  its LNA, mixer and VGA stages by hand; a SoapySDR device's gain stages
  (HackRF LNA / VGA / AMP, SDRplay IFGR / RFGR, …) one by one. Trunk
  Recorder's `agc`, `lnaGain`, `mixGain`, `ifGain` and `gainSettings` import.
- **AutoTune** (Trunk Recorder's `autoTune`, per source): each source's
  frequency error is measured on its P25 and SmartNet control channels and
  shown on the dashboard, with the ppm that would remove it; switched on,
  new voice channels open at the corrected frequency and a P25 control
  channel more than 150 Hz off is reopened (at most every 200 s). On the
  DCFD capture with the source set 1 kHz off: +1.31 ppm measured, every
  call's voice within 30 Hz of the 1.14 kHz expected. The call JSON's
  `freq_error` is now measured too (the voice's offset, averaged over the
  call).
- **Call rules for every system, and each system's own**: the Recording
  tab's call rules apply everywhere unless a system (or the conventional
  channels) sets its own under **Recording override**. New ones, after
  Trunk Recorder's: shortest call (`minDuration`), shortest transmission
  (`minTransmissionDuration`, key-ups and data bursts left out), longest
  call (`maxDuration`: saved in parts, nothing lost or repeated between
  them), digital and analog levels in dB (`digitalLevels` /
  `analogLevels`), an .m4a of every call (`compressWav`), audio and JSON
  deleted once every upload plugin has had the call (`audioArchive`,
  `callLog`, kept when an upload failed: `archiveFilesOnFailure`; a call no
  plugin takes is always kept), and folders and file names
  (`filenameFormat`, Trunk Recorder's tokens and time formats). An imported
  Trunk Recorder config brings these over: a setting the same on every
  system becomes the Recording tab's, the rest each system's own.
- **Several conventional systems**, as in Trunk Recorder: each with its own
  short name (folder), channels or channel file, squelch, Recording
  override, unit names and plugin settings (its own upload keys), switched
  on or off as a whole. Imported one for one from a Trunk Recorder config.
- **Ignore** column in the talkgroup file (`true`, `yes`, `1`, `x`; or
  Trunk Recorder's priority −1): those talkgroups are never recorded.
- **Unit names** (Trunk Recorder's `unitTagsFile` and `unitTagsMode`):
  `unit,name` lines or `/regex/,Name $1` patterns, per system; the call
  JSON's `srcList` `tag` and the interface use them.
- **Reception on every call**: the call JSON's `signal` and `noise` (dBFS),
  `snr` (dB) and `clean_voice_pct` (voice frames decoded cleanly); the call
  list shows the SNR.
- **A log, as Trunk Recorder's**: its line format and options (`logLevel`,
  `consoleLog`, `logFile` / `logDir`, `syslogFriendly`, `logColor`,
  `frequencyFormat`, `talkgroupDisplayFormat`, `statusAsString`,
  `controlWarnRate`), to stderr, daily files and the system log (syslog),
  with a status summary every 200 s. `--log-level` on the command line.
- **Plugin store**: the Plugins page installs, updates and removes plugins
  from the [plugin registry](https://github.com/TrunkRecorder/plugins),
  each download checked against the registry's SHA-256, and shows how
  each is running: calls handled, status, recent log. A plugin that isn't
  listed can be installed from its GitHub release, marked as not reviewed.
  `trunk-pro plugin search | install | update | uninstall` from the
  command line, and `list | describe | run` to try one against recorded
  calls.
- **Plugins set up in Setup**, in the config like everything else: a
  Plugins tab to turn each on and fill in its settings, and each system's
  card has its settings for every plugin that's on (an OpenMHz key, say).
  Settings are drawn from what the plugin describes; while recording,
  changes restart the plugins at once. Trunk Recorder's uploaders and their keys
  come over with an imported config.
- The built-in plugin list: OpenMHz 0.1.2, Broadcastify, Rdio Scanner and
  simplestream 0.1.1.
- **Interfaces of your own**: the WebSocket and call files the built-in
  interface uses, documented for developers (`docs/api/README.md`, served at
  `/api/docs`) and for an LLM building one (`/api/llms.txt`), with
  `client.js` (connection, state, live-audio player; `/api/client.js`),
  four examples (`/api/examples/`), the protocol's TypeScript types
  (`/api/protocol.ts`) and its JSON Schema (`/api/schema`, checked against
  what the recorder sends). The recorder serves any number of them — folders
  in `server.interfaces` (Setup → Recording → Interfaces) at
  `/ui/<name>/`, one of them at `/` if `server.home` says so, or
  `--ui <folder>` for one run — with the built-in interface always at
  `/builtin/`. Web pages from other sites are refused unless listed in
  `server.allowedOrigins`.

## [0.1.0] — 2026-10-02

The first release of the Rust rewrite: one self-contained program per
platform, with no GNU Radio, OP25 or other runtime dependencies.

- **P25 Phase 1** control channel and voice (C4FM and CQPSK/LSM simulcast),
  with receiver diversity and soft-decision FEC: 98–99 % of control messages
  on a simulcast site where op25's decoder gets 62 %.
- **P25 Phase 2 TDMA** voice (H-DQPSK, AMBE+2), descrambled with the
  system's WACN / System ID / NAC from the control channel.
- **Motorola SmartNet / SmartZone** (Type II) control channels: 3600 baud
  2FSK, soft-Viterbi OSW decoding, Trunk Recorder's OSW parser and band
  plans (800 standard / rebanded / splinter, 900, OBT `400_custom`). Voice
  follows the grant: P25 Phase 1 for digital grants, narrowband FM for analog
  (`defaultMode` for talkgroups never heard granted). Configured with Trunk
  Recorder's names (`type` "smartnet", `bandplan`, `bandplanBase`, …). On
  WMATA's OBT system: 90–99 % of OSWs where Trunk Recorder gets 40–60 %.
  SmartNet systems work alongside P25 ones (each system picks its type), and
  Trunk Recorder configs with SmartNet systems import.
- **DMR**: conventional channels (`mode` "dmr", each slot its own calls,
  with the colour code) and trunked sites (`type` "dmr"): Capacity Plus and
  Linked Capacity Plus followed by their link control on every repeater,
  Capacity Max / Connect Plus / Tier III by their grants. Logical channel
  frequencies are learned from the air (or Trunk Recorder's `lcnTable`);
  keyed checksums (restricted access) are recognised. Repeated blocks and
  embedded link control are soft-combined, which recovers most of them on a
  weak site. Voice through the Phase 2 AMBE+2 decoder. Trunk Recorder DMR
  configs import. `tool dmrscan` / `tool dmr` for captures.
- **DMR in Find my system and the dashboard**: the scan recognises trunked
  DMR sites (kind and colour code) and adds them; Business UHF / VHF bands.
  The dashboard shows a DMR site's rest channel, watched frequencies with
  each slot's call, and its channel table. Simplex / talkaround DMR (a
  mobile's bursts, nothing between them) is received: the 4FSK receiver
  leaves quiet stretches out of its timing and levels.
- **Weak signals**: the C4FM receiver (P25 C4FM and DMR) has a matched
  filter, takes its levels from the symbol clusters, and re-decides
  symbols by multi-symbol detection below the discriminator's threshold;
  SmartNet decides by tone energies. Half the codewords decoded at about
  6 dB less signal on P25 C4FM voice, 8 dB on DMR voice, 1.7 dB on
  SmartNet (`tool snr`, which measures it; see research/weak-signal.md).
- **Find my system finds SmartNet** too, and learns its band plan from the
  air (which carrier comes up when a channel number is granted) — on WMATA,
  exactly Trunk Recorder's hand-made `400_custom` plan, all four control
  channels and the voice channels, from one dongle.
- **Talker aliases**: the names radios send over the air with their unit
  ID (Motorola and Harris, Phase 1 and Phase 2 — Trunk Recorder's
  decoders), on trunked systems (SmartNet's P25 voice included) and
  conventional P25 channels. On DC's system: the same names Trunk Recorder
  decodes. The interface shows a radio's alias in place of its unit ID
  (the ID on hover), in live calls and history, and history can be
  filtered by it. Encrypted calls aren't recorded, but their voice channel
  is still followed (when a recorder is free) for the link control sent in
  the clear: who spoke and their aliases. Each system's aliases are kept between runs in
  `<shortName>.units.csv`, Trunk Recorder's `unitTagsOTA` format, and saved
  in each call's `srcList` as `tag_ota`.
- **Conventional channels**: analog narrowband FM and P25, alongside a
  trunked system or on their own. Found by energy in the spectrum the
  channelizer already computes (an idle channel costs almost nothing), opened
  with pre-roll so transmissions start in full; per-channel mode, name,
  talkgroup and squelch (dB above the measured noise floor). Kept in the
  interface (with CSV import and export), in the config, or in a linked CSV
  channel file to edit in a spreadsheet; Trunk Recorder's channel file and
  config import.
- **Unit IDs on analog calls**: MDC1200 and FleetSync (1200 and 2400 baud)
  bursts are decoded from the audio of analog calls, conventional and
  SmartNet, into `srcList`; an MDC1200 emergency flags the call. Always on,
  at about 0.02 % of a core per analog call being recorded.
- **Tones on analog calls**: the CTCSS tone (all 51) or DCS code (all 112,
  either polarity) each conventional FM call carries is identified and
  written to the call JSON as Trunk Recorder's `tone_detected` /
  `tone_confidence`, and shown in the call list.
- **Tones on conventional channels**: an analog channel's Tone (typed as
  RadioReference or Trunk Recorder write it: `151.4 PL`, `023 DPL`, `D023N`)
  records only transmissions carrying it. Several rows on one frequency
  split it by tone, each filed under its own talkgroup (numbered for you);
  a row with no tone takes the rest. Transmissions are held until their tone
  is known, so nothing is cut off. Trunk Recorder's channel file `Tone`
  column reads as is.
- **NAC and colour code on conventional channels**: the same Tone column
  takes a P25 NAC (`293 NAC`, `$293`) or DMR colour code, slot and
  talkgroup (RadioReference's `CC1 TS2 TG201`), so P25 users of one
  frequency are told apart by NAC and a DMR repeater's traffic picked by
  slot and talkgroup.
- **Heard codes**: under each conventional frequency, the tones, NACs and
  colour codes it has carried (recorded calls and transmissions no row
  took), kept between runs, each with an **Add** that makes a row for it.
- **Find my system**: a first-run survey for people who don't know their
  frequencies. It scans the land-mobile bands (800 / 700 / 900 MHz, UHF,
  VHF, optionally UHF federal and T-band) for carriers that never key down,
  checks each with the P25 receivers, then listens to the best control
  channel and reports its WACN / System ID / NAC / site, band plan,
  alternate control channels, neighbouring sites and voice channels. From
  the frequency the channel announces versus where it is heard, it measures
  the radio's frequency correction (ppm); on an RTL-SDR it also picks the
  gain. **Add this system** adds it with a site lock, and sets the ppm, gain
  and a center that covers the most voice channels seen. Also `trunk-pro survey`.
- **Several systems and sites at once**: each P25 system — or each site of
  a multi-site system — follows its own control channel, with its own short
  name (folder), band plan, talkgroups and modulation, sharing the sources
  and recorders. A **site lock** (NAC, WACN, System ID, RFSS, site; filled in
  by the survey) keeps each on its own control channel; neighbouring sites a
  control channel announces can be added with one click. The dashboard
  groups sites of one system and filters calls, history, log and live audio
  by system; sources left on Auto are placed over the systems not yet
  covered. Configs with one system carry over unchanged, and a Trunk
  Recorder config's P25 systems are all imported. `trunk-pro replay
  --system name:Hz[:nac=…,site=…]`.
- **Calls heard on several sites are saved once** (Trunk Recorder's
  `multiSite`). Sites are grouped into systems automatically, by the WACN /
  System ID (P25) or System ID (SmartNet) their control channels announce;
  a `siteGroup` name groups DMR sites or ISSI-linked systems. Where Trunk
  Recorder records only the first site's grant, every copy is recorded here,
  and the one decoded most cleanly is kept, so a site fading mid-call
  doesn't cost the call. The talkgroup CSV's **Preferred Site** (or Trunk
  Recorder's **Preferred NAC**) wins when its copy is nearly as good. Live
  audio plays one copy; the dashboard shows "also on …". On by default
  (`recording.dropDuplicateCalls`). Trunk Recorder imports keep their
  multi-site settings. `--system …:group=name` for replays.
- **Several RTL-SDRs** feeding the systems, over a pure-Rust USB driver (no
  librtlsdr / libusb to install). New dongles start at 25.4 dB gain: higher
  gains overload the front end near strong 800 MHz transmitters (about 3x
  the voice-frame errors at 38.6 dB).
- **USRP and Airspy** sources (optional): used when UHD / libairspy is
  installed, found at run time by the same binary.
- Captures in `cu8`, `cs16` or `cf32` (GNU Radio / UHD) formats.
- **Trunk Recorder–compatible output**: WAV + call JSON in Trunk Recorder's
  folder layout and field names; talkgroup CSV import; import of a Trunk
  Recorder config. `error_count` is the call's FEC-corrected bit errors,
  and `errorList` breaks them down per 10 s of audio (errors, repeated or
  muted frames, worst frame) so bursts stand out.
- **Plugins**: programs of their own that the recorder runs while it records
  and tells what happens — calls starting, ending and landing on disk, radio
  activity, live audio, status — over JSON lines on stdin/stdout. They only
  watch; a plugin that crashes is restarted, and one that falls behind loses
  events rather than slowing the recorder. Settings in `plugins.json`
  beside the config. Calls are encoded to M4A once for every plugin that
  asks (ffmpeg, macOS's afconvert or fdkaac, whichever is there; WAV only
  without one). `trunk-pro plugin list | describe | run` to look at plugins
  and run one against recorded calls. The `trunk-recorder-plugin` crate is
  the protocol and a Rust SDK. A **Plugins** page lists them: turn each on
  or off, fill in settings drawn from what the plugin describes (its own and
  for each system), see whether it's running and how many calls it handled,
  its recent log, and the M4A encoder. Changes apply at once while recording.
- **Vocoder frame capture** (setting "Save vocoder frames"): each call's
  decoded voice frames and error counts as `<call>.frames.jsonl`;
  `trunk-pro tool revoice` vocodes one again.
- **Browser interface**: setup, live status, waterfall per dongle, active
  calls with live listening, recent recordings.
- **Unattended use**: start recording at launch (`--start` / a setting),
  Ctrl-C / SIGTERM / Quit save calls in progress, a systemd service file;
  opening the app again shows the running instance.
- **Browser version**: the same engine as WebAssembly, WebUSB dongles, calls
  stored in the browser and exportable to a folder.
- Packages: macOS app (universal, DMG), Linux x86-64 / ARM64 (glibc 2.28+)
  with an installer, Windows 64-bit, and the browser build.
