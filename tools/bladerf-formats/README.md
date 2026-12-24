# bladeRF formats

Records from a bladeRF with each sample format (sc16, sc12 packed, sc8), with and without
oversampling, and prints what the recorder measured for each: the rate the samples came at, the
samples dropped (by the radio, by the queue), the peak level, and how the source said it opened the
board. Two modes the board can't run (oversampling with sc16, and 122.88 MSPS without oversampling)
are expected to be refused, with a reason.

```
pip install websockets
./check.py                                    # every mode, the first bladeRF, 20 s each
./check.py --modes sc8,over --seconds 60      # some of them, longer
./check.py --serial 946bb0a2 --center 462e6   # another board or frequency
./check.py --trunk-pro path/to/trunk-pro      # another build (default: target/release/trunk-pro)
./check.py --modes sc16 --stall 0.5           # pause the recorder halfway: the board overruns
./check.py --fpga hostedxA4.rbf --expect-refused sc12,over-sc12   # an older FPGA image
./check.py --modes over,over --ticks          # a mode twice, with the rate of each second
./check.py --modes over-sc12 --rate 100e6     # another rate
./check.py --modes over-sc12 --threads        # and each busy thread's CPU and page faults
./check.py --modes over-sc12 --cpus 4-11      # the recorder on these CPUs only
./check.py --modes soapy,soapy-fast           # the board through SoapySDR (SoapyBladeRF)
```

It starts with the versions of libbladeRF and of the board's firmware and FPGA image. `--fpga`
loads an image into the board's RAM before the runs (`bladeRF-cli -l`), not its flash: a power
cycle undoes it. libbladeRF opens a board whose firmware is 2.5.0 or later only with FPGA 0.16.0
or later, so older images need older firmware. `--expect-refused` names the modes the board
should refuse (default: `over-sc16,fast-sc16`); an original bladeRF refuses sc12, sc8 and every
oversampling mode. `--stall` pauses the recorder (SIGSTOP) for that many seconds halfway, so the
board overruns: with sc16 and sc8 the source counts what was lost as `dropped/driver`. The
seconds before the samples reach the rate set (the board starting up) are left out of the
measurement, and the line says how many.

`--threads` adds the recorder's busy threads from the third second to the end: each one's share of
a core in user and kernel time, and its minor page faults a second (`dsp-0` decodes, `source-0`
reads the radio). `--cpus` runs the recorder on those CPUs only (`taskset -c`): on a hybrid CPU,
whose cores differ in speed and cache, a thread's share of a core depends on where it ran, so
builds are compared on one kind of core at a time, by turns. The `soapy` and `soapy-fast` modes
(10 and 61.44 MSPS) open the board through SoapySDR instead (`"type": "soapy"`,
`driver=bladerf`); they aren't in the default run.

Each mode runs `trunk-pro serve` on a config of its own in a temporary folder, with one bladeRF
source and one FM channel, so the usual config, calls and data aren't touched. Close anything else
using the board first.

sc12 has no timestamps, so samples the board drops can't be counted there: a measured rate under
the one set is the sign. At 122.88 MSPS sc8 takes 246 MB/s of the USB and sc12 369 MB/s, so a USB 3
port of its own; `dropped/queue` counts samples the recorder itself couldn't keep up with.
