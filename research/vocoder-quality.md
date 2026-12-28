# How digital voice sounds

December 2026, for [#504](https://github.com/TrunkRecorder/trunk-recorder-pro/issues/504): dispatch consoles on a P25
Phase 1 system sounded "pixelated" beside field units, and less so with the Enhanced decoder.

What came of it, in `crates/trunk-core/src/mbe/`:

- The default decoder's fault was its arithmetic, not its method. **Standard** is the same method in full precision.
- Three places where our decoding followed the printed standard, or mbelib, and radios don't. All three now go by the radios.
- **Radio-like**, a decoder shaped after the one in the radios: P25 Phase 1's and ProVoice's default. Enhanced stays Phase 2's, DMR's and NXDN's.
- **Quieter pauses**, a setting: 12 dB by default, as radios do.
- A decoder for each codec, IMBE and AMBE+2, and for each system: listeners want different ones ([below](#what-listeners-pick)).

The rest is measured, and what can't be settled by measuring is a
setting ([How digital voice sounds](../docs/guides/recordings.md#how-digital-voice-sounds)).

## The fault

The recorder's default for IMBE was a port of Pavel Yazev's 2009 fixed-point decoder (Trunk Recorder's `softVocoder: false`), sample for
sample. Its noise comes out of a 16-bit transform that halves its values eight times, so what's left is a multiple of 8. Under
about −70 dBFS that is a few samples of ±8 among zeros: clicks where a soft hiss was sent. A console sends just such a hiss
between words; a field radio's background is usually louder, and survives.

Pauses in the 24 longest of 85 real calls (100 s of pauses, received without errors), each decoder given the same bits, as a recording of them is
written: speech brought to −12 dBFS, then 16 bits.

| | Zeros | Peakiness (noise: 3) | Under the speech |
|---|---|---|---|
| Fixed-point | 83 % | 12.1 | 49 dB |
| Standard | 8 % | 3.2 | 53 dB |
| Radio-like | 10 % | 3.5 | 53 dB |
| Enhanced | 11 % | 3.5 | 54 dB |
| mbelib | 4 % | 6.9 | 45 dB |

The report had 85.2 % zeros. Peakiness is the kurtosis of the samples, each frame at its own level. The Fixed-point here is Trunk Recorder's own
build, which ours matched. With **Even out loudness** off, a quiet talker's pauses end up near one step of 16 bits, and about half the samples are 0 again: at
−90 dBFS, under anything a listener would hear, and `quietDb` 0 brings them back.

On speech, Standard is Fixed-point to within 0.1 dB from −60 dBFS up, and scores the same (below).

## Where radios part from the standard

The radios' decoder is DVSI's. mbelib-neo's authors measured one (an AMBE-3000) and wrote down where it differs from the
printed standard ([dvsi-parity.md](https://github.com/arancormonk/mbelib-neo)); [mbevoc](https://github.com/nnamon/mbevoc) runs
the MD-380 radio's own firmware. We took nothing on their word that could be checked off the air.

**How a rule is checked off the air.** Speech changes little in 20 ms. Decode with the wrong rule and each frame carries an
error the one before didn't, so the spectrum changes more from frame to frame. The bits of real radios, decoded both ways,
say which rule their encoder used. This needs a control: a set whose rule is known, to see that the measure isn't biased.

| Rule | Radios | Before | Off the air |
|---|---|---|---|
| AMBE+2: which bits of the low spectrum are at 40–43 | `b4`'s last three, then `b3`'s last | `b3`'s last first, as the standard prints it and mbelib reads it | Change from frame to frame, radios' order less printed: NXDN −0.060 ± 0.012 and −0.049 ± 0.011 dB, Phase 2 −0.039 ± 0.008; the control, whose order is the radios', −0.073 ± 0.003. DMR's captures didn't settle it, but the MD-380, whose firmware reads it this way, is a DMR radio |
| IMBE: what the prediction is from, below the first harmonic | The first harmonic's level | 1, as printed (equations 56 and 78) | The statistic should be −1.2 if the rule is right. Radios': −0.99 ± 0.09, −0.78, −0.65, −0.78 on four systems; printed: −2.99, −2.78, −2.65, −2.78. Two more systems didn't settle it |
| AMBE+2: silence frames | Not used to predict the voice after them | Used | Taken from mbevoc and BABA-1 §4.3 and §4.4 |

One table entry was wrong too, `BA`'s 0.068 for 0.058 at 23 harmonics; mbelib-neo found it on DVSI's encoder and decoder both.

Not changed, for want of evidence:

- AMBE+2's block lengths at 20 harmonics (mbelib-neo has 4, 5, 5, 6): not borne out off the air.
- AMBE+2's voicing rows 18 to 31, 3 to 6 % of frames: +0.014 ± 0.016 where a known-wrong reading gives +0.078 ± 0.013. Open.

## Scores

Speech from [LibriSpeech](https://www.openslr.org/12) (9 speakers, 45 clips), encoded with blip25-mbe, decoded, against the original.
STOI is intelligibility, higher better. LSD is the spectrum's distance, dB, lower better.

**AMBE+2** (P25 Phase 2, DMR, NXDN). **Don't rely on these.** blip25's half-rate encoder isn't like a radio's, which we saw only once its clips were heard to
hum: it calls noise voiced, and goes from all voiced to all unvoiced, or back, in 12 to 23 % of frames, where real Phase 2 and NXDN do in 0.2 to 0.4 %.
1 % of its clean frames mix the two, and 31 to 43 % of the radios'. The case for the bit order is the table above, from real radios, not this one. How
the decoders compare here waits on the listening test.

| | STOI | LSD |
|---|---|---|
| Enhanced, 0.8.6 | 0.856 | 5.52 |
| Enhanced | 0.874 | 5.22 |
| Standard | 0.874 | 5.35 |
| Radio-like | 0.874 | 4.91 |
| mbelib | 0.842 | 5.70 |

**IMBE** (P25 Phase 1, ProVoice). blip25's encoder follows the printed prediction rule, which radios don't. So the fair column is the one
where our decoder is built with the printed rule as well; the other shows what a mismatch costs, which is what every real radio's
voice paid before.

| | STOI | LSD | STOI, rules mismatched |
|---|---|---|---|
| Fixed-point, 0.8.6 | 0.846 | 5.91 | |
| Standard | 0.844 | 5.90 | 0.837 |
| Enhanced (0.8.6 the same) | 0.860 | 5.78 | 0.853 |
| Radio-like | 0.858 | 5.31 | 0.850 |

**DNSMOS** (Microsoft's no-reference score), on 40 real calls, against 0.8.6's Fixed-point: Standard −0.013 ± 0.022, Radio-like +0.044 ± 0.026, Enhanced
+0.063 ± 0.021. All are within 0.1, which is its own noise. It doesn't hear a pause.

**Flutter**, how much stronger loudness moves at 50 Hz than beside it, 2 to 3 kHz, dB, on the calls of the first table: Fixed-point −0.6, Standard −0.3, Enhanced 1.1,
Radio-like 1.8, mbelib 1.8. It is the one thing Radio-like measures worse in; one of two listeners picked it all the same.

**Damaged frames** (over 6 bit errors), 99th percentile of their peak: Fixed-point −5.0 dBFS, Standard −11.5. The standard's adaptive smoothing, which
Fixed-point left out, is on for IMBE with all but mbelib.

**CPU**, 58,806 frames (20 minutes of voice): Standard 0.39 s, Radio-like 0.92, Fixed-point 0.92, Enhanced 1.05, mbelib 5.62.

**Tones** (paging tones, DTMF) are found in what the decoder plays, as IMBE has no frames for them. On 313 real transmissions, Standard, Radio-like and Enhanced
gave the same 13 tones in the same 11, one of them a two-tone page heard by two receivers, to 0.02 s and 0.1 Hz where it lasted. An encoder's test tones can't say:
blip25's full-rate encoder makes a wobble of a steady tone. So tones were also given to each decoder past the bits: two-tone pages on
IMBE's own pitch steps, ±1.5 dB from frame to frame, the other bands noise 30 dB down. Radio-like and Enhanced left 36 of 36 whole, Standard 27, and each all the digits.
Standard shakes the phase of a voice's upper harmonics when the rest is noise, as the standard prints, which splits a high tone.
With the noise 25 dB down Enhanced left all of them, and the other two none.

### Mistakes made in the scoring, for whoever does this next

- A noise floor added to both spectra *before* their levels are matched favours the quieter decoder, by up to 0.4 dB of LSD. Match the
  level first.
- Aligning each clip by its envelope lands a few samples apart from one decoder to the next: worth 0.003 of STOI, more than most
  differences here. A decoder's delay is fixed: find one for all its clips.
- Samples looked at before they're rounded to 16 bits flatter a decoder that plays quietly. Look at what is written.
- Look at what an encoder made before scoring decoders on it: how much is voiced, and how often that and the pitch jump, against frames off the
  air. blip25's full-rate encoder is near (24 % of frames fully voiced; 27 % on six real calls). Its half-rate one isn't (above).
- Frames of radio noise count as pauses in a decoder that rejects them and as speech in one that doesn't. Take only frames without errors.

## Tried and left out

- **Noise reduction on digital calls**, as analog calls can have: the spectrum moved further from the original (LSD worse). The background is made
  by the decoder from a few numbers, so it is better turned down there, which is what Quieter pauses does.
- **An adaptive gate** (the report's idea): the same end, but it has to guess from the audio what a frame's own numbers say. IMBE's mean level
  says how much of a pause it is, and AMBE+2 has frames for silence.
- **Harmonics that all start in phase**, in Standard: peakier speech (crest factor 2.78; Fixed-point 2.56). They start at random, as
  Fixed-point's did: 2.67.
- **Neural decoders.** They exist for Codec 2 and Opus ([Opus with LPCNet](https://arxiv.org/pdf/1905.04628), [CQNV](https://arxiv.org/pdf/2307.13295),
  [LSPnet](https://www.isca-archive.org/interspeech_2025/zhang25l_interspeech.pdf)). We found none for IMBE or AMBE+2. Such a model could also
  make up a word that wasn't said, which a recording of a dispatcher can't have. Not tried.

## What listeners pick

A blind test, real calls with the decoders' names hidden: [trunkrecorder.pro/listen/voice-decoders](https://trunkrecorder.pro/listen/voice-decoders/).
Two people's picks by 27 December 2026, from [#504](https://github.com/TrunkRecorder/trunk-recorder-pro/issues/504):

| | Standard | Radio-like | Enhanced | Fixed-point, or Enhanced as it was |
|---|---|---|---|---|
| P25 Phase 1, first listener (5 clips) | 0 | 0 | 5 | 0 |
| P25 Phase 1, second (6) | 1 | 5 | 0 | 0 |
| Phase 2 and NXDN, first (7) | 0 | 0 | 7 | 0 |
| Phase 2 and NXDN, second (8) | 1 | 1 | 6 | 0 |

- **AMBE+2 stays on Enhanced**, which always played it: 13 picks of 15.
- **IMBE has no agreement**: 5 picks each for Radio-like and Enhanced, 1 for Standard. Radio-like is the default, a choice between equals: it is shaped after
  what radios play. The first listener, who reported the fault, picked Enhanced each time, and can set it. Nobody picked Fixed-point, which one listener had in an
  earlier test on WMATA (October 2026, over the Enhanced of then).
- So the two are set apart, and for each system.

## How others do it

| | |
|---|---|
| [mbelib-neo](https://github.com/arancormonk/mbelib-neo) | mbelib brought to DVSI's behaviour, by measurement. The most thorough account there is |
| [mbevoc](https://github.com/nnamon/mbevoc) | Runs the MD-380's firmware |
| [JMBE](https://github.com/DSheirer/jmbe) (SDRTrunk) | The standard's synthesis, in Java |
| [MimoSDR](https://github.com/MimoCAD/sdr-decode) | Moved to the standard's own synthesis after a blind listening test |
| [blip25-mbe](https://docs.rs/crate/blip25-mbe/0.1.0/source/src/codecs/ambe_plus.rs) | The standard as printed, with an encoder |
| DVSI's patents | [US 5,701,390](https://image-ppubs.uspto.gov/dirsearch-public/print/downloadPdf/5701390) (regenerated phases) and US 8,200,497 (two models a frame) are what Radio-like follows |

## Measuring it again

`tools/vocoder-shootout` decodes one set of frames with every decoder, prints zeros, peakiness, pause level and flutter, and makes a blind
listening page ([its README](../tools/vocoder-shootout/README.md)):

```
./shootout.py run <calls> --decoders trunk-pro,trunk-pro-radio,trunk-pro-enhanced,tr-fixed
```

`tr-fixed` is the old default. The rules above are held by tests in `mbe/mod.rs`: `a_pause_is_noise_not_a_few_samples_among_zeros`,
`a_page_is_still_one_once_played`, `ambe_spectrum_bits_are_read_in_the_radios_order`, `a_frame_isnt_predicted_from_the_last_ones_level`,
`silence_frames_dont_predict_the_voice_after_them`, `steady_speech_doesnt_flutter`.

## Open

- IMBE's default rests on two listeners ([What listeners pick](#what-listeners-pick)): more picks, consoles above all. And AMBE+2's on DMR: there was no recording of it long enough for the test.
- Scores for AMBE+2, with an encoder that's like a radio's.
- DMR's bit order, off the air: a long capture of strong DMR voice would settle it. Until then it goes by
  the MD-380's firmware.
- AMBE+2's voicing rows 18 to 31.
- Which damaged IMBE frames to refuse. Noise decodes to frames of 13 to 18 errors, and `SOFT_REPEAT`, set for weak voice, lets about a quarter of those through:
  in a replay of 287 transmissions, 152 frames in 53 of them, nearly all at a start or an end, some as loud as speech. It was so before, and is as it was.
  E0 ≥ 3 with ET ≥ 16, for E0 ≥ 4, looks better: on two clear channels of one simulcast system with noise added (`tool snr --repeat`, 6 to 12 dB), 5 % fewer
  wrong frames are played, one or four more right ones refused, and the sound is nearer the clean run's by up to 0.24 dB. That is one capture: it needs others, and weak
  C4FM above all.
- DVSI's own test vectors haven't been run through our decoder.
