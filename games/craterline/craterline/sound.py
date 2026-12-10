"""Recorded combat effects and synthesized cues with a mute toggle."""
from pathlib import Path

import numpy as np
import pygame

SR = 22050
SFX_DIR = Path(__file__).with_name("sfx")
RECORDINGS = {
    "fire": ("cannon", "cannon-alt"),
    "boom_s": ("impact",),
    "boom_l": ("explosion",),
    "beam": ("beam",),
    "dirt": ("debris",),
}


def _t(sec):
    return np.arange(int(SR * sec)) / SR


def _lowpass(x, k):
    if k <= 1:
        return x
    ker = np.ones(k) / k
    return np.convolve(x, ker, mode="same")


def _env(t, attack, decay):
    a = np.clip(t / max(attack, 1e-4), 0, 1)
    return a * np.exp(-t * decay)


def _sweep(frequency):
    return np.sin(2 * np.pi * np.cumsum(frequency) / SR)


def _band_noise(noise, fast, slow):
    return _lowpass(noise, fast) - _lowpass(noise, slow)


def _build(rng):
    s = {}
    # Give the firing crack and the weight of the impact distinct, audible midrange.
    t = _t(0.35)
    pressure = _sweep(170 + 240 * np.exp(-t * 11))
    crack = _sweep(480 + 1700 * np.exp(-t * 34))
    noise = _band_noise(rng.standard_normal(t.size), 4, 32)
    s["fire"] = (0.52 * pressure * _env(t, 0.003, 10)
                 + (0.56 * crack + 0.42 * noise) * _env(t, 0.001, 19))
    for name, dur, k, dec, f in (("boom_s", 0.68, 8, 6.5, 285), ("boom_l", 1.38, 12, 3.5, 195)):
        t = _t(dur)
        noise = rng.standard_normal(t.size)
        debris = _band_noise(noise, k, 64)
        transient = _band_noise(noise, 3, 15)
        rumble = _sweep(f + 100 * np.exp(-t * 8))
        overtone = _sweep(f * 2 + 190 * np.exp(-t * 8))
        boom = ((0.43 * rumble + 0.16 * overtone + 1.45 * debris) * _env(t, 0.006, dec)
                + 0.52 * transient * _env(t, 0.001, 16))
        s[name] = boom / max(1.0, np.max(np.abs(boom)))
    t = _t(0.45)
    f = 1500 * np.exp(-t * 5) + 300
    ph = 2 * np.pi * np.cumsum(f) / SR
    s["beam"] = (np.sin(ph) * 0.6 + np.sign(np.sin(ph * 0.5)) * 0.15) * _env(t, 0.005, 5) * (0.8 + 0.2 * np.sin(t * 90))
    t = _t(0.14)
    s["bounce"] = _sweep(430 + 280 * np.exp(-t * 27)) * _env(t, 0.002, 25) * 0.68
    t = _t(0.5)
    s["dirt"] = _lowpass(rng.standard_normal(t.size), 25) * 2.5 * _env(t, 0.03, 6)
    t = _t(0.04)
    s["click"] = np.sin(2 * np.pi * 1100 * t) * _env(t, 0.001, 90) * 0.5
    t = _t(0.18)
    s["buy"] = np.sin(2 * np.pi * np.where(t < 0.08, 660, 990) * t) * _env(t, 0.002, 12) * 0.5
    t = _t(0.18)
    s["thud"] = (_sweep(220 + 140 * np.exp(-t * 22))
                 + 0.35 * _band_noise(rng.standard_normal(t.size), 7, 32)) * _env(t, 0.002, 20) * 0.62
    t = _t(0.6)
    s["chute"] = _lowpass(rng.standard_normal(t.size), 8) * np.sin(np.pi * t / 0.6) * 0.6
    t = _t(0.25)
    s["drill"] = (np.sign(np.sin(2 * np.pi * 120 * t)) * 0.25 + _lowpass(rng.standard_normal(t.size), 3) * 0.3) * _env(t, 0.01, 4)
    notes = []
    for i, hz in enumerate((392, 494, 587, 784)):
        tt = _t(0.16 if i < 3 else 0.45)
        notes.append(np.sin(2 * np.pi * hz * tt) * _env(tt, 0.003, 6 if i < 3 else 3) * 0.45)
    s["round"] = np.concatenate(notes)
    t = _t(0.2)
    s["shield"] = np.sin(2 * np.pi * (300 + 900 * t) * t) * _env(t, 0.01, 8) * 0.5
    t = _t(2.3)
    thrum = _sweep(56 + 95 * np.exp(-t * 4))
    texture = _band_noise(rng.standard_normal(t.size), 20, 130)
    s["rumble"] = (0.41 * thrum + 0.55 * texture) * _env(t, 0.19, 1.45)
    return s


class Sound:
    def __init__(self, volume=0.8):
        self.ok = False
        self.attempted = False
        self.muted = False
        self.volume = volume
        self.sounds = {}
        self.next_variant = {}

    def _initialize(self):
        if self.attempted:
            return
        self.attempted = True
        try:
            if not pygame.mixer.get_init():
                pygame.mixer.init(48000, -16, 2, 1024)
            freq, _fmt, ch = pygame.mixer.get_init()
            pygame.mixer.set_num_channels(16)
            rng = np.random.default_rng(7)
            for name, wave in _build(rng).items():
                samples = []
                for clip in RECORDINGS.get(name, ()):
                    try:
                        samples.append(pygame.mixer.Sound(str(SFX_DIR / f"{clip}.wav")))
                    except (OSError, pygame.error) as exc:
                        print(f"craterline: cannot load {clip}: {exc}")
                if samples:
                    self.sounds[name] = tuple(samples)
                    continue
                if freq != SR:
                    idx = np.arange(int(wave.size * freq / SR)) * SR / freq
                    wave = np.interp(idx, np.arange(wave.size), wave)
                pcm = (np.clip(wave, -1, 1) * 22000).astype(np.int16)
                if ch > 1:
                    pcm = np.repeat(pcm[:, None], ch, axis=1)
                self.sounds[name] = (pygame.sndarray.make_sound(pcm),)
            self.ok = True
        except (pygame.error, ValueError) as exc:
            self.sounds.clear()
            print("craterline: sound disabled:", exc)

    def play(self, name, vol=1.0):
        if self.muted or self.volume <= 0:
            return
        self._initialize()
        if not self.ok:
            return
        samples = self.sounds.get(name)
        if samples:
            i = self.next_variant.get(name, 0)
            snd = samples[i]
            self.next_variant[name] = (i + 1) % len(samples)
            snd.set_volume(max(0.0, min(1.0, vol * self.volume)))
            snd.play()

    def set_volume(self, volume):
        self.volume = volume
        if not volume and self.ok:
            pygame.mixer.stop()

    def toggle(self):
        self.muted = not self.muted
        if self.muted and self.ok:
            pygame.mixer.stop()
        elif not self.muted and not self.ok:
            self.attempted = False
        return self.muted
