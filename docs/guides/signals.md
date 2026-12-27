# Signals

Dispatch sends more than speech: a two-tone page to set off a station's pagers, a long alert tone,
a hi-low warble, a DTMF or KNOX string to start a siren, a repeater's Morse ID. The recorder finds
these in every call's voice, keeps them in the call's JSON, and lists them on each system's page.
A pattern you give a name to is a **signal**: calls that carry it say so, and plugins are told it
by name the moment it's heard.

## Where tones come from

| Voice | How tones are found |
|---|---|
| P25 Phase 2, DMR, NXDN | The radio often sends a tone as tone frames, which name it exactly (to the nearest 31.25 Hz) and its level |
| P25 Phase 1, analog FM | The tone is in the sound itself, and measured (to a few tenths of a percent) |

Half-rate radios that don't send tone frames are measured like Phase 1. A tone found in the audio
has to hold steady for a while before it counts (a tenth of a second for a key, more for a lone
beep), so speech is rarely taken for one. A Morse ID's dots are shorter than that: they're
read only as part of a Morse ID, among at least two dashes at the same pitch, and are not listed
as tones of their own (nor is an element that sounds like a voice's pitch). The same detectors pick up an analog call's unit IDs
(MDC1200, FleetSync) and its CTCSS tone or DCS code: see [Tones and access codes](tones.md).

## What the tones make up

Each call's tones are put together into patterns:

| Pattern | What it is |
|---|---|
| `two_tone` | A page: tone A, then tone B. Its timing names its format (`Quick Call II` 1 s + 3 s, `Quick Call I`, `GE Type 99`, …) |
| `long` | One tone held a second or more: an alert tone |
| `hi_low` | Two tones taking turns: a warble |
| `pulsed` | One tone on and off |
| `digits` | A DTMF or KNOX string |
| `morse` | A CW ID, as text |
| `sequence` | A run of short tones: selective calling, a chirp |
| `beep` | A short tone on its own |

For a two-tone page, the recorder also suggests which paging codes the tones may be, likeliest
first: Motorola's Quick Call II pairs (with the pager code when its encoding plan pairs them), then
other plans' tones. Tones that no plan has are "custom tones". A pattern is told about a second
after its last tone: a page a second after its B tone ends, a DTMF string or Morse ID a second after
its last digit or letter. A call heard on several sites of one system is told once, from the copy
whose audio is played. The call's JSON has the same patterns once it's saved.

## The Tones card

At the bottom of each system's page on the **Radio system** tab, the **Tones** card lists every
pattern heard in the span you've chosen: which talkgroup carried it, its tones and timing, the
codes it may be, how often, when last, which radios sent it, and the signals it is. ▶ plays the
call it was last heard on, in the Listen player; when that call wasn't kept, it plays the tones in
the browser instead. The columns are **Talkgroup**, **Heard**, **Likely**, **Times**, **Last** and
**Sent by**. **Add** (for people who may edit) opens **Signals** on the system's card in Setup with
the pattern filled in as a new signal: its id comes from the talkgroup's alpha tag (or the pattern's
name), with `_2`, `_3` added if that id is taken, and it counts only on that talkgroup. Change
anything you like, then press **Add** there to keep it. Once a pattern is a signal, its name (or its id,
when it has none) shows as a chip in place of **Add**, as on the Listen page; hover it for the id.

Above the table, the system's signals are listed as chips (or "No signals yet"). **Show** chooses
what is listed: **Heard** (without beeps), **With beeps**, or only **Signals of <system>**, each
with its count. A lone beep is listed only when it's one of the system's signals, under **With beeps**:
most others are speech or background noise. A call's JSON has them all.

## Editing signals

A system's signals are in Setup → Systems, in the system's card, under **Call path**
→ **Signals** (a disclosure, listing how many there are). Type
one in from a paging list: each kind asks for what it is, a page's tone A and tone B, a long tone's
one tone, DTMF or KNOX digits, a Morse ID's text. Lengths are only what ▶ plays (pressed again, it
stops): they aren't matched, since pagers vary them. A long tone's signal also counts a `beep` of
0.85 s or more, as a 1 s tone may be heard a little short; the pattern is still listed as a beep. A signal is kept once it has what it needs.
Each signal has **Edit**, **Remove** and ▶ buttons, and a plugin that can use signals (to add one to its own settings, say) adds a button of its own.

## How near a tone has to be

A tone heard counts as a signal's within **±1.5 %** of it when it's measured in the audio (P25
Phase 1, analog): what selective-calling decoders are made to accept, and narrower than the 2.75 %
between neighbouring Quick Call II tones. A P25 Phase 2 tone frame names a tone only to the nearest
31.25 Hz, so from tone frames it's ±(15.7 Hz + 0.5 %); below about 1.1 kHz that's wider than the
step between QC2 tones, and neighbouring tones can't be told apart there. **Extra tolerance, %**
widens both. The note under a signal being edited says what that comes to for its tones, and names
any other paging plan's tone it would take in too (Quick Call I and II, GE Type 99, Reach, AvCall).
Digits and Morse text match exactly.

## Where signals go

- **The call's JSON**: `tone_patterns` lists every pattern with the signals it is, and `signals`
  lists the call's signals. See [Recordings](recordings.md#the-call-json).
- **The log**: each pattern heard, and the signals it is, as an info line. Here and for plugins, a lone
  beep counts only when it's a signal.
- **The event feed** on the dashboard: each signal heard.
- **Listen**: each call's signals by name, on its row and on the display; the calls' filter box
  finds them, and **Signals only** lists just those calls. See [Listen](interface.md#calls).
- **Plugins** subscribed to `tone_pattern` hear every pattern as soon as it's over, with the
  signals it is (if any). A plugin's [delays](../configuration/plugins.md#delays) hold it, as they
  do its calls; one heard in voice decrypted with your keys goes only to plugins allowed decrypted
  calls. See [Plugin events](../developer/plugins/events.md#tone_pattern).

The signal settings are in the [systems reference](../configuration/systems.md#signals).

## What it costs

Finding tones costs about 0.013 % of one processor core for each call being recorded (measured on
ten minutes of speech with pages in it): next to nothing beside receiving and decoding.
