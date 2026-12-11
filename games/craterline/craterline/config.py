"""Constants, palettes and the arsenal for Craterline."""

W, H = 1280, 800
HUD_H = 66
FPS = 60
TITLE = "Craterline"

GRAVITY = 320.0          # px / s^2
WIND_ACCEL = 7.0         # px / s^2 per wind unit
POWER_TO_SPEED = 6.6     # launch speed = power * this
MAX_WIND = 10
TANK_MAX_HP = 100
FALL_SAFE = 14           # px a tank can drop for free
FALL_DMG = 0.4           # hp per px beyond FALL_SAFE
TURN_CAP = 99            # turns before a round is called a draw

START_MONEY = 1200
MONEY_PER_HP = 4
KILL_BONUS = 600
SURVIVOR_BONUS = 500
ROUND_STIPEND = 300

# UI palette
INK = (236, 233, 224)
INK_DIM = (160, 164, 178)
PANEL = (22, 25, 38)
PANEL_HI = (36, 41, 60)
EDGE = (86, 96, 128)
ACCENT = (255, 170, 60)
ACCENT_DK = (190, 108, 28)
GOOD = (120, 214, 120)
BAD = (236, 90, 80)

PLAYER_COLORS = [
    ((232, 86, 64), "Vermilion"),
    ((74, 150, 240), "Cobalt"),
    ((118, 200, 92), "Moss"),
    ((244, 196, 60), "Saffron"),
    ((182, 110, 232), "Orchid"),
    ((60, 206, 196), "Lagoon"),
]

KINDS = ["Human", "CPU Easy", "CPU Normal", "CPU Hard"]

# colours a crew can pick on the setup screen
PALETTE = [
    ((232, 86, 64), "Vermilion"), ((74, 150, 240), "Cobalt"), ((118, 200, 92), "Moss"),
    ((244, 196, 60), "Saffron"), ((182, 110, 232), "Orchid"), ((60, 206, 196), "Lagoon"),
    ((250, 140, 190), "Coral"), ((236, 236, 236), "Chalk"), ((150, 120, 84), "Umber"),
    ((255, 130, 30), "Tangerine"), ((120, 130, 255), "Iris"), ((170, 220, 60), "Lime"),
]
TEAM_NAMES = ["Sun", "Moon", "Ash"]
TEAM_COLORS = [(255, 200, 90), (170, 200, 255), (200, 190, 180)]
AIM_HELP = ["Off", "Short arc", "Full arc"]
TIMES = ["day", "dusk", "night"]

# Weapons: key, display name, blurb, price, bundle, behaviour, params
WEAPONS = [
    ("pebble", "Pebble", "Small shell. Never runs out.", 0, 0, "shell",
     {"r": 20, "dmg": 38}),
    ("boulder", "Boulder", "Heavy shell with a wide blast.", 350, 3, "shell",
     {"r": 38, "dmg": 62}),
    ("thunderhead", "Thunderhead", "Huge blast that levels hills.", 1100, 1, "shell",
     {"r": 84, "dmg": 95}),
    ("scatterseed", "Scatterseed", "Splits into five seeds at the top of its arc.", 800, 2, "cluster",
     {"n": 5, "r": 22, "dmg": 34}),
    ("tumbler", "Tumbler", "Lands, rolls downhill, then goes off.", 450, 3, "roller",
     {"r": 32, "dmg": 52}),
    ("skipper", "Skipper", "Bounces twice before it bursts.", 450, 3, "bouncer",
     {"bounces": 2, "r": 28, "dmg": 46}),
    ("burrower", "Burrower", "Drills a long tunnel. Digs you out, too.", 300, 3, "digger",
     {"len": 170, "w": 11, "r": 16, "dmg": 14}),
    ("mudslinger", "Mudslinger", "Throws a ball of dirt. Buries tanks.", 350, 3, "dirt",
     {"r": 56}),
    ("needle", "Needle Beam", "Dead-straight beam. Ignores wind and gravity.", 700, 2, "beam",
     {"dmg": 50, "len": 1500, "cut": 150}),
    ("kite", "Kite", "Hold Left or Right to steer the shell in flight.", 650, 2, "guided",
     {"r": 30, "dmg": 56, "turn": 2.4}),
    ("cinderflow", "Cinderflow", "Spills burning slag that runs downhill.", 750, 2, "fire",
     {"n": 14, "dps": 30, "life": 4.0, "r": 14, "dmg": 16}),
    ("blink", "Blink Flare", "Wherever it lands, your tank appears.", 500, 2, "teleport", {}),
    ("comet", "Comet", "Stops at the top of its arc and drops straight down.", 580, 2, "dive",
     {"r": 34, "dmg": 54}),
    ("echo", "Echo Bell", "Bursts on impact, then again in the same spot.", 780, 2, "echo",
     {"r": 21, "dmg": 23, "delay": 0.75, "echo_r": 43, "echo_dmg": 50}),
    ("faultline", "Faultline", "Cuts a trench along the ground on both sides of impact.", 650, 2, "fault",
     {"r": 22, "dmg": 17, "step": 16, "pulses": 6, "interval": 0.075, "depth": 15}),
    ("ward", "Prism Ward", "Adds up to 45 shield to friendly tanks near impact.", 450, 2, "ward",
     {"r": 76, "shield": 45}),
    ("sunburst", "Sunburst", "A rare siege shell with a vast crater and a rolling shockwave.", 1750, 1, "sunburst",
     {"r": 128, "dmg": 136}),
    ("pinwheel", "Pinwheel", "Breaks open on impact and flings four shells across the ground.", 780, 2, "pinwheel",
     {"r": 12, "dmg": 14, "fragment_r": 19, "fragment_dmg": 27}),
    ("rampart", "Rampart", "Raises a tall ridge of dirt to screen a tank or block a low shot.", 530, 2, "rampart",
     {}),
    ("starfall", "Starfall", "Not for sale. A falling star.", 0, 0, "shell",
     {"r": 150, "dmg": 220}),
]
HIDDEN_WEAPONS = {"starfall"}
NEW_WEAPONS = {"comet", "echo", "faultline", "ward"}
FIELD_PACK_WEAPONS = {"sunburst", "pinwheel", "rampart"}
WEAPON_KEYS = [w[0] for w in WEAPONS]
WEAPON_BY_KEY = {w[0]: w for w in WEAPONS}

# Items: key, name, blurb, price, bundle
ITEMS = [
    ("shield", "Bubble Shield", "Soaks up 70 damage. Press B to raise it.", 550, 1),
    ("chute", "Featherfall", "Cancels one long fall. Opens by itself.", 250, 2),
    ("repair", "Patch Kit", "Restores 35 health. Press H to use.", 400, 1),
    ("lodestone", "Lodestone", "Magnet field that shoves enemy shells away all round. Press K.", 700, 1),
]
ITEM_BY_KEY = {i[0]: i for i in ITEMS}
SHIELD_HP = 70
REPAIR_HP = 35

# Terrain styles: name -> look
STYLES = {
    "Meadow": {
        "sky": [(28, 36, 78), (96, 98, 150), (238, 160, 120)],
        "sun": (255, 214, 150), "ridge": [(84, 80, 128), (58, 56, 98)],
        "strata": [(118, 84, 52), (104, 72, 44), (132, 96, 60), (96, 66, 42)],
        "crust": (96, 170, 72), "crust2": (64, 128, 52), "loose": (122, 88, 56),
        "band": 22, "stars": True,
    },
    "Rust Canyon": {
        "sky": [(40, 24, 52), (150, 70, 70), (252, 176, 96)],
        "sun": (255, 236, 180), "ridge": [(132, 64, 62), (96, 44, 50)],
        "strata": [(184, 92, 52), (160, 74, 42), (204, 120, 70), (142, 62, 40), (176, 104, 64)],
        "crust": (214, 150, 90), "crust2": (176, 110, 66), "loose": (180, 96, 56),
        "band": 14, "stars": False,
    },
    "Spires": {
        "sky": [(10, 14, 34), (34, 52, 96), (96, 120, 168)],
        "sun": (226, 236, 255), "ridge": [(40, 52, 88), (26, 34, 64)],
        "strata": [(92, 96, 112), (78, 82, 98), (104, 108, 124), (70, 72, 88)],
        "crust": (150, 176, 196), "crust2": (112, 132, 152), "loose": (96, 100, 116),
        "band": 18, "stars": True,
    },
    "Mesa": {
        "sky": [(60, 92, 150), (140, 170, 200), (246, 218, 170)],
        "sun": (255, 250, 220), "ridge": [(150, 140, 150), (118, 108, 124)],
        "strata": [(200, 140, 90), (186, 124, 80), (222, 168, 112), (170, 108, 70), (210, 150, 104)],
        "crust": (226, 190, 130), "crust2": (196, 156, 102), "loose": (196, 136, 88),
        "band": 9, "stars": False,
    },
    "Frost Dunes": {
        "sky": [(16, 30, 60), (70, 110, 160), (200, 220, 236)],
        "sun": (250, 252, 255), "ridge": [(96, 130, 170), (70, 100, 140)],
        "strata": [(196, 212, 230), (176, 196, 220), (210, 224, 238), (160, 182, 210)],
        "crust": (248, 250, 255), "crust2": (220, 232, 246), "loose": (190, 206, 226),
        "band": 16, "stars": True,
    },
    "Glass Basin": {
        "sky": [(28, 50, 92), (86, 148, 166), (166, 245, 215)],
        "sun": (217, 255, 216), "ridge": [(73, 118, 144), (43, 83, 111)],
        "strata": [(57, 116, 122), (43, 97, 109), (65, 142, 133), (45, 89, 111)],
        "crust": (142, 235, 200), "crust2": (86, 174, 159), "loose": (62, 118, 122),
        "band": 12, "stars": True,
    },
    "Twin Summits": {
        "sky": [(33, 25, 61), (124, 64, 103), (246, 170, 143)],
        "sun": (255, 219, 173), "ridge": [(122, 77, 123), (72, 53, 98)],
        "strata": [(83, 64, 97), (69, 51, 83), (108, 77, 111), (58, 45, 69)],
        "crust": (218, 158, 141), "crust2": (144, 97, 124), "loose": (104, 69, 97),
        "band": 18, "stars": True,
    },
    "Tidal Steps": {
        "sky": [(25, 59, 95), (87, 144, 191), (218, 232, 207)],
        "sun": (255, 245, 212), "ridge": [(87, 130, 148), (57, 91, 128)],
        "strata": [(91, 113, 112), (74, 91, 102), (123, 132, 111), (66, 78, 89)],
        "crust": (231, 199, 124), "crust2": (170, 162, 104), "loose": (124, 112, 82),
        "band": 10, "stars": False,
    },
}
STYLE_NAMES = list(STYLES.keys())
CLASSIC_STYLE_NAMES = STYLE_NAMES[:STYLE_NAMES.index("Glass Basin")]

def _font(*names):
    """The first DejaVu file that exists: Debian/Ubuntu and Fedora keep them in different places."""
    import os
    for d in ("/usr/share/fonts/truetype/dejavu", "/usr/share/fonts/dejavu-sans-fonts",
              "/usr/share/fonts/dejavu-serif-fonts", "/usr/share/fonts/dejavu"):
        for n in names:
            if os.path.exists(os.path.join(d, n)):
                return os.path.join(d, n)
    # Pygame's built-in bitmap-sized fallback is too small and lacks the arrow keys.
    mac = {"DejaVuSans.ttf": "Arial.ttf", "DejaVuSans-Bold.ttf": "Arial Bold.ttf",
           "DejaVuSerif-Bold.ttf": "Georgia Bold.ttf"}
    path = os.path.join("/System/Library/Fonts/Supplemental", mac.get(names[0], ""))
    if os.path.isfile(path):
        return path
    return None  # pygame's default font


FONT_REG = _font("DejaVuSans.ttf")
FONT_BOLD = _font("DejaVuSans-Bold.ttf")
FONT_SERIF = _font("DejaVuSerif-Bold.ttf", "DejaVuSans-Bold.ttf")
