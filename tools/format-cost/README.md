# format-cost

The CPU a replay takes per second of air, by the capture's sample format: cu8 (8-bit), cs16
(16-bit) and cf32 (float). No radio needed: one synthetic capture (noise and an FM carrier) is
written in each format and replayed with one FM channel.

```
pip install numpy
./run.py                                          target/release/trunk-pro, 61.44 MSPS, 2 s captures
./run.py --against old/trunk-pro                  two builds, run by turns, and the difference
./run.py --rate 122.88e6 --seconds 1 --runs 5     another rate, more runs
./run.py --cpus 0-3,12-15                         on these CPUs only (one kind of core)
```

Each figure is the replay process's user and kernel CPU time over the capture's length, the median
of `--runs` (and the range): 1.0 means one core, all of it, to keep up. From that, the MSPS one core
keeps up with in that format. A replay runs the source's conversion and the decoding on one thread,
so this is the whole cost of a format, not the decoding thread's alone
(`tools/bladerf-formats/check.py --threads` shows that, live). On a hybrid CPU, whose cores differ
in speed, `--cpus` keeps the builds compared on the same kind. The captures are written to a
temporary folder: about 0.5 GB at the defaults, cf32's half of it.
