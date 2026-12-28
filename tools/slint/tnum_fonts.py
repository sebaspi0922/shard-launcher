#!/usr/bin/env python3
"""Generates ui/fonts/InterTnum-{Medium,Bold}.ttf: Inter with tabular figures
(OpenType feature `tnum`) as the default figures. Slint does not enable OpenType
features and Flutter uses `FontFeature.tabularFigures()` in the "Jugar" button
and in the activity pill (`Descargando 1834/3920`).

  tools/slint/tnum_fonts.py

Only the letters and punctuation of the languages in ui/i18n: Latin with its accents,
Cyrillic, and the quotes, dashes, ellipsis and thin spaces they use. Needs fonttools.
"""
import os
from fontTools.ttLib import TTFont
from fontTools import subset

UNICODES = [
    *range(0x20, 0x7F),
    *range(0xA0, 0x180),  # Latin-1 and Latin Extended-A
    *range(0x400, 0x460),  # Cyrillic
    0x1E9E,  # capital sharp s
    *range(0x2010, 0x2027),  # dashes, quotes, ellipsis
    0x202F,  # narrow no-break space
    0x2116,  # numero sign
]

root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
for weight in ["Medium", "Bold"]:
    f = TTFont(os.path.join(root, f"ui/fonts/Inter-{weight}.ttf"))
    gsub = f["GSUB"].table
    tnum = {}
    for fr in gsub.FeatureList.FeatureRecord:
        if fr.FeatureTag == "tnum":
            for li in fr.Feature.LookupListIndex:
                for st in gsub.LookupList.Lookup[li].SubTable:
                    st = getattr(st, "ExtSubTable", st)
                    tnum.update(getattr(st, "mapping", {}) or {})
    for table in f["cmap"].tables:
        for cp, g in list(table.cmap.items()):
            if g in tnum:
                table.cmap[cp] = tnum[g]
    opts = subset.Options(); opts.layout_features = ["kern"]; opts.name_IDs = ["*"]
    s = subset.Subsetter(opts); s.populate(unicodes=UNICODES); s.subset(f)
    for rec in f["name"].names:
        if rec.nameID in (1, 16):
            rec.string = "Inter Tnum"
        elif rec.nameID in (4, 6):
            rec.string = f"InterTnum-{weight}" if rec.nameID == 6 else f"Inter Tnum {weight}"
    out = os.path.join(root, f"ui/fonts/InterTnum-{weight}.ttf")
    f.save(out)
    print(out, len(tnum), "substitutions")
