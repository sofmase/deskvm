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
    if "--online-bot" in args:      # headless online test player (tools/online_test.py)
        os.environ.setdefault("SDL_VIDEODRIVER", "dummy")
        os.environ.setdefault("SDL_AUDIODRIVER", "dummy")

        def opt(name, default):
            return args[args.index(name) + 1] if name in args else default
        from craterline.app import online_bot
        sys.exit(online_bot(opt("--online-bot", "join"), opt("--code", "AAAAAA"), opt("--out", "/tmp/bot.json"),
                            rounds=int(opt("--rounds", "3")), crews=int(opt("--crews", "2")),
                            quit_after=int(opt("--quit-after", "0")), timeout=float(opt("--timeout", "300")),
                            pid=opt("--id", None), timer=int(opt("--timer", "0")),
                            cut_after=int(opt("--cut-after", "0")), leave_after=int(opt("--leave-after", "0")),
                            idle="--idle" in args, shots=opt("--shots", None)))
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
