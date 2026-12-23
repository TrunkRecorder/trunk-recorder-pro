# Choosing a noise reduction value

**Analog noise reduction** (or a channel's **Denoise**) takes steady hiss out of analog calls' `.m4a`
files. This page is about how many dB to set, and what too many sounds like. What it does, and to which
files, is in [Noise reduction](recordings.md#noise-reduction).

The number is a limit on how far noise can be turned down, not a general strength. Strong, clear
speech is barely affected even at 30. Weak, noisy calls suffer first, so judge the setting on your
worst calls, not your best.

| Setting | What to expect |
|---|---|
| 3–6 dB | Subtle: hiss is softer but clearly there |
| 12 dB | A good start |
| 18 dB | Quieter pauses, and side effects may start to show on weak calls |
| 24–30 dB | Near-silent pauses, with side effects most likely |

## What too much sounds like

Voices start to sound processed: watery or hollow, with unnaturally dead gaps between words. As the
value goes up, listen for:

- **Pumping.** The hiss drops away in pauses but is still there under speech, so the background seems
  to switch on and off with each word.
- **Watery or chirpy leftovers.** Small bits of noise survive on their own and sound like bubbling or
  faint whistling. This is the classic sign of too much.
- **Dull or clipped speech.** Soft sounds such as "s", "f" and "th", and the ends of words, look a lot
  like hiss, so they fade first.
- **Lost faint speech.** A weak or distant radio can sink into the background along with the noise.
- **Quieter steady tones**, where the recorder doesn't recognise them as tones to protect.

## Finding yours

Make a few versions of one noisy call from its `.wav`, with
[`tool denoise`](../command-line.md#tool-denoise), and compare them:

```bash
for db in 6 12 18 24 30; do trunk-pro tool denoise call.wav call-$db.wav --db $db; done
```

Raise it until speech starts to sound odd, then come back down a few dB. The original `.wav` is never
changed, so with **Keep .wav** on you can always go back to it.
