#!/usr/bin/env python3
"""Generates ui/fonts/ShardIcons.ttf (FILL 0, wght 400) and ShardIconsFill.ttf
(FILL 1, wght 500) with only the icons in ui/slint/icons.slint.

  tools/slint/subset_icons.py [MaterialSymbolsRounded.ttf]

By default it uses the font of pub's material_symbols_icons package (the same
one Flutter draws). Needs fonttools.
"""
import glob, os, re, sys
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer
from fontTools import subset

root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
src = sys.argv[1] if len(sys.argv) > 1 else sorted(glob.glob(os.path.expanduser(
    "~/.pub-cache/hosted/pub.dev/material_symbols_icons-*/lib/fonts/MaterialSymbolsRounded.ttf")))[-1]
icons = open(os.path.join(root, "ui/slint/icons.slint"), encoding="utf-8").read()
cps = sorted({int(h, 16) for h in re.findall(r'\\u\{([0-9a-fA-F]+)\}', icons)})
for name, fill, wght in [("ShardIcons", 0, 400), ("ShardIconsFill", 1, 500)]:
    f = instancer.instantiateVariableFont(TTFont(src), {"FILL": fill, "wght": wght, "GRAD": 0, "opsz": 24})
    opts = subset.Options(); opts.layout_features = []; opts.name_IDs = ["*"]
    s = subset.Subsetter(opts); s.populate(unicodes=cps); s.subset(f)
    for rec in f["name"].names:
        if rec.nameID in (1, 3, 4, 6, 16, 21):
            rec.string = name
    out = os.path.join(root, "ui/fonts", name + ".ttf")
    f.save(out)
    print(f"{out}: {len(cps)} icons")
