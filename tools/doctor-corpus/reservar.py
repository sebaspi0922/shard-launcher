#!/usr/bin/env python3
"""Marks part of a doctor corpus as `reservado` (holdout).

The split comes only from the hash of each folder name, so it does not depend on
what the doctor says. Reserved cases are not looked at when tuning rules.
Run after adding cases:

- `python3 -I tools/doctor-corpus/reservar.py` sets aside 20 % of `doctor_corpus`.
- `python3 -I tools/doctor-corpus/reservar.py doctor_real 0.5` splits the real
  corpus in two halves: tuning and final.
"""

import hashlib
import json
import math
import sys
from pathlib import Path

NAME = sys.argv[1] if len(sys.argv) > 1 else "doctor_corpus"
FRACTION = float(sys.argv[2]) if len(sys.argv) > 2 else 0.2
CORPUS = Path(__file__).resolve().parent.parent.parent / "core" / "tests" / NAME

names = sorted(p.name for p in CORPUS.iterdir() if p.is_dir())
cut = math.ceil(len(names) * FRACTION)
reserved = set(sorted(names, key=lambda n: hashlib.sha256(n.encode()).hexdigest())[:cut])
for n in names:
    path = CORPUS / n / "esperado.json"
    data = json.loads(path.read_text())
    data["reservado"] = n in reserved
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")
print(f"{len(reserved)} of {len(names)} cases reserved")
