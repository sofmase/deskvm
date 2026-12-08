#!/usr/bin/env python3
"""Craterline: turn-based artillery on destructible ground."""
import os
import sys

os.environ.setdefault("PYGAME_HIDE_SUPPORT_PROMPT", "1")
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))


def main():
    args = sys.argv[1:]
    if "--selftest" in args:
        out = "/tmp"
        if "--out" in args:
            out = args[args.index("--out") + 1]
        from craterline.app import selftest
        sys.exit(selftest(out))
    if "--make-icon" in args:
        os.environ.setdefault("SDL_VIDEODRIVER", "dummy")
        import pygame
        from craterline.app import make_icon
        pygame.init()
        pygame.display.set_mode((1, 1))
        path = args[args.index("--make-icon") + 1]
        size = int(args[args.index("--size") + 1]) if "--size" in args else 256
        pygame.image.save(make_icon(size), path)
        return
    from craterline.app import App
    if "--bench" in args:
        secs = float(args[args.index("--bench") + 1])
        app = App()
        from craterline.config import PLAYER_COLORS
        app.start_match([(PLAYER_COLORS[i][1], PLAYER_COLORS[i][0], k) for i, k in enumerate((2, 3, 1, 2))], 2, "Random")
        app.run(max_seconds=secs)
        return
    App().run()


if __name__ == "__main__":
    main()
