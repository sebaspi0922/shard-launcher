"""Quita datos personales de logs de Minecraft antes de guardarlos en el corpus.

Reemplaza rutas de usuario, nombres de jugador, UUID, tokens, IP y correos.
El test `doctor_bench` comprueba que en el corpus no quede nada de esto.
"""

import re
import sys

_OCTET = r"(?:25[0-5]|2[0-4]\d|1?\d?\d)"
_IP = rf"{_OCTET}(?:\.{_OCTET}){{3}}"
_IP_CONTEXT = (
    rf"(?<=/){_IP}|{_IP}(?=:\d{{2,5}}\b)|(?i:(?<=ip[=: ])|(?<=host[=: ])|(?<=address[=: ])|(?<=to ))\s*{_IP}"
)

_RULES = [
    # Rutas de usuario en Linux, macOS y Windows (antes que el resto).
    (re.compile(r"/home/[^/\s\"':]+"), "/home/user"),
    (re.compile(r"/Users/[^/\s\"':]+"), "/Users/user"),
    (re.compile(r"(?i)([A-Z]:[\\/]+(?:Users|Documents and Settings)[\\/]+)[^\\/\s\"':]+"), r"\1user"),
    (re.compile(r"/root\b"), "/home/user"),
    # Tokens y sesiones.
    (re.compile(r"(?i)(--accessToken,?\s+|accessToken[=:]\s*|token[=:]\s*)[^\s,\]]+"), r"\1<token>"),
    (re.compile(r"\beyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-.]+"), "<token>"),
    # Los argumentos pueden ir separados por espacios o, en ModLauncher, por «, ».
    (re.compile(r"(?i)(--uuid,?\s+|--xuid,?\s+|--clientId,?\s+)[^\s,]+"), r"\1<id>"),
    # Nombre de jugador.
    (re.compile(r"(Setting user: )\S+"), r"\1Player"),
    (re.compile(r"(?i)(--username,?\s+)[^\s,]+"), r"\1Player"),
    (re.compile(r"(Player(?:Name)?[=:]\s*)\w+"), r"\1Player"),
    # UUID (con y sin guiones de 32 hex).
    (re.compile(r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b"),
     "00000000-0000-0000-0000-000000000000"),
    (re.compile(r"(?<![0-9a-fA-F])[0-9a-f]{32}(?![0-9a-fA-F])"), "0" * 32),
    # Correos e IP (v4 y v6 sencillas).
    # El dominio empieza por letra: así no toca «minecraft@1.21.1» de ModLauncher.
    (re.compile(r"[\w.+-]+@[A-Za-z][\w-]*(?:\.[\w-]+)*\.[A-Za-z]{2,}\b"), "user@example.com"),
    # Una IP se distingue de una versión («26.3.0.113») por el contexto: puerto,
    # «/» delante o palabras como ip/host/address.
    (re.compile(_IP_CONTEXT), "0.0.0.0"),
    # Nombre de equipo en hs_err / crash reports.
    (re.compile(r"(?im)^(Host: |\s*Host Name: |uname: Linux )\S+"), r"\1host"),
    # La zona horaria del hs_err dice dónde vive el usuario.
    (re.compile(r"(?m)^(Time: \w{3} \w{3} +\d+ [\d:]+ \d{4}) .*?( elapsed time)"), r"\1 UTC\2"),
]


def texto(s: str) -> str:
    for rx, rep in _RULES:
        s = rx.sub(rep, s)
    return s


if __name__ == "__main__":
    sys.stdout.write(texto(sys.stdin.read()))
