#!/usr/bin/env python3
"""Marks ~20 % of the doctor corpus cases as `reservado` (holdout).

The split comes only from the hash of each folder name, so it does not depend on
what the doctor says. Reserved cases are not looked at when tuning rules.
Run after adding cases: `python3 -I tools/doctor-corpus/reservar.py`.
"""

import hashlib
import json
import math
from pathlib import Path

CORPUS = Path(__file__).resolve().parent.parent.parent / "core" / "tests" / "doctor_corpus"

names = sorted(p.name for p in CORPUS.iterdir() if p.is_dir())
cut = math.ceil(len(names) * 0.2)
reserved = set(sorted(names, key=lambda n: hashlib.sha256(n.encode()).hexdigest())[:cut])
for n in names:
    path = CORPUS / n / "esperado.json"
    data = json.loads(path.read_text())
    data["reservado"] = n in reserved
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")
print(f"{len(reserved)} of {len(names)} cases reserved")
