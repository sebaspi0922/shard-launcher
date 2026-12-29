#!/usr/bin/env python3
"""Texts that the languages of ui/i18n still lack, with their English text.

  tools/translations.py        what each language lacks, as lines to copy into its
                               app_<language>.arb and translate, and what it has too many of.
                               Exit 1 if there is anything: a release needs all of them.
  tools/translations.py --ci   one warning per language in a pull request, and exit 0

Meanwhile the app shows the English text. If you change what a text says, delete its key
in the languages you don't write, and it will be listed here. Standard library only.
"""
import json
import sys
from pathlib import Path

I18N = Path(__file__).resolve().parent.parent / "ui" / "i18n"


def texts(path):
    arb = json.loads(path.read_text(encoding="utf-8"))
    return {k: v for k, v in arb.items() if not k.startswith("@")}


def main():
    english = texts(I18N / "app_en.arb")
    pending = False
    for path in sorted(I18N.glob("app_*.arb")):
        own = texts(path)
        missing = {k: v for k, v in english.items() if k not in own}
        extra = [k for k in own if k not in english]
        if not missing and not extra:
            continue
        pending = True
        if "--ci" in sys.argv[1:]:
            print(f"::warning file=ui/i18n/{path.name}::{len(missing)} texts to translate and "
                  f"{len(extra)} to delete before the next release: tools/translations.py lists them")
            continue
        print(f"{path.name}: {len(missing)} to translate, {len(extra)} to delete")
        for key, text in missing.items():
            print(f"  {json.dumps(key)}: {json.dumps(text, ensure_ascii=False)},")
        for key in extra:
            print(f"  delete {json.dumps(key)}")
    return int(pending and "--ci" not in sys.argv[1:])


if __name__ == "__main__":
    sys.exit(main())
