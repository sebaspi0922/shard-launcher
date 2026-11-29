#!/usr/bin/env python3
"""Marca como `reservado` (holdout) el ~20 % de los casos del corpus del doctor.

El reparto sale solo del hash del nombre de cada carpeta, así que no depende de
lo que diga el doctor. Los casos reservados no se miran al ajustar reglas.
Correr después de añadir casos: `python3 -I tools/doctor-corpus/reservar.py`.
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
print(f"{len(reserved)} de {len(names)} casos reservados")
