"""Draws Retune's icon: `python3 assets/icon.py` writes every icon file, on a Mac.

It needs Google Chrome, which turns the drawings into pixels, and no packages.
The dial has numbers from 104 pixels, thicker marks below that, and at 32 and
less every part has its own whole-pixel measures. Shrinking the large drawing
would blur all of it. Mac icons keep the margin that the Dock expects. The
Windows and Linux ones have next to none, or they look small beside others.
"""
import base64, html, json, math, re, struct, subprocess, tempfile
from pathlib import Path

CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
ASSETS = Path(__file__).resolve().parent
ICONS = ASSETS.parent / "apps/desktop/src-tauri/icons"
INK, RED, SLOT = "#5a2a0a", "#e2332b", "#3b465a"
FIRST, LAST = -166, -14  # degrees on the dial
NEEDLE = FIRST + (LAST - FIRST) * .7  # 102 MHz, which has a mark of its own
STATIONS = ("88", "92", "96", "100", "104", "108")


def polar(cx, cy, r, degrees):
    a = math.radians(degrees)
    return cx + r * math.cos(a), cy + r * math.sin(a)


def ray(cx, cy, r1, r2, degrees, color, width, more=""):
    (a, b), (c, d) = polar(cx, cy, r1, degrees), polar(cx, cy, r2, degrees)
    return (f'<path d="M{a:.2f},{b:.2f}L{c:.2f},{d:.2f}" stroke="{color}" '
            f'stroke-width="{width}" stroke-linecap="round" {more}/>')


def tile(x, y, side):
    """The Mac's icon outline, whose corners curve in gradually."""
    r = side * .225
    corner = ((1.52867, 0), (1.08849, 0), (.86841, 0), (.66993, .0655), (.63149, .07491),
              (.37282, .16906), (.16906, .37282), (.07491, .63149),
              (0, .86841), (0, 1.08849), (0, 1.52867))
    turns = (lambda a, b: (side - a, b), lambda a, b: (side - b, side - a),
             lambda a, b: (a, side - b), lambda a, b: (b, a))
    path = ""
    for turn in turns:
        p = ["{:.3f},{:.3f}".format(*(o + v for o, v in zip((x, y), turn(a * r, b * r))))
             for a, b in corner]
        path += (f"{'L' if path else 'M'}{p[0]}C{p[1]} {p[2]} {p[3]}L{p[4]}"
                 f"C{p[5]} {p[6]} {p[7]}C{p[8]} {p[9]} {p[10]}")
    return path + "Z"


def dial(cx, cy, r, below, corner):
    return (f"M{cx - r},{cy}A{r},{r} 0 0 1 {cx + r},{cy}V{cy + below - corner}"
            f"A{corner},{corner} 0 0 1 {cx + r - corner},{cy + below}H{cx - r + corner}"
            f"A{corner},{corner} 0 0 1 {cx - r},{cy + below - corner}Z")


def fade(name, *stops, more='x1="0" y1="0" x2="0" y2="1"', kind="linear"):
    marks = "".join(f'<stop offset="{at}" stop-color="{color}" stop-opacity="{seen}"/>'
                    for at, color, seen in ((*stop, 1)[:3] for stop in stops))
    return f'<{kind}Gradient id="{name}" {more}>{marks}</{kind}Gradient>'


def shadow(name, down, blur, seen):
    return (f'<filter id="{name}" filterUnits="userSpaceOnUse" x="0" y="0" width="1024" height="1024">'
            f'<feDropShadow dx="0" dy="{down}" stdDeviation="{blur}" flood-opacity="{seen}"/></filter>')


def colors(cx, cy, r):
    return (fade("case", (0, "#fdfdff"), (.5, "#dbe1eb"), (1, "#98a4ba"))
            + fade("glow", (0, "#fffbe0"), (.4, "#ffdf8e"), (.75, "#fbab45"), (1, "#d8701c"),
                   more=f'cx="{cx}" cy="{cy}" r="{r}" gradientUnits="userSpaceOnUse"', kind="radial")
            + fade("knob", (0, "#b9deff"), (.5, "#3f7fd6"), (1, "#17418f"))
            + fade("ridge", (0, "#5f9be6"), (1, "#0f2f6e"))
            + fade("shine", (0, "#fff", .9), (1, "#fff", .04))
            + fade("frame", (0, "#3d4657"), (1, "#8b97ab"))
            + fade("rim", (0, "#fff", .9), (.35, "#fff", .05), (1, "#000", .18)))


def drawing(numbers):
    """On 1024 units, of which the case takes 824."""
    cx, cy, r, k = 512, 540, 328, 114 if numbers else 122
    window, case = dial(cx, cy, r, 36, 24), tile(100, 100, 824)
    out = [f'<defs>{colors(cx, cy - 40, r + 60)}{shadow("under", 10, 12, .32)}'
           f'{shadow("lift", 16, 14, .45)}{shadow("near", 8, 6, .4)}'
           f'<filter id="soft"><feGaussianBlur stdDeviation="16"/></filter>'
           f'<clipPath id="all"><path d="{case}"/></clipPath>'
           f'<clipPath id="window"><path d="{window}"/></clipPath></defs>'
           f'<path d="{case}" fill="url(#case)" filter="url(#under)"/>'
           f'<g clip-path="url(#all)"><path d="{case}" fill="url(#case)"/>'
           f'<path d="{window}" fill="url(#glow)"/><g clip-path="url(#window)">'
           f'<path d="{window}" fill="none" stroke="#7a3206" stroke-opacity=".55" '
           f'stroke-width="32" filter="url(#soft)"/>']
    small = 4 if numbers else 2
    for i in range(5 * small + 1):
        long = i % small == 0
        length, width = ((50, 15) if long else (28, 8)) if numbers else ((66, 24) if long else (36, 14))
        at = FIRST + (LAST - FIRST) * i / (5 * small)
        out.append(ray(cx, cy, r - 34, r - 34 - length, at, INK, width))
    for i, station in enumerate(STATIONS if numbers else ()):
        at = FIRST + (LAST - FIRST) * i / 5
        x, y = polar(cx, cy, r - 114, at)
        out.append(f'<text x="{x:.1f}" y="{y:.1f}" font-family="DIN Alternate" font-weight="700" '
                   f'font-size="47" fill="{INK}" text-anchor="middle" dominant-baseline="central" '
                   f'transform="rotate({at + 90:.1f} {x:.1f} {y:.1f})">{station}</text>')
    out.append(f'</g><path d="{window}" fill="none" stroke="url(#frame)" stroke-width="{16 if numbers else 20}"/>')
    rows, high = ((692, 740, 788, 836), 22) if numbers else ((708, 772, 836), 32)
    for y in rows:
        out.append(f'<path d="M222,{y + high * .6}H802" stroke="#fff" stroke-opacity=".6" stroke-width="5" '
                   f'stroke-linecap="round"/><path d="M222,{y}H802" stroke="{SLOT}" stroke-width="{high}" '
                   f'stroke-linecap="round"/>')
    out.append(ray(cx, cy, 0, r - 33, NEEDLE, RED, 19 if numbers else 32, 'filter="url(#near)"'))
    out.append(f'<circle cx="{cx}" cy="{cy}" r="{k}" fill="url(#ridge)" filter="url(#lift)"/>')
    if numbers:
        out += [ray(cx, cy, k - 3, k * .87, i * 7.5, "#fff", 5, 'stroke-opacity=".28"') for i in range(48)]
    k *= .85 if numbers else .9
    out.append(f'<circle cx="{cx}" cy="{cy}" r="{k:.1f}" fill="url(#knob)"/>'
               f'<circle cx="{cx}" cy="{cy}" r="{k - 4:.1f}" fill="none" stroke="#fff" stroke-opacity=".45" stroke-width="6"/>'
               f'<ellipse cx="{cx}" cy="{cy - k * .45:.1f}" rx="{k * .7:.1f}" ry="{k * .4:.1f}" fill="url(#shine)"/></g>'
               f'<path d="{tile(104, 104, 816)}" fill="none" stroke="url(#rim)" stroke-width="8"/>')
    return "".join(out)


# case: dial radius, dial center, below it, knob, needle, marks, their length and width, slots
SMALL = {14: (5, 7, 1, 2.1, 1.3, 0, 0, 0, (11,)), 16: (6, 8, 1, 2.4, 1.4, 0, 0, 0, (12,)),
         24: (9, 12, 1, 3.4, 1.6, 4, 2, 1.1, (17, 20)), 26: (10, 13, 1, 3.7, 1.8, 4, 2.2, 1.2, (18, 21)),
         30: (12, 15, 2, 4.4, 2, 4, 2.6, 1.4, (21, 24)), 32: (13, 16, 2, 4.8, 2.1, 4, 2.8, 1.5, (22, 25))}


def small(case):
    """On whole pixels."""
    r, cy, below, k, needle, marks, length, width, slots = SMALL[case]
    cx, inset = case / 2, 3 if case < 20 else 5
    out = [f'<defs>{colors(cx, cy - 1, r + 1.5)}</defs><path d="{tile(0, 0, case)}" fill="url(#case)"/>'
           f'<path d="{dial(cx, cy, r, below, .8)}" fill="url(#glow)"/>'
           f'<path d="{dial(cx, cy, r - .4, below - .4, .6)}" fill="none" stroke="#6b4a35" stroke-opacity=".75" stroke-width=".8"/>']
    for i in range(marks + 1 if marks else 0):
        out.append(ray(cx, cy, r - 1.6, r - 1.6 - length, FIRST + (LAST - FIRST) * i / marks, INK, width))
    out += [f'<rect x="{inset}" y="{y}" width="{case - 2 * inset}" height="1" fill="{SLOT}"/>' for y in slots]
    out.append(ray(cx, cy, 0, r - 1.2, NEEDLE, RED, needle))
    out.append(f'<circle cx="{cx}" cy="{cy}" r="{k}" fill="url(#ridge)"/><circle cx="{cx}" cy="{cy}" r="{k * .86:.2f}" fill="url(#knob)"/>'
               f'<path d="{tile(.25, .25, case - .5)}" fill="none" stroke="url(#rim)" stroke-width=".5"/>')
    return "".join(out)


def svg(size, mac):
    case = {16: 14, 32: 26}.get(size, size * 13 / 16) if mac else size if size <= 32 else size * 15 / 16
    if size <= 32:
        body, start, across = small(case), (case - size) / 2, size
    else:
        across = 824 * size / case
        body, start = drawing(case >= 100), 512 - across / 2
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" '
            f'viewBox="{start:.3f} {start:.3f} {across:.3f} {across:.3f}">{body}</svg>')


def render(wanted):
    """PNG files for (size, mac) pairs, all from one page."""
    page = """<body><script>const all = %s; (async () => { const done = [];
      for (const [size, svg] of all) { const image = new Image();
        image.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg); await image.decode();
        const canvas = document.createElement("canvas"); canvas.width = canvas.height = size;
        canvas.getContext("2d").drawImage(image, 0, 0, size, size); done.push(canvas.toDataURL("image/png")); }
      document.body.textContent = "[" + done.map((one) => JSON.stringify(one)).join() + "]"; })();</script>"""
    with tempfile.TemporaryDirectory() as folder:
        file = Path(folder, "icon.html")
        file.write_text(page % json.dumps([[size, svg(size, mac)] for size, mac in wanted]))
        shown = subprocess.run([CHROME, "--headless=new", f"--user-data-dir={folder}/profile", "--no-first-run",
                                "--force-color-profile=srgb", "--virtual-time-budget=20000", "--dump-dom", file.as_uri()],
                               check=True, capture_output=True, text=True).stdout
    found = json.loads(html.unescape(re.search(r"<body>(\[.*\])</body>", shown, re.S)[1]))
    return {key: base64.b64decode(one.split(",")[1]) for key, one in zip(wanted, found, strict=True)}


def main():
    mac = {f"icon_{size}x{size}{'@2x' * (scale - 1)}.png": size * scale
           for size in (16, 32, 128, 256, 512) for scale in (1, 2)}
    other = {"32x32": 32, "64x64": 64, "128x128": 128, "128x128@2x": 256, "icon": 512, "StoreLogo": 50,
             **{f"Square{size}x{size}Logo": size for size in (30, 44, 71, 89, 107, 142, 150, 284, 310)}}
    windows = (32, 16, 24, 48, 64, 256)  # Tauri shows the first one
    sizes = {*other.values(), *windows}
    drawn = render(sorted({(size, True) for size in mac.values()} | {(size, False) for size in sizes}))
    for name, size in other.items():
        (ICONS / f"{name}.png").write_bytes(drawn[size, False])
    (ASSETS / "retune-icon.png").write_bytes(drawn[256, False])
    with tempfile.TemporaryDirectory(suffix=".iconset") as folder:
        for name, size in mac.items():
            Path(folder, name).write_bytes(drawn[size, True])
        subprocess.run(["iconutil", "-c", "icns", folder, "-o", ICONS / "icon.icns"], check=True)
    head, body, at = struct.pack("<HHH", 0, 1, len(windows)), b"", 6 + 16 * len(windows)
    for size in windows:
        one = drawn[size, False]
        head += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 0, 32, len(one), at + len(body))
        body += one
    (ICONS / "icon.ico").write_bytes(head + body)


if __name__ == "__main__":
    main()
