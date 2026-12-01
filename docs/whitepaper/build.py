#!/usr/bin/env python3
"""Build the Cachet working paper (PDF) from docs/whitepaper/paper.md.

    python3 docs/whitepaper/build.py [--fonts DIR]

Writes docs/whitepaper/cachet-whitepaper-v<version>.pdf and the copy the
console serves, console/public/cachet-whitepaper.pdf: the same bytes.

Needs ReportLab (Debian: python3-reportlab). Typefaces: Georgia for the
text and Consolas for labels when DIR holds them (georgia.ttf,
georgiab.ttf, georgiai.ttf, georgiaz.ttf, consola.ttf, consolab.ttf: the
Windows fonts folder does), otherwise DejaVu Serif and the DM Mono the
console ships. The cover's title face is the console's Bodoni Moda. The
output is deterministic for a given source and set of fonts (ReportLab's
invariant mode: no timestamps, a fixed document id).

The source format is deliberately small: a front-matter block, then
`@kicker`, `#` (section title), `##` (subsection), paragraphs, `>` notes,
fenced code, pipe tables (`@cols` gives column widths in percent,
`@monocol N` sets column N in the label face, `@noheader` drops the header
row's styling) and `@closing`, which moves to the dark back page.
"""

from __future__ import annotations

import argparse
import math
import os
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path

from reportlab import rl_config
from reportlab.lib import colors
from reportlab.lib.enums import TA_LEFT
from reportlab.lib.pagesizes import A4
from reportlab.lib.styles import ParagraphStyle
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.platypus import (
    BaseDocTemplate,
    CondPageBreak,
    Flowable,
    Frame,
    KeepTogether,
    NextPageTemplate,
    PageBreak,
    PageTemplate,
    Paragraph,
    Preformatted,
    Spacer,
    Table,
    TableStyle,
)
from reportlab.platypus.flowables import HRFlowable

rl_config.invariant = 1

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
SOURCE = HERE / "paper.md"
ICON = ROOT / "console" / "src" / "app" / "icon.svg"
OG_FONTS = ROOT / "console" / "src" / "app" / "og-fonts"
PUBLIC_COPY = ROOT / "console" / "public" / "cachet-whitepaper.pdf"

PAGE_W, PAGE_H = A4
MARGIN = 60

# The console's palette (console/src/app/globals.css), plus print shades.
GROUND = colors.HexColor("#0b1d18")
GROUND_LIFT = colors.HexColor("#143328")
RING = colors.HexColor("#163a2f")
ACCENT = colors.HexColor("#dc9a76")
ACCENT_PRINT = colors.HexColor("#b46d48")
INK = colors.HexColor("#edf3ee")
INK_SOFT = colors.HexColor("#a9bfb4")
INK_MUTED = colors.HexColor("#7f978c")
TEXT = colors.HexColor("#1d2d27")
HEADING = colors.HexColor("#0f241d")
LABEL = colors.HexColor("#3d524a")
NOTE = colors.HexColor("#5f736b")
RULE = colors.HexColor("#d6dfda")
HEADER_FILL = colors.HexColor("#eef2ef")
FAINT = colors.HexColor("#9aa9a2")


# --------------------------------------------------------------------------
# Fonts


def register_fonts(font_dir: Path | None) -> str:
    """Register Serif (+ bold, italic), Mono (+ bold) and Display. Returns a
    one-line description of what was used."""

    def find(names: list[str], dirs: list[Path]) -> Path | None:
        for d in dirs:
            for name in names:
                for candidate in (d / name, d / name.lower()):
                    if candidate.is_file():
                        return candidate
        return None

    dirs = [d for d in [font_dir] if d]
    dejavu = Path("/usr/share/fonts/truetype/dejavu")

    georgia = find(["georgia.ttf"], dirs)
    if georgia:
        serif = {
            "Serif": georgia,
            "Serif-Bold": find(["georgiab.ttf"], dirs) or georgia,
            "Serif-Italic": find(["georgiai.ttf"], dirs) or georgia,
            "Serif-BoldItalic": find(["georgiaz.ttf"], dirs) or georgia,
        }
        serif_name = "Georgia"
    else:
        regular = find(["DejaVuSerif.ttf"], [dejavu])
        bold = find(["DejaVuSerif-Bold.ttf"], [dejavu]) or regular
        if regular is None:
            sys.exit("no serif face found: pass --fonts with georgia.ttf, or install fonts-dejavu-core")
        serif = {"Serif": regular, "Serif-Bold": bold, "Serif-Italic": regular, "Serif-BoldItalic": bold}
        serif_name = "DejaVu Serif"

    consolas = find(["consola.ttf"], dirs)
    if consolas:
        mono = {"Mono": consolas, "Mono-Bold": find(["consolab.ttf"], dirs) or consolas}
        mono_name = "Consolas"
    else:
        mono = {"Mono": OG_FONTS / "DMMono-Regular.ttf", "Mono-Bold": OG_FONTS / "DMMono-Medium.ttf"}
        mono_name = "DM Mono"

    for name, path in {**serif, **mono, "Display": OG_FONTS / "BodoniModa-Medium.ttf"}.items():
        pdfmetrics.registerFont(TTFont(name, str(path)))
    pdfmetrics.registerFontFamily(
        "Serif", normal="Serif", bold="Serif-Bold", italic="Serif-Italic", boldItalic="Serif-BoldItalic"
    )
    pdfmetrics.registerFontFamily("Mono", normal="Mono", bold="Mono-Bold", italic="Mono", boldItalic="Mono-Bold")
    return f"{serif_name} / {mono_name} / Bodoni Moda"


# --------------------------------------------------------------------------
# Source


@dataclass
class Block:
    kind: str
    text: str = ""
    rows: list[list[str]] = field(default_factory=list)
    cols: list[float] | None = None
    monocol: int | None = None
    header: bool = True


def parse(source: str) -> tuple[dict[str, str], list[Block], list[Block]]:
    lines = source.splitlines()
    meta: dict[str, str] = {}
    i = 0
    if lines and lines[0].strip() == "---":
        i = 1
        while lines[i].strip() != "---":
            key, _, value = lines[i].partition(":")
            value = value.strip()
            if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
                value = value[1:-1]
            meta[key.strip()] = value
            i += 1
        i += 1

    body: list[Block] = []
    closing: list[Block] = []
    out = body
    para: list[str] = []
    pending: dict = {}

    def flush():
        if para:
            text = " ".join(line.strip() for line in para)
            if text.startswith(">"):
                out.append(Block("note", " ".join(l.strip().lstrip(">").strip() for l in para)))
            else:
                out.append(Block("p", text))
            para.clear()

    while i < len(lines):
        line = lines[i]
        stripped = line.strip()
        if stripped.startswith("```"):
            flush()
            code = []
            i += 1
            while not lines[i].strip().startswith("```"):
                code.append(lines[i])
                i += 1
            out.append(Block("code", "\n".join(code)))
        elif stripped.startswith("|"):
            flush()
            rows = []
            while i < len(lines) and lines[i].strip().startswith("|"):
                cells = [c.strip() for c in lines[i].strip().strip("|").split("|")]
                if not all(re.fullmatch(r":?-{3,}:?", c) for c in cells):
                    rows.append(cells)
                i += 1
            out.append(
                Block(
                    "table",
                    rows=rows,
                    cols=pending.pop("cols", None),
                    monocol=pending.pop("monocol", None),
                    header=not pending.pop("noheader", False),
                )
            )
            continue
        elif stripped.startswith("@kicker "):
            flush()
            out.append(Block("kicker", stripped[len("@kicker ") :]))
        elif stripped.startswith("@cols "):
            pending["cols"] = [float(x) for x in stripped[6:].split(",")]
        elif stripped.startswith("@monocol "):
            pending["monocol"] = int(stripped[9:]) - 1
        elif stripped == "@noheader":
            pending["noheader"] = True
        elif stripped == "@closing":
            flush()
            out = closing
        elif stripped.startswith("## "):
            flush()
            out.append(Block("h2", stripped[3:]))
        elif stripped.startswith("# "):
            flush()
            out.append(Block("h1", stripped[2:]))
        elif stripped == "":
            flush()
        else:
            para.append(line)
        i += 1
    flush()
    return meta, body, closing


# --------------------------------------------------------------------------
# Text


def smart_quotes(text: str) -> str:
    out = []
    for index, char in enumerate(text):
        before = text[index - 1] if index else " "
        if char == '"':
            out.append("\u201c" if before in " ([\u2014\n" else "\u201d")
        elif char == "'":
            out.append("\u2018" if before in " ([\n" else "\u2019")
        else:
            out.append(char)
    return "".join(out)


def inline(text: str, mono_size: float) -> str:
    """Source text to ReportLab paragraph markup."""
    parts = re.split(r"(`[^`]+`)", text)
    out = []
    for part in parts:
        if part.startswith("`") and part.endswith("`") and len(part) > 1:
            code = part[1:-1].replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
            out.append(f'<font name="Mono" size="{mono_size}">{code}</font>')
            continue
        part = smart_quotes(part)
        part = part.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
        part = re.sub(r"\*\*(.+?)\*\*", r"<b>\1</b>", part)
        part = re.sub(r"(?<![\w*])\*(?!\s)(.+?)(?<!\s)\*(?![\w*])", r"<i>\1</i>", part)
        out.append(part)
    return "".join(out)


def tracked_width(text: str, font: str, size: float, spacing: float) -> float:
    return pdfmetrics.stringWidth(text, font, size) + spacing * max(len(text) - 1, 0)


def draw_tracked(canvas, x, y, text, font, size, spacing, color, align="left"):
    width = tracked_width(text, font, size, spacing)
    if align == "center":
        x -= width / 2
    elif align == "right":
        x -= width
    canvas.setFillColor(color)
    canvas.setFont(font, size)
    canvas.drawString(x, y, text, charSpace=spacing)


# --------------------------------------------------------------------------
# The seal (console/src/app/icon.svg, a 32-unit square)


def load_seal() -> tuple[list[tuple[float, float]], float, float]:
    svg = ICON.read_text(encoding="utf-8")
    paths = re.findall(r'd="([^"]+)"', svg)
    outline = [(float(x), float(y)) for x, y in re.findall(r"(-?\d+\.?\d*) (-?\d+\.?\d*)", paths[0])]
    arc = re.match(r"M(-?\d+\.?\d*) (-?\d+\.?\d*) A(-?\d+\.?\d*)", paths[1])
    x0, y0, radius = (float(v) for v in arc.groups())
    opening = math.degrees(math.atan2(y0 - 16, x0 - 16))
    return outline, radius, opening


SEAL = None


def draw_seal(canvas, cx, cy, size, ring=ACCENT, fill=None, backdrop=None):
    outline, radius, opening = SEAL
    scale = size / 32
    if backdrop is not None:
        canvas.setFillColor(backdrop)
        canvas.roundRect(cx - size / 2, cy - size / 2, size, size, 7 * scale, stroke=0, fill=1)
    path = canvas.beginPath()
    for index, (x, y) in enumerate(outline):
        px, py = cx + (x - 16) * scale, cy - (y - 16) * scale
        if index == 0:
            path.moveTo(px, py)
        else:
            path.lineTo(px, py)
    path.close()
    canvas.setStrokeColor(ring)
    canvas.setLineWidth(2 * scale)
    canvas.setLineJoin(1)
    if fill is not None:
        canvas.setFillColor(fill)
        canvas.drawPath(path, stroke=1, fill=1)
    else:
        canvas.drawPath(path, stroke=1, fill=0)
    canvas.setLineWidth(3.6 * scale)
    r = radius * scale
    canvas.arc(cx - r, cy - r, cx + r, cy + r, startAng=opening, extent=360 - 2 * opening)


# --------------------------------------------------------------------------
# Page decorations


class Paper(BaseDocTemplate):
    def __init__(self, path, meta, **kwargs):
        super().__init__(path, pagesize=A4, **kwargs)
        self.meta = meta
        frame = Frame(MARGIN, 64, PAGE_W - 2 * MARGIN, PAGE_H - 64 - 78, id="text", leftPadding=0, rightPadding=0)
        self.addPageTemplates(
            [
                PageTemplate(id="cover", frames=[frame], onPage=self.cover),
                PageTemplate(id="body", frames=[frame], onPage=self.body_page),
                PageTemplate(id="closing", frames=[frame], onPage=self.closing_page),
            ]
        )

    # The running head and foot of every page after the cover.
    def chrome(self, canvas, doc, dark):
        version = self.meta["version"]
        label = INK_MUTED if dark else LABEL
        draw_seal(canvas, MARGIN + 6.5, PAGE_H - 44, 13, backdrop=None if dark else GROUND)
        draw_tracked(canvas, MARGIN + 20, PAGE_H - 46.5, f"CACHET · WORKING PAPER · V{version}", "Mono", 6, 0.9, label)
        draw_tracked(canvas, PAGE_W - MARGIN, PAGE_H - 46.5, "CACHETZEC.COM", "Mono", 6, 0.9, label, "right")
        canvas.setStrokeColor(GROUND_LIFT if dark else RULE)
        canvas.setLineWidth(0.5)
        canvas.line(MARGIN, PAGE_H - 56, PAGE_W - MARGIN, PAGE_H - 56)
        draw_tracked(canvas, PAGE_W / 2, 34, str(doc.page), "Mono", 7, 0, label, "center")
        draw_tracked(canvas, PAGE_W - MARGIN, 34, "MEASURED CLAIMS ONLY", "Mono", 5.5, 0.9, FAINT, "right")

    def body_page(self, canvas, doc):
        canvas.saveState()
        self.chrome(canvas, doc, dark=False)
        canvas.restoreState()

    def closing_page(self, canvas, doc):
        canvas.saveState()
        canvas.setFillColor(GROUND)
        canvas.rect(0, 0, PAGE_W, PAGE_H, stroke=0, fill=1)
        self.chrome(canvas, doc, dark=True)
        canvas.restoreState()

    def cover(self, canvas, doc):
        m = self.meta
        canvas.saveState()
        canvas.setFillColor(GROUND)
        canvas.rect(0, 0, PAGE_W, PAGE_H, stroke=0, fill=1)

        # Engraved rings, top right: the landing's watermark, at rest.
        canvas.setStrokeColor(RING)
        canvas.setLineWidth(0.6)
        cx, cy = PAGE_W - 40, PAGE_H - 30
        for radius in range(24, 330, 13):
            canvas.circle(cx, cy, radius, stroke=1, fill=0)

        seal_y = PAGE_H * 0.735
        canvas.setFillColor(GROUND_LIFT)
        canvas.circle(PAGE_W / 2, seal_y, 41, stroke=0, fill=1)
        draw_seal(canvas, PAGE_W / 2, seal_y, 118)
        canvas.setStrokeColor(ACCENT)
        canvas.setLineWidth(0.7)
        canvas.circle(PAGE_W / 2, seal_y, 41, stroke=1, fill=0)

        draw_tracked(canvas, PAGE_W / 2, PAGE_H * 0.62, m["kicker"].upper(), "Mono", 7, 3.4, ACCENT, "center")
        canvas.setFillColor(INK)
        canvas.setFont("Display", 50)
        canvas.drawCentredString(PAGE_W / 2, PAGE_H * 0.555, "Cachet")
        canvas.setFillColor(INK_SOFT)
        canvas.setFont("Serif", 13)
        canvas.drawCentredString(PAGE_W / 2, PAGE_H * 0.515, m["subtitle"])
        canvas.drawCentredString(PAGE_W / 2, PAGE_H * 0.515 - 18, m["subtitle2"])
        canvas.setStrokeColor(ACCENT)
        canvas.setLineWidth(0.6)
        canvas.line(PAGE_W / 2 - 150, PAGE_H * 0.47, PAGE_W / 2 + 150, PAGE_H * 0.47)
        canvas.setFillColor(INK)
        canvas.setFont("Serif-Italic", 10.5)
        canvas.drawCentredString(PAGE_W / 2, PAGE_H * 0.435, smart_quotes(m["lede"]))
        canvas.drawCentredString(PAGE_W / 2, PAGE_H * 0.435 - 16, smart_quotes(m["lede2"]))

        grid = [
            [("Paper version", f'{m["version"]} · {m["describes"]}'), ("Date", m["date"]), ("Live at", m["live_at"])],
            [("Chain", m["chain"]), ("License", m["license"]), ("Contact", m["contact"])],
        ]
        columns = [MARGIN, MARGIN + 170, MARGIN + 340]
        for row_index, row in enumerate(grid):
            y = PAGE_H * 0.305 - row_index * 40
            for (label, value), x in zip(row, columns):
                draw_tracked(canvas, x, y, label.upper(), "Mono", 5.5, 0.8, INK_MUTED)
                width = 160 if x != columns[0] else 165
                draw_value(canvas, x, y - 12, value.upper(), width)
        draw_tracked(canvas, PAGE_W / 2, 46, m["footer_cover"].upper(), "Mono", 5.5, 1, INK_MUTED, "center")
        canvas.restoreState()


def draw_value(canvas, x, y, text, width):
    """A cover value in the label face, wrapped onto a second line if long."""
    size, spacing = 6.8, 0.3
    words, lines, current = text.split(" "), [], ""
    for word in words:
        trial = f"{current} {word}".strip()
        if tracked_width(trial, "Mono", size, spacing) > width and current:
            lines.append(current)
            current = word
        else:
            current = trial
    lines.append(current)
    for index, line in enumerate(lines):
        draw_tracked(canvas, x, y - index * 10, line, "Mono", size, spacing, INK)


# --------------------------------------------------------------------------
# Flowables


class Kicker(Flowable):
    def __init__(self, text, color=ACCENT_PRINT):
        super().__init__()
        self.text = text.upper()
        self.color = color

    def wrap(self, available_width, available_height):
        return available_width, 10

    def draw(self):
        draw_tracked(self.canv, 0, 1.5, self.text, "Mono", 6.6, 1.3, self.color)


STYLES = {
    "body": ParagraphStyle("body", fontName="Serif", fontSize=9.4, leading=15, textColor=TEXT, spaceAfter=7, alignment=TA_LEFT),
    "h1": ParagraphStyle("h1", fontName="Serif-Bold", fontSize=18, leading=23, textColor=HEADING, spaceBefore=2, spaceAfter=5),
    "h2": ParagraphStyle("h2", fontName="Serif-Bold", fontSize=12, leading=16, textColor=HEADING, spaceBefore=10, spaceAfter=3),
    "note": ParagraphStyle("note", fontName="Serif", fontSize=8, leading=12.5, textColor=NOTE, leftIndent=12, spaceBefore=1, spaceAfter=10),
    "code": ParagraphStyle("code", fontName="Mono", fontSize=7.8, leading=11, textColor=colors.HexColor("#24433a"), spaceBefore=3, spaceAfter=9),
    "cell": ParagraphStyle("cell", fontName="Serif", fontSize=8.5, leading=12, textColor=TEXT),
    "cell_strong": ParagraphStyle("cell_strong", fontName="Serif-Bold", fontSize=8.5, leading=12, textColor=HEADING),
    "cell_mono": ParagraphStyle("cell_mono", fontName="Mono", fontSize=7.4, leading=11, textColor=LABEL),
    "cell_head": ParagraphStyle("cell_head", fontName="Mono", fontSize=6.6, leading=9, textColor=LABEL),
    "closing": ParagraphStyle("closing", fontName="Serif", fontSize=9.4, leading=15, textColor=INK_SOFT, spaceAfter=7),
    "closing_cell": ParagraphStyle("closing_cell", fontName="Serif", fontSize=9.4, leading=14, textColor=INK_SOFT),
    "closing_name": ParagraphStyle("closing_name", fontName="Serif", fontSize=9.4, leading=14, textColor=ACCENT),
}


def table(block: Block, width: float, dark: bool) -> Table:
    n = len(block.rows[0])
    shares = block.cols or [100 / n] * n
    widths = [width * s / sum(shares) for s in shares]
    data = []
    for r, row in enumerate(block.rows):
        cells = []
        for c, cell in enumerate(row):
            if dark:
                style = STYLES["closing_name"] if c == 0 else STYLES["closing_cell"]
            elif r == 0 and block.header:
                style = STYLES["cell_head"]
            elif c == block.monocol:
                style = STYLES["cell_mono"]
            elif not block.header and c == 0:
                style = STYLES["cell_strong"]
            else:
                style = STYLES["cell"]
            cells.append(Paragraph(inline(cell, style.fontSize * 0.88), style))
        data.append(cells)
    t = Table(data, colWidths=widths, repeatRows=1 if block.header else 0, hAlign="LEFT")
    commands = [
        ("VALIGN", (0, 0), (-1, -1), "TOP"),
        ("LEFTPADDING", (0, 0), (-1, -1), 5),
        ("RIGHTPADDING", (0, 0), (-1, -1), 7),
        ("TOPPADDING", (0, 0), (-1, -1), 4.5),
        ("BOTTOMPADDING", (0, 0), (-1, -1), 5.5),
        ("LINEBELOW", (0, 0), (-1, -1), 0.4, GROUND_LIFT if dark else RULE),
    ]
    if dark:
        commands.append(("LINEABOVE", (0, 0), (-1, 0), 0.4, GROUND_LIFT))
    elif block.header:
        commands += [
            ("BACKGROUND", (0, 0), (-1, 0), HEADER_FILL),
            ("TOPPADDING", (0, 0), (-1, 0), 5),
            ("BOTTOMPADDING", (0, 0), (-1, 0), 4),
        ]
    else:
        commands.append(("LINEABOVE", (0, 0), (-1, 0), 0.4, RULE))
    t.setStyle(TableStyle(commands))
    return t


def story(body: list[Block], closing: list[Block]) -> list:
    width = PAGE_W - 2 * MARGIN
    flow: list = [NextPageTemplate("body"), PageBreak()]
    pending_kicker = None
    for index, block in enumerate(body):
        if block.kind == "kicker":
            pending_kicker = block
            continue
        if block.kind == "h1":
            head = [Spacer(1, 16), Kicker(pending_kicker.text)] if pending_kicker else [Spacer(1, 10)]
            head += [
                Spacer(1, 6),
                Paragraph(inline(block.text, 15), STYLES["h1"]),
                HRFlowable(width="100%", thickness=0.4, color=RULE, spaceBefore=1, spaceAfter=9),
            ]
            pending_kicker = None
            flow.append(CondPageBreak(150))
            flow.append(KeepTogether(head))
            continue
        if block.kind == "h2":
            flow.append(CondPageBreak(90))
            flow.append(Paragraph(inline(block.text, 10.5), STYLES["h2"]))
            continue
        if block.kind == "p":
            flow.append(Paragraph(inline(block.text, 8.3), STYLES["body"]))
        elif block.kind == "note":
            flow.append(Paragraph(inline(block.text, 7.1), STYLES["note"]))
        elif block.kind == "code":
            flow.append(Preformatted(block.text, STYLES["code"]))
        elif block.kind == "table":
            flow.append(table(block, width, dark=False))
            flow.append(Spacer(1, 10))
    flow += [NextPageTemplate("closing"), PageBreak(), Spacer(1, 8)]
    for block in closing:
        if block.kind == "table":
            flow.append(table(block, width, dark=True))
            flow.append(Spacer(1, 14))
        elif block.kind == "p":
            flow.append(Paragraph(inline(block.text, 8.3), STYLES["closing"]))
    return flow


# --------------------------------------------------------------------------


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    default_fonts = os.environ.get("CACHET_PAPER_FONTS") or next(
        (d for d in ("/winfonts", "C:/Windows/Fonts") if Path(d).is_dir()), None
    )
    parser.add_argument("--fonts", default=default_fonts, help="folder holding georgia*.ttf and consola*.ttf")
    parser.add_argument("--no-public", action="store_true", help="do not refresh the console's served copy")
    args = parser.parse_args()

    global SEAL
    SEAL = load_seal()
    faces = register_fonts(Path(args.fonts) if args.fonts else None)
    meta, body, closing = parse(SOURCE.read_text(encoding="utf-8"))

    out = HERE / f"cachet-whitepaper-v{meta['version']}.pdf"
    doc = Paper(
        str(out),
        meta,
        title=f"Cachet, working paper v{meta['version']}",
        author="Cachet",
        subject="An open registry, browser mint studio and swap board for Zcash Shielded Assets",
        creator="docs/whitepaper/build.py",
        keywords="Zcash, ZSA, ZIP 226, ZIP 227, OrchardZSA",
    )
    doc.build(story(body, closing))
    if not args.no_public:
        PUBLIC_COPY.write_bytes(out.read_bytes())
    print(f"wrote {out.relative_to(ROOT)} ({out.stat().st_size} bytes, {doc.page} pages; {faces})")
    if not args.no_public:
        print(f"copied to {PUBLIC_COPY.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
