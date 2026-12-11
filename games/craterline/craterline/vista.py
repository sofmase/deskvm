"""Title art. Paint the landscape once on a 4 px grid, animate just the flag and sky."""
from functools import lru_cache
import math
import random

import pygame

from . import ui
from .config import W, H, ACCENT, INK, INK_DIM, PANEL

NIGHT = (13, 17, 34)


@lru_cache(maxsize=1)
def logo():
    # Chunky cut corners, with a warm bevel that follows the strata in the field.
    letters = {
        "C": (15, 24, 24, 24, 24, 24, 15), "R": (30, 27, 27, 30, 28, 30, 27),
        "A": (14, 27, 27, 31, 27, 27, 27), "T": (63, 63, 12, 12, 12, 12, 12),
        "E": (31, 24, 24, 30, 24, 24, 31), "L": (24, 24, 24, 24, 24, 24, 31),
        "I": (3,) * 7, "N": (51, 59, 59, 63, 55, 55, 51),
    }
    word = pygame.Surface((460, 68), pygame.SRCALPHA)
    x = 0
    for ch in "CRATERLINE":
        rows = letters[ch]
        width = max(rows).bit_length()
        for j, row in enumerate(rows):
            for i in range(width):
                bit = 1 << (width - i - 1)
                if not row & bit:
                    continue
                pos = (x + 8*i, j*8, 8, 8)
                word.fill((127, 53, 39), (pos[0], pos[1] + 7, 8, 8))
                word.fill(ui.lerp_col((255, 240, 193), (255, 146, 64), j / 6), pos)
                if not j or not rows[j-1] & bit:
                    word.fill((255, 250, 207), (*pos[:2], 8, 2))
        x += 8 * width + 6
    return word


@lru_cache(maxsize=1)
def landscape():
    s = pygame.Surface((320, 200))
    rng = random.Random(34)
    sky = [(0, (17, 23, 59)), (44, (74, 55, 105)), (80, (205, 88, 98)),
           (105, (255, 152, 91)), (135, (255, 204, 125)), (200, NIGHT)]
    for (y0, a), (y1, b) in zip(sky, sky[1:]):
        for y in range(y0, y1):
            s.fill(ui.lerp_col(a, b, (y-y0) / (y1-y0)), (0, y, 320, 1))
    for _ in range(115):
        x, y = rng.randrange(104, 320), rng.randrange(70)
        s.set_at((x, y), ui.lerp_col(s.get_at((x, y)), INK, rng.uniform(.15, .8)))
    for radius, amount in ((47, .06), (42, .11), (38, .21), (35, 1)):
        for dy in range(-radius, radius + 1):
            span = int(math.sqrt(radius**2 - dy**2))
            y = 83 + dy
            if radius == 35 and dy > 7 and dy % 5 == 0:
                continue
            color = ui.lerp_col((255, 247, 182), (255, 176, 81), (dy + 15) / 54)
            s.fill(ui.lerp_col(s.get_at((232, y)), color, amount), (232-span, y, span*2+1, 1))
    for x, y, width in ((154, 70, 39), (262, 61, 28), (189, 87, 31), (239, 96, 47)):
        for i in range(7):
            s.fill((245, 138, 100), (x+rng.randrange(width), y+rng.randrange(4), rng.randrange(7, width), 1))

    def ridge(color, points):
        pygame.draw.polygon(s, color, points + [(319, 200), (0, 200)])

    ridge((170, 82, 91), [(0, 102), (155, 104), (166, 99), (183, 105), (189, 102),
                           (195, 109), (209, 109), (224, 101), (234, 108), (255, 103), (279, 109), (319, 75)])
    ridge((107, 61, 89), [(0, 88), (155, 115), (177, 119), (193, 127), (218, 113),
                          (229, 115), (243, 109), (265, 114), (286, 101), (294, 79), (303, 76), (306, 60), (319, 59)])
    ridge((61, 43, 75), [(0, 70), (144, 74), (148, 89), (156, 92), (159, 109), (163, 114),
                         (171, 116), (180, 132), (200, 141), (219, 126), (260, 139), (319, 100)])
    ridge((33, 30, 55), [(0, 83), (158, 134), (176, 143), (188, 155), (219, 163), (319, 127)])
    lip = [(0, 110), (133, 146), (156, 153), (195, 179), (208, 165), (216, 148),
           (224, 143), (228, 133), (237, 132), (241, 129), (251, 129), (256, 127), (290, 127),
           (297, 125), (307, 121), (319, 121)]
    ridge(NIGHT, lip)
    pygame.draw.lines(s, (207, 96, 71), False, lip)
    for _ in range(115):
        x, y = rng.randrange(230, 320), rng.randrange(131, 166)
        if s.get_at((x, y))[:3] == NIGHT:
            s.fill((34, 29, 49), (x, y, rng.randrange(1, 7), 1))
    # The same rounded tracks, sloped hull and crew colours as the little field sprites.
    pygame.draw.rect(s, NIGHT, (252, 119, 41, 9), border_radius=4)
    for x in range(257, 292, 6):
        pygame.draw.circle(s, (88, 56, 72), (x, 123), 2)
        s.set_at((x, 123), NIGHT)
    pygame.draw.polygon(s, NIGHT, [(249, 120), (255, 111), (286, 111), (294, 120)])
    pygame.draw.polygon(s, (191, 64, 48), [(250, 118), (255, 111), (285, 111), (289, 116)])
    s.fill((255, 156, 72), (255, 111, 30, 1))
    s.fill((255, 219, 133), (257, 114, 5, 2))
    pygame.draw.line(s, NIGHT, (270, 109), (239, 88), 5)
    pygame.draw.line(s, (242, 135, 78), (270, 107), (239, 86))
    pygame.draw.line(s, NIGHT, (242, 90), (237, 87), 7)
    pygame.draw.circle(s, NIGHT, (270, 110), 10)
    pygame.draw.circle(s, (169, 55, 51), (270, 109), 8)
    pygame.draw.circle(s, (246, 117, 59), (268, 107), 5)
    s.fill(NIGHT, (284, 92, 1, 22))
    return pygame.transform.scale(s, (W, H))


@lru_cache(maxsize=1)
def shade():
    cover = pygame.Surface((760, H), pygame.SRCALPHA)
    for x in range(760):
        t = min(1., (760 - x) / 285)
        cover.fill((*NIGHT, int(241 * t*t*(3-2*t))), (x, 0, 1, H))
    return cover


def draw_sky(dst, t):
    dst.blit(landscape(), (0, 0))
    for i in range(18):
        y = 92 + int(1.8 * math.sin(t*5 - i*.32))
        dst.fill((246, 93, 60) if i < 10 else (208, 61, 47), (1140+i*4, y*4, 4, 36-abs(i-8)*3))
    for i in range(33):
        u = (i + (t * 2) % 1) / 34
        x, y = 939 - 520*u, 338 - 900*u + 1020*u*u
        pygame.draw.circle(dst, (142, 56, 55) if y > 225 and x > 770 else (255, 242, 182), (int(x), int(y)), 4 if i % 3 == 0 else 2)
    for x, y in ((657, 120), (1165, 162), (784, 58)):
        r = int(5 + 3 * math.sin(t*3 + y))
        dst.fill(INK, (x-r, y-1, r*2, 2))
        dst.fill(INK, (x-1, y-r, 2, r*2))


def draw_menu(dst, buttons, focus, details, muted):
    dst.blit(shade(), (0, 0))
    dst.blit(logo(), (70, 79))
    ui.text(dst, "Turn-based artillery on shifting ground", (72, 167), 19, (244, 199, 151))
    for i, button in enumerate(buttons[:4]):
        r = button.rect
        selected = i == focus
        color = ACCENT if selected else (39, 44, 66)
        ink = NIGHT if selected else INK
        pygame.draw.rect(dst, color, r, border_radius=8)
        if selected:
            pygame.draw.rect(dst, (255, 218, 144), r, 2, border_radius=8)
        ui.text(dst, button.label, (r.left+24, r.y+12), 23, ink, True)
        ui.text(dst, details[i], (r.left+24, r.y+45), 15, PANEL if selected else (188, 194, 218),
                max_width=r.w-68)
        ui.arrow(dst, (r.right-25, r.centery), ink if selected else INK_DIM, 1)
    for i, button in enumerate(buttons[4:], 4):
        button.focus = focus == i
        button.draw(dst)
    ui.text(dst, "M  " + ("Unmute" if muted else "Mute") + "      F11  Fullscreen", (72, 725), 15, INK_DIM)
