# TETRA

This page explains how Trunk Recorder Pro follows and records trunked TETRA sites (TETRA trunked
mode, π/4-DQPSK): what it needs, how to set one up, and what isn't handled. Every key is listed in
the [trunked systems reference](../configuration/systems.md#tetra).

> **Little tried on live systems.** It has recorded one site of one 800 MHz system for
> about a day, and been tested on synthesized signals. Reports and captures are very welcome.

## What it handles

- The control channel: the cell's identity (country and network codes, colour code, location
  area), registrations, the group each radio selects (as its affiliation; not the groups it only
  scans), and calls: talkgroup, radio, priority, emergency and end-to-end encryption.
- The neighbouring sites it announces, each with its network (MCC and MNC), location area and main
  carrier, to add in one click ([Multi-site](multi-site.md)).
- In the [control channel log](dashboard.md#control-channel-log): why calls ended, status messages by
  their number, and short data by kind and size (its contents aren't read).
- A site tuned to one of its other carriers: the cell says where its control channel is, and the
  site goes there. A warning says so when that can't be received (no source covers it, or it
  doesn't decode); it's tried again every five minutes.
- Voice on any of a carrier's four slots, the control channel's own carrier among them.
- Voice on the cell's other carriers, when a source covers them.

Not handled: direct mode (DMO), the uplink, QAM carriers (TEDS), data and messages, decryption, and
calls whose signalling is air interface encrypted (they aren't seen). A call marked end-to-end
encrypted is followed and not recorded unless
[encrypted calls are](../configuration/recording.md).

## Setting it up

In **Setup** → **Systems**, **Add a system** and set **Type** to **TETRA**. Give its site the
main carrier's frequency under **Control channels, MHz**; more are fallbacks. The cell tells its
calls' channels itself: no channel table is needed. [Scan for systems](find-my-system.md) finds TETRA
carriers and adds them.

```json
{ "shortName": "metro", "type": "tetra",
  "sites": [{ "controlChannelsHz": [858562500] }] }
```

The site lock's **MCC** and **Network** are the cell's country and network codes (MCC, MNC), and its
**Site** the cell's location area. A neighbour added from the dashboard or the survey is locked to its
address; Setup shows the lock and clears it.

## Recording voice: the codec's tables

TETRA's speech codec needs two tables that exist only in the archive ETSI publishes with
EN 300 395-2. Whether they may be passed on isn't established, so they don't come with Trunk
Recorder Pro: get the archive from [ETSI's page for EN 300 395-2](https://www.etsi.org/deliver/etsi_en/300300_300399/30039502/)
yourself, under its terms. Take version **V1.3.3**, `en_30039502v010303p0.zip`: it's the one tested.

Make a folder named `tetra-codec` beside the [config file](../command-line.md#running-the-app-serve),
put the archive (`en_30039502v010303p0.zip`) in it as it is. The two files out of
it (`CLSP_334.TAB` and `ENER_QUA.TAB`) do as well.

Without them calls are followed and shown as **no decoder**, and the log says so when recording
starts. A TETRA system's card in Setup says which: **Speech codec: Found**, or **Needs setup**, with
ETSI's download link and the folder to put the archive in (with a copy button). It looks again
every 30 seconds, while recording too: calls are recorded from when they're found, without a restart.

## Slots

The dashboard and the log number slots 1 to 4, as TETRA does. The call JSON's `tdma_slot`, and the
number in a recording's file name, count from 0, as they do for every system.

## Whose voice a slot carries

A site gives each call a number, its usage marker, with its channel, and the slot says that number all the while the call's
voice is on it. A call is recorded only from voice under its own. When the slot goes over to another number, the site has given it
to another call, and the first call ends there (`end_reason` `reassigned`), even if neither its end nor the other call's start was
heard. A call set up without a number takes whatever its slot carries until it ends.

## Diagnostic tools

```bash
trunk-pro tool tetrascan <capture.cu8> --center Hz [--fs Hz]      # the TETRA carriers in a capture
trunk-pro tool tetra <capture.cu8> --center Hz --freq Hz [--messages] [--speech prefix]
trunk-pro tool revoice <speech.chd | frames.jsonl> <out.wav> [--tetra-codec <folder or .zip>]   # frames to audio
trunk-pro replay <capture.cu8> --center Hz --rate Hz --cc Hz --tetra [--tetra-codec <folder or .zip>]
```
