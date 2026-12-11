"""The six fixed ranges and their local, non-competitive challenges."""
from functools import lru_cache
import math
from typing import NamedTuple, Optional

import numpy as np
import pygame

from . import ui
from .config import ACCENT, BAD, EDGE, GOOD, H, INK, INK_DIM, PANEL, PANEL_HI, STYLES, W
from .terrain import gen_heights, make_background


class Course(NamedTuple):
    style: str
    sky: str
    weather: Optional[str]
    seed: int
    wind: int
    guide: int
    par: int


COURSES = (
    Course("Meadow", "day", None, 9, 0, 2, 6),
    Course("Rust Canyon", "dusk", None, 37, 6, 1, 8),
    Course("Frost Dunes", "night", "snow", 83, -6, 0, 10),
    Course("Glass Basin", "dusk", None, 28, 0, 2, 6),
    Course("Twin Summits", "night", None, 53, 6, 1, 9),
    Course("Tidal Steps", "day", None, 61, -6, 2, 6),
)
GUIDES = ("No guide", "Short arc", "Full arc")


class Attempt:
    """Count only settled shots. A shot with custom wind makes the whole run practice."""
    def __init__(self, course):
        self.course = course
        self.hits = set()
        self.custom = False
        self.shots = 0
        self.cleared = False

    def settle(self, battle):
        if self.cleared or battle.phase != "aim" or battle.turns == self.shots:
            return False
        self.shots = battle.turns
        self.custom |= battle.last_shot[3] != self.course.wind
        key, _, before = battle.last_fire
        if any(t.hp < hp for t, (hp, _) in zip(battle.tanks[1:], before[1:])):
            self.hits.add(key)
        self.cleared = not any(t.alive for t in battle.tanks[1:])
        return self.cleared

    def stars(self):
        if self.custom or not self.cleared:
            return 0
        if self.shots > self.course.par:
            return 1
        return 3 if len(self.hits) >= 3 else 2


@lru_cache(maxsize=len(COURSES))
def preview(course):
    """Use the course seed at full width so each silhouette matches the actual hills."""
    w, h = 304, 90
    heights = gen_heights(course.style, W, H, np.random.default_rng(course.seed))
    sky = make_background(course.style, np.random.default_rng(course.seed), w=810, h=240, tod=course.sky)
    surf = pygame.transform.smoothscale(sky, (w, h))
    pts = [(x, int(heights[x * W // w] * h / H)) for x in range(w)]
    pal = STYLES[course.style]
    pygame.draw.polygon(surf, pal["strata"][1], pts + [(w, h), (0, h)])
    pygame.draw.lines(surf, pal["crust"], False, pts, 2)
    return surf


def draw_stars(dst, x, y, count, radius=10):
    for i in range(3):
        points = []
        for j in range(10):
            a = math.pi * j / 5
            r = radius if j % 2 == 0 else radius * .48
            points.append((round(x + r * math.sin(a)), round(y - r * math.cos(a))))
        pygame.draw.polygon(dst, ACCENT if i < count else EDGE, points)
        x += radius * 2 + 5


class CourseMap:
    """An overlay. Closing it leaves the field, current aim and progress intact."""
    def __init__(self, focus):
        self.focus = focus
        self.tiles = [pygame.Rect(130 + i % 3 * 346, 215 + i // 3 * 207, 328, 190)
                      for i in range(len(COURSES))]
        self.back = ui.Button((990, 116, 160, 40), "Back  Esc", "back", size=16)
        self.dim = ui.dim_overlay((W, H), 184)

    def handle(self, e):
        if e.type == pygame.KEYDOWN:
            delta = {pygame.K_UP: -3, pygame.K_DOWN: 3, pygame.K_LEFT: -1, pygame.K_RIGHT: 1, pygame.K_TAB: 1}
            if e.key in delta:
                self.focus = (self.focus + delta[e.key]) % len(COURSES)
            elif e.key in (pygame.K_ESCAPE, pygame.K_l):
                return "back"
            elif e.key in (pygame.K_RETURN, pygame.K_KP_ENTER, pygame.K_SPACE):
                return self.focus
            elif e.key in (pygame.K_r, pygame.K_c):
                return "reset" if e.key == pygame.K_r else "course"
        elif e.type in (pygame.MOUSEMOTION, pygame.MOUSEBUTTONDOWN):
            click = e.type == pygame.MOUSEBUTTONDOWN and e.button == 1
            if click and self.back.hit(e.pos):
                return "back"
            for i, tile in enumerate(self.tiles):
                if tile.collidepoint(e.pos):
                    self.focus = i
                    if click:
                        return i
        return None

    def draw(self, dst, attempt, records, saved, mouse):
        dst.blit(self.dim, (0, 0))
        ui.panel(dst, pygame.Rect(100, 86, 1080, 630), PANEL, EDGE, 16)
        if attempt.cleared:
            heading = f"{attempt.course.style} cleared in {attempt.shots} shots"
            if attempt.custom:
                heading += "   ·   Free practice"
            elif not saved:
                ui.text(dst, "Could not save", (970, 136), 15, BAD, True, "midright")
            else:
                draw_stars(dst, 860, 135, attempt.stars(), 15)
        else:
            earned = sum(record["stars"] for record in records.values())
            heading = f"Target Range    ·    {earned} / 18 stars"
        ui.text(dst, heading, (134, 132), 32, INK, True, "midleft", max_width=686)
        self.back.draw(dst, mouse)
        ui.text(dst, "Clear all three targets for one star. Finish at par or better for two. Hit with three different weapons in par for three.",
                (134, 177), 16, INK_DIM, max_width=1010)
        for i, (course, r) in enumerate(zip(COURSES, self.tiles)):
            record = records.get(course.style, {})
            selected = self.focus == i
            ui.panel(dst, r, (51, 53, 72) if selected else PANEL_HI, ACCENT if selected else EDGE,
                     10, 3 if selected else 1)
            dst.blit(preview(course), (r.x+12, r.y+12))
            ui.text(dst, f"{i+1}   {course.style}", (r.x+15, r.y+111), 18, INK, True, max_width=214)
            draw_stars(dst, r.right-77, r.y+121, record.get("stars", 0), 11)
            wind = f"Wind {course.wind:+d}" if course.wind else "Calm"
            ui.text(dst, f"{GUIDES[course.guide]}   ·   {wind}   ·   Par {course.par}",
                    (r.x+15, r.y+138), 14, INK_DIM)
            label = f'Best   {record["shots"]} shots' if record else "Unplayed"
            ui.text(dst, label, (r.x+15, r.y+161), 14, GOOD if record else INK_DIM, True)
            if selected:
                ui.text(dst, "Play", (r.right-20, r.y+161), 15, ACCENT, True, "topright")
        ui.text(dst, "Arrows to choose   ·   Enter to start   ·   R to retry   ·   C for next course",
                (134, 640), 16, INK, True)
        ui.text(dst, "A shot with custom wind switches the run to free practice. Reset to earn stars again.",
                (134, 670), 15, INK_DIM)
