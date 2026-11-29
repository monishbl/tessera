#!/usr/bin/env python3
"""Makes voice commands' cues (host/desktop screen/voice.rs, tts.rs) from
sine partials: every sound is original.

  tools/make-voice-sounds.py [OUTDIR]     (default shell/assets/sounds/voice)

  listen-start.ogg   the mic is live: two soft notes rising a fifth (E5, B5)
  listen-stop.ogg    it stopped listening: the same two, falling, quieter
  thinking.wav       the answer is being worked out: a quiet, slowly breathing
                     pad (E4, B4, a faint E5) that loops seamlessly every 2 s,
                     24 kHz mono 16-bit (tts.rs plays it raw, looped, until the
                     first words)
  tour-done.ogg      a tour task done (host shell tour.rs): three notes up a
                     major triad (C6, E6, G6), soft and quick
  tour-finale.ogg    the tour's end: the triad, then the octave held a little

  tools/make-voice-sounds.py --tour [OUTDIR] makes only the two tour chimes.
The chimes' WAV sources are written to a temporary file and removed.
Pure Python (no numpy); ffmpeg encodes the Ogg Vorbis.
"""
import math, os, struct, subprocess, sys, wave

HERE = os.path.dirname(os.path.abspath(__file__))
ARGS = [a for a in sys.argv[1:] if a != "--tour"]
OUT = ARGS[0] if ARGS else os.path.join(HERE, "..", "shell", "assets", "sounds", "voice")


def hz(midi):
    return 440.0 * 2 ** ((midi - 69) / 12)


def note(buf, rate, start, f, amp, attack=0.008, tau=0.12):
    """A soft bell-ish note: the fundamental, a faint octave and twelfth that fade sooner."""
    n0 = int(start * rate)
    for i in range(n0, len(buf)):
        t = (i - n0) / rate
        env = (0.5 - 0.5 * math.cos(math.pi * min(1.0, t / attack))) * math.exp(-t / tau)
        if t > attack and env < 1e-5:
            break
        w = 2 * math.pi * f * t
        buf[i] += amp * env * (math.sin(w) + 0.18 * math.exp(-t / (tau * 0.4)) * math.sin(2 * w) + 0.06 * math.exp(-t / (tau * 0.25)) * math.sin(3 * w))


def normalize(buf, peak_db):
    p = max(abs(x) for x in buf) or 1.0
    g = 10 ** (peak_db / 20) / p
    return [x * g for x in buf]


def fade_tail(buf, rate, ms=20):
    n = int(rate * ms / 1000)
    for k in range(n):
        buf[-1 - k] *= k / n
    return buf


def write_wav(path, buf, rate):
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(struct.pack("<%dh" % len(buf), *(int(max(-1.0, min(1.0, x)) * 32767) for x in buf)))


def chime(name, notes, peak_db, length=0.42, rate=48000):
    buf = [0.0] * int(length * rate)
    for start, m, amp in notes:
        note(buf, rate, start, hz(m), amp)
    buf = fade_tail(normalize(buf, peak_db), rate)
    wav = os.path.join(OUT, name + ".tmp.wav")
    write_wav(wav, buf, rate)
    try:
        subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-i", wav, "-c:a", "libvorbis", "-q:a", "5", os.path.join(OUT, name + ".ogg")], check=True)
    finally:
        os.remove(wav)


def thinking(rate=24000, seconds=2.0, peak_db=-30.0):
    """A pad that breathes once per loop: every partial has a whole number of
    cycles in the loop, so its end meets its start without a click."""
    n = int(seconds * rate)
    parts = [(hz(64), 1.0), (hz(71), 0.55), (hz(76), 0.18)]
    # (each frequency rounded to whole cycles per loop)
    parts = [(round(f * seconds) / seconds, a) for f, a in parts]
    buf = []
    for i in range(n):
        t = i / rate
        breath = 0.55 - 0.45 * math.cos(2 * math.pi * t / seconds)
        s = sum(a * math.sin(2 * math.pi * f * t) for f, a in parts)
        # (a slow shimmer: the fifth drifts a little in and out, twice a loop)
        s += 0.12 * math.sin(2 * math.pi * parts[1][0] * t) * math.sin(2 * math.pi * 2 * t / seconds)
        buf.append(s * breath)
    write_wav(os.path.join(OUT, "thinking.wav"), normalize(buf, peak_db), rate)


def tour():
    os.makedirs(OUT, exist_ok=True)
    chime("tour-done", [(0.0, 84, 0.55), (0.06, 88, 0.5), (0.12, 91, 0.5)], -17.0, length=0.6)
    chime("tour-finale", [(0.0, 72, 0.5), (0.09, 76, 0.5), (0.18, 79, 0.5), (0.3, 84, 0.6), (0.3, 88, 0.25)], -15.0, length=1.2)


def main():
    os.makedirs(OUT, exist_ok=True)
    # E5 then B5 rising: "I'm listening"; falling and quieter: "got it"
    chime("listen-start", [(0.0, 76, 0.7), (0.075, 83, 0.6)], -16.0)
    chime("listen-stop", [(0.0, 83, 0.55), (0.075, 76, 0.6)], -18.0)
    thinking()
    tour()


if __name__ == "__main__":
    tour() if "--tour" in sys.argv else main()
