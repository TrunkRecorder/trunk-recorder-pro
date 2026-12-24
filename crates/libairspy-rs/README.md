> **Trunk Recorder Pro's fork** of [libairspy-rs](https://github.com/jasonherald/libairspy-rs) 0.2.1
> (BSD-3-Clause AND MIT, see `LICENSE` and `NOTICE`): the `libairspy` crate of that repository,
> kept in this workspace as the built-in driver of the Airspy R2 / Mini and the HydraSDR RFOne
> (`crates/trunk-pro/src/radio/airspy.rs`). What's changed, to match C libairspy where
> the port didn't yet, and to fit the recorder:
>
> - **Packing off at open**, as `airspy_open_init` leaves it (a radio left packing by another
>   program would otherwise stream packed samples read as unpacked).
> - **Receiver off at open, and the rate table asked twice** (`ask_twice`, 100 ms apart): a radio
>   left streaming (its program killed) or just plugged in can miss the first requests, and C's
>   single query then takes the fallback pair, an R2's rates for a Mini too. A receiver that couldn't be switched off
>   as the device closed is logged (not for one unplugged).
> - **Conversion filters** can be replaced (`set_conversion_filter_float32` / `_int16`), as
>   `airspy_set_conversion_filter_*`.
> - **The consumer can be the caller's thread**: `start_rx_polled` and `recv` hand each block to
>   a closure on the thread that asks, with a timeout, so a receiver that isn't `Send + 'static`
>   takes samples without a thread and a queue between. `start_rx` (a callback on a thread of
>   the driver's, as C's) is unchanged.
> - **Receiver off before cancelling reads**: a stop halts sample delivery and resubmission.
>   The reader retains its USB endpoint and waits for receiver-off to return before cancelling
>   and draining outstanding transfers, even if the control request fails.
> - **Listing and opening by serial read what the operating system already knows** (the USB
>   serial string), without opening each radio: one that's streaming is listed, and isn't
>   disturbed. The descriptor is read from the device only when the system gave none.
> - **Why a radio wouldn't open is returned** (no access, in use), not "not found".
> - **HydraSDR RFOne** (`Family::Rfone`, `Device::open_family`, `list_family`): the same protocol
>   but for its USB ids (`38af:0001`, or the Airspy's with the firmware it shipped with), its
>   serial string (`HYDRASDR SN:`), a 64-bit frequency, a bias-T request of its own, an input
>   to pick (`set_rf_port`: ANT / CABLE1 / CABLE2) and the order the receiver starts in. From
>   libhydrasdr (MIT, see `NOTICE`). A radio is opened as the family its serial string and
>   firmware version say it is, so neither is taken for the other. Rates are the firmware's
>   (10 / 5 / 2.5 MSPS): libhydrasdr's host-side decimation and bandwidth setting aren't ported.
> - **Windows: the USB reader and consumer threads run at `THREAD_PRIORITY_HIGHEST`**, as C's.
> - `tracing` → `log`; the tokio and smol stream wrappers and the GPL `airspy-tools` crate
>   aren't included.
>
> Differences from C libairspy that are upstream's, and kept: a transfer error that passes is
> ridden out, not the end of the stream; the sample type can't be changed while streaming;
> `airspy_config_read` / `_write` and Android's `open_fd` have no counterpart.
>
> The IQ converters come from airspyone_host's last all-MIT revision (`bd15be38`), not its
> current ones, whose licence was changed in 2025 (see `NOTICE`): **don't port from the current
> `iqconverter_*` files.**
>
> The RFOne's requests are tested against a mock transport only, not yet a radio. The tests in
> `tests/device.rs` need an
> Airspy (`cargo test -p libairspy-rs --test device -- --ignored --test-threads=1`).

# libairspy-rs

A pure-Rust port of [libairspy](https://github.com/airspy/airspyone_host), the USB driver for
the Airspy R2 and Airspy Mini, over [nusb](https://github.com/kevinmehall/nusb): no C library,
no libusb. See the crate documentation (`src/lib.rs`) for the API.
