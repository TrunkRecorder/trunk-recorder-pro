# RTL-SDR wedge

Makes an RTL-SDR stop sending samples while it stays plugged in, as a wedged dongle does, to test
how a source recovers. Linux only, with access to the dongle (as recording from it needs).

```
./wedge.py                     # the RTL-SDRs plugged in and their USB ports
./wedge.py 1-5.4               # wedge the dongle at port 1-5.4
./wedge.py 1-5.4 --for 30      # wedge it again every half second for 30 s
./wedge.py 1-5.4 --release     # let it stream again
```

It holds the chip's bulk endpoint in reset, the register write a driver sends to stop the stream,
beside the driver that has the dongle open. The source then hears nothing: after 2 seconds it's
taken for stalled, its USB device is reset (Linux and macOS) and it's opened again. A dongle opened
again streams again anyway, since opening it clears that register; a real wedge often doesn't
clear until the USB device is reset, which is why a stall resets it.

With `--for`, a dongle wedged again soon after it comes back may or may not have sent samples in
between; the log says whether it was reset again (`stalled: reset its USB device`).
