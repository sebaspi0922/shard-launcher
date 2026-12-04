"""Resumen de tools/medir-renderers/medir.sh: p50/p95 por tamaño y renderer.

scroll.draw: duración de cada render durante el scroll (con GL incluye la
espera del swap, así que no es solo costo de dibujo); scroll.interval: tiempo
entre frames; pages.first_draw: primer render tras cambiar de página;
pages.callback_to_first_draw_end: del cambio de ruta al fin de ese render.
"""
import re, sys, statistics as st
from collections import defaultdict, Counter
from pathlib import Path


def pct(v, p):
    o = sorted(v)
    return o[(p * len(v) + 99) // 100 - 1]


def report(v):
    if not v:
        return 'n=0'
    return f'n={len(v)} p50={st.median(v)/1000:.2f} p95={pct(v, 95)/1000:.2f} ms'


all_values = defaultdict(list)
mem = defaultdict(list)
for log in sorted(Path(sys.argv[1]).glob('*-*-*.log')):
    size, backend, _ = log.stem.split('-')
    text = log.read_text()
    phases = {k: int(v) for k, v in re.findall(r'SHARD_PHASE (\w+) (\d+)', text)}
    end = re.search(r'SHARD_BENCH_END size=(\S+) scale=(\S+) vmhwm_kb=(\d+)', text)
    assert end and len(phases) == 4, (log, phases)
    frames = [(int(t), int(d)) for t, d in re.findall(r'SHARD_FRAME unix_us=(\d+) draw_us=(\d+)', text)]
    routes = [(int(t), r) for t, r in re.findall(r'SHARD_ROUTE unix_us=(\d+) route=(\w+)', text)
              if phases['pages_start'] <= int(t) < phases['pages_end']]
    scroll = [(t, d) for t, d in frames if phases['scroll_start'] <= t - d < phases['scroll_end']]
    page = [next(((t, d) for t, d in frames if t - d >= route and t < route + 250_000), None) for route, _ in routes]
    assert Counter(r for _, r in routes) == {'Home': 12, 'Instances': 12}, (log, routes)
    assert all(x is not None for x in page), (log, page)
    first = next(l for l in text.splitlines() if l.startswith('SHARD_FIRST_FRAME '))
    assert ('software' in first) == (backend == 'software'), (log, first)
    assert len(scroll) >= 30, (log, len(scroll))
    metrics = {
        'scroll.draw': [d for _, d in scroll],
        'scroll.interval': [b[0] - a[0] for a, b in zip(scroll, scroll[1:])],
        'pages.first_draw': [d for _, d in page],
        'pages.callback_to_first_draw_end': [r[0] - c[0] for c, r in zip(routes, page)],
    }
    print(log.stem, f'[{end.group(1)} x{end.group(2)} hwm={int(end.group(3))//1024}MB]',
          *(f'{k} [{report(v)}]' for k, v in metrics.items()))
    for name, values in metrics.items():
        all_values[size, backend, name].extend(values)
        all_values['ambos', backend, name].extend(values)
    mem[size, backend].append(int(end.group(3)) // 1024)
print('\nAgregado:')
for key, values in sorted(all_values.items()):
    print(*key, report(values))
print('\nVmHWM (MB, mediana):')
for key, v in sorted(mem.items()):
    print(*key, st.median(v))
