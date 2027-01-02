# A radio on another machine: SoapyRemote

This page covers recording from a radio plugged into another computer through **SoapyRemote**: the
recorder runs on one machine, and the radio sits on a second one near the antenna, which sends its
samples over the network. The examples use an Airspy, the case this page was checked against (with
SoapyRemote 0.5.4 and SoapyAirspy 0.2.1); other radios with a SoapySDR module work the same way, with
their own formats and settings.

Two other ways to reach a radio over the network need no SoapySDR: an RTL-SDR behind `rtl_tcp`, and
Airspy's SpyServer ([Radios on the network](../install/other-radios.md#radios-on-the-network-rtl_tcp-and-spyserver)).
A SpyServer usually offers an Airspy R2 at 2.5 MSPS and less. SoapyRemote carries the radio's full
rate, 10 MSPS on an R2, at the cost of a busier network.

## Setting it up

**On the radio's computer** (the server): SoapySDR, the radio's module and SoapyRemote's server. On
Debian and Ubuntu that's `soapysdr0.8-module-airspy` and `soapyremote-server`. Check the radio is
found there with `SoapySDRUtil --find="driver=airspy"` (in `soapysdr-tools`), then run the server:

```bash
SoapySDRServer --bind
```

It listens on port 55132. Run it as a service that is started again whenever it exits (see
[Restarts and outages](#restarts-and-outages)).

**On the recorder's computer**: SoapySDR and SoapyRemote's client module, `soapysdr0.8-module-remote`
on Debian and Ubuntu ([installing the drivers](../install/other-radios.md#installing-the-drivers)).
Restart Trunk Recorder Pro, and `trunk-pro devices` lists the `remote` module.

**The source**: in **Setup → Radios**, add a **SoapySDR** source. The server announces itself on the
local network (mDNS / Bonjour, `_soapy._tcp`, through Avahi on Linux), and the recorder finds it
within seconds, without a search:

| | |
|---|---|
| **SoapyRemote** row | Each server found: its host name and how many radios it offers. *Not listed*, with why, when they can't be (the client module missing here); *in use* when a source already uses it (it isn't asked again while it streams) |
| **Device** list | Its radios, as *AirSpy One [serial] on 192.168.1.20:55132*: pick one for its arguments, the server, its driver, serial and `remote:prot=tcp` |
| **Find** | Asks every server again, through SoapyRemote's own search (and finds ones on networks that don't carry mDNS, by SSDP) |

A server on another network (a VPN, a tailnet) isn't announced here: type its arguments, such as

```text
driver=remote,remote=tcp://<server>:55132,remote:driver=airspy,remote:prot=tcp
```

- `remote:` keys are passed to the server with the prefix taken off: `remote:driver=airspy` opens an
  Airspy there. With more than one, add `remote:serial=...`: SoapyAirspy matches the serial in
  lowercase hex without leading zeros, as `SoapySDRUtil --find` prints it. Once the source opens, its
  card on the RF page shows the serial the server's Airspy reported, in the same form, so you can see
  which one you got.
- `remote:prot=tcp` carries the samples over TCP. The default is UDP, which can lose packets on a busy
  link, and in which the server sends to ports on the recorder's computer rather than the other way
  round.
- **Sample rate**: one the Airspy offers (an R2's 10 or 2.5 MSPS). Setup lists them once the source has
  opened.
- **Gain**: SoapySDR sources start with AGC on. For an Airspy, turn it off and set the **Gain stages**
  `LNA`, `MIX` and `VGA`, or let [`trunk-pro tune`](../command-line.md#tune) search them along
  libairspy's linearity table, as it does for an Airspy plugged in here.
- **Firewall**: for the TCP example, every connection is from the recorder to the server: port 55132, then, for each stream,
  a port the server picks at random and tells the recorder. Let the recorder's address through to the
  server program, not one port.

An Airspy behind SoapyRemote is turned into IQ by libairspy on the server; the recorder's own Airspy
source does that itself. The two filter slightly differently, so when you move a radio, compare each
site's SNR on the [RF page](dashboard.md#rf) before and after, the ones near the band's edges
especially.

## The network

The samples cross the network as the radio's own format, which for an Airspy is 16-bit IQ (CS16):
about 40 MB/s (320 Mbit/s) at 10 MSPS and 10 MB/s at 2.5 MSPS, before protocol overhead. Use a wired
gigabit link, and nothing else heavy on it.

SoapyRemote asks for 42 MiB socket buffers (16 KiB on macOS). Linux grants no more than `net.core.rmem_max` (receiving,
on the recorder) and `net.core.wmem_max` (sending, on the server) allow, and SoapyRemote says so in
the log when it got less: `StreamEndpoint resize socket buffer: set 43008 KiB, got … KiB`. SoapyRemote
ships a sysctl file with both at `104857600`; set them on both machines.

**Smaller formats aren't available for an Airspy.** SoapyRemote's `remote:format`, `remote:mtu` and
`remote:window` are stream arguments, and Trunk Recorder Pro opens the stream without any, so the
defaults apply. Put in the device arguments they are passed to the server's driver instead, where
they change nothing. SoapyAirspy streams only CS16 and CF32 in any case, so CS12 or CS8 on the wire
would need changes to SoapyAirspy or SoapyRemote.

**USB packing** is a SoapyAirspy setting: `bitpack=true` in **Device settings** (or
`remote:bitpack=true` in the device arguments) sends the Airspy's 12-bit samples packed over its USB
cable, a quarter less traffic between the Airspy and the server. The network stream stays CS16. Its
effect on drops hasn't been measured.

## Dropped samples

A remote radio can lose samples on either computer, and both show as **Dropped** on the RF page:

- **On the server**: when its computer doesn't collect the samples from the Airspy in time,
  SoapyAirspy drops what it was holding and reports an overflow, which is passed on to the recorder.
- **On the recorder**: when its decoder can't keep up and the queue to it is full, as with any radio
  ([Dropped samples](../troubleshooting.md#dropped-samples)).

So look at both computers, and at the link between them: their CPUs, the server's USB bus, and
anything that runs on either now and then. The causes in Dropped samples apply to the server too.

Drops that come at a regular period point to a periodic job on one of the two machines. In one setup,
the drops lined up with each scrape of a GPU metrics exporter on the server, which ran `nvidia-smi`
asking for about 120 fields every 30 s. Two hours with the exporter off had none, against eight in
the two hours before, and limiting it to a handful of fields kept them away over a two-hour check.
That's one machine, not a rule. SoapyAirspy holds eight of the Airspy's transfers (about 50 ms at
10 MSPS), so anything that keeps the server from reading them for longer than that can do the same.

**The count is an estimate.** An Airspy's samples carry no timestamps, so the recorder counts each
overflow as one network buffer, about 1,000 samples over TCP, while the server may have lost one or
more of the Airspy's 65,536-sample transfers (6.5 ms each at 10 MSPS). A bigger shortfall that goes on is
also found against the wall clock and counted as **Unreported**, but only once the samples come slower than a
crystal allows for a minute and a half: over the network, samples late are only late (TCP holds them up now and
then). See [A radio over the network](../troubleshooting.md#a-radio-over-the-network). Judge
drops by **how often** rather than how many samples: count the minutes with any, in windows of the
same length (an hour, say), before and after a change. The RF page's **Over time** chart shows them,
and `statsQuery` gives the per-minute `<source>/dropped` series (`src/soapy-<host>:<port>`, by the server's address in lower case, the port `55132` when `remote=` leaves it off: one server however it's spelled)
([Statistics and history](../api/README.md#statistics-and-history)). Leave out the minutes around a
deliberate restart, and press [Reset counts](dashboard.md#reset-counts) after a fix so a new drop
stands out.

## Restarts and outages

- **The first reads after the stream opens can be empty**: SoapyRemote's server sends from the moment
  the stream is set up, before the radio starts. That's normal; when it happens the log says once
  `SoapySDR: the stream's first reads are empty (SoapyRemote sends before the radio starts): reading on`.
  Before 0.5.3 a remote Airspy never streamed: the recorder reopened it about eight times a second.
- **The server restarts, or the connection breaks**: when SoapyRemote reports the stream as broken,
  or its reads go on returning for 10 s without a sample (`SoapySDR: no samples for 10 s`), the
  source shows an error and is opened again every few seconds until the server answers, without
  restarting the recorder.
- **The connection stalls silently**, with neither end closing it: SoapyRemote's TCP receive has no
  time limit, so a read caught in the middle of a network buffer can wait indefinitely, and the
  10 s check above never gets to run. Recovery from that hasn't been established. A remote source
  that stays silent with no error is a sign of it; restarting the recorder closes the connection.
- **The recorder restarts or stops**: it closes the stream, and the server lets go of the radio.
- **The recorder's computer loses power, or the network fails without either end closing the
  connection**: SoapyRemote's server waits on its clients with no timeout or TCP keepalive, so it can
  keep the Airspy open, and the recorder may not open it again until `SoapySDRServer` is restarted. If the source keeps failing
  to open after such an outage, restart the server.
- **A server built with DNS-SD (Avahi) exits when the Avahi daemon goes away** (`Exiting
  prematurely...`), a restart of Avahi included: another reason to run it as a service that is
  started again.

To notice a remote radio that has stopped, watch its light on the RF page, or its
`<source>/samples` series ([Statistics and history](../api/README.md#statistics-and-history))
falling to zero.
