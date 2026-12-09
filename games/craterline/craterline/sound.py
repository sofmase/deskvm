"""Synthesised sound effects (numpy) with a mute toggle."""
import numpy as np
import pygame

SR = 22050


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


def _build(rng):
    s = {}
    t = _t(0.35)
    f = 95 * np.exp(-t * 6) + 35
    s["fire"] = (np.sin(2 * np.pi * np.cumsum(f) / SR) * _env(t, 0.003, 11) * 0.9
                 + _lowpass(rng.standard_normal(t.size), 6) * _env(t, 0.001, 30) * 0.5)
    for name, dur, k, dec, rum in (("boom_s", 0.7, 10, 7, 0.5), ("boom_l", 1.5, 18, 3.2, 0.8)):
        t = _t(dur)
        noise = _lowpass(rng.standard_normal(t.size), k) * 2.2
        rumble = np.sin(2 * np.pi * np.cumsum(55 * np.exp(-t * 2) + 28) / SR)
        s[name] = (noise + rumble * rum) * _env(t, 0.004, dec)
    t = _t(0.45)
    f = 1500 * np.exp(-t * 5) + 300
    ph = 2 * np.pi * np.cumsum(f) / SR
    s["beam"] = (np.sin(ph) * 0.6 + np.sign(np.sin(ph * 0.5)) * 0.15) * _env(t, 0.005, 5) * (0.8 + 0.2 * np.sin(t * 90))
    t = _t(0.09)
    s["bounce"] = np.sin(2 * np.pi * 260 * t) * _env(t, 0.002, 40)
    t = _t(0.5)
    s["dirt"] = _lowpass(rng.standard_normal(t.size), 25) * 2.5 * _env(t, 0.03, 6)
    t = _t(0.04)
    s["click"] = np.sin(2 * np.pi * 1100 * t) * _env(t, 0.001, 90) * 0.5
    t = _t(0.18)
    s["buy"] = np.sin(2 * np.pi * np.where(t < 0.08, 660, 990) * t) * _env(t, 0.002, 12) * 0.5
    t = _t(0.18)
    s["thud"] = np.sin(2 * np.pi * 70 * t) * _env(t, 0.002, 22)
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
    return s


class Sound:
    def __init__(self, volume=0.8):
        self.ok = False
        self.attempted = False
        self.muted = False
        self.volume = volume
        self.sounds = {}

    def _initialize(self):
        if self.attempted:
            return
        self.attempted = True
        try:
            if not pygame.mixer.get_init():
                pygame.mixer.init(SR, -16, 2, 512)
            freq, _fmt, ch = pygame.mixer.get_init()
            pygame.mixer.set_num_channels(16)
            rng = np.random.default_rng(7)
            for name, wave in _build(rng).items():
                if freq != SR:
                    idx = (np.arange(int(wave.size * freq / SR)) * SR / freq).astype(int)
                    wave = wave[np.clip(idx, 0, wave.size - 1)]
                pcm = (np.clip(wave, -1, 1) * 22000).astype(np.int16)
                if ch > 1:
                    pcm = np.repeat(pcm[:, None], ch, axis=1)
                self.sounds[name] = pygame.sndarray.make_sound(pcm)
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
        snd = self.sounds.get(name)
        if snd:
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
