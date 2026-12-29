"""Makes the databases of this folder, with SQLite itself and Modrinth App's own migrations.

    git clone --depth 1 https://github.com/modrinth/code   # 40db6f53 (2026-12-21) the last time
    python3 make.py code/packages/app-lib/migrations

Nobody's data: the instances are made up and the accounts are a sentinel that must never come out.

- instances.db + instances.db-wal: the tables since June 2026, as the app leaves them while it is
  open: the last changes are only in the -wal.
- profiles.db: the tables until June 2026, all in the database. Its `custom_dir` is 400 `@`, so a
  test can write a path over it.
- tree.db: not the app's. Small pages, for trees of several levels and rows of several pages.
"""

import json
import shutil
import sqlite3
import sys
from pathlib import Path

HERE = Path(__file__).parent
MIGRATIONS = sorted(Path(sys.argv[1]).glob("*.sql"))
SENTINEL = "SENTINEL_TOKEN_DO_NOT_COPY"
KEEP = {
    "settings", "minecraft_users", "modrinth_users", "profiles", "instances",
    "instance_content_sets", "instance_launch_overrides", "instance_quarantines",
}
ICON = "/home/player/.local/share/ModrinthApp/caches/icons/0a1b.png"
LONG = "-Dshard.long=" + "x" * 9000


def database(name, before):
    for old in HERE.glob(name + "*"):
        old.unlink()
    db = sqlite3.connect(HERE / name, isolation_level=None)
    for migration in MIGRATIONS:
        if migration.name < before:
            db.executescript(migration.read_text())
    # The rest of the tables would only take up room.
    db.execute("PRAGMA foreign_keys = OFF")
    tables = db.execute("SELECT name FROM sqlite_master WHERE type = 'table'").fetchall()
    for (table,) in tables:
        if table not in KEEP and not table.startswith("sqlite_"):
            db.execute(f'DROP TABLE "{table}"')
    db.execute(
        "INSERT INTO minecraft_users VALUES ('u', 1, 'Player', ?, ?, 0)", (SENTINEL, SENTINEL)
    )
    db.execute("INSERT INTO modrinth_users VALUES ('u', 1, ?, 0)", (SENTINEL,))
    db.execute("VACUUM")
    db.execute("PRAGMA journal_mode = WAL")
    return db


def instance(db, n, path, name, stage, mc, loader, version, played=None, time=(0, 0), icon=None):
    db.execute(
        "INSERT INTO instances VALUES (?, ?, ?, ?, 'none', 'release', ?, ?, 0, 0, ?, ?, ?)",
        (f"i{n}", path, f"s{n}", stage, name, icon, played, *time),
    )
    db.execute(
        "INSERT INTO instance_content_sets VALUES"
        " (?, ?, 'Default', 'local', 'available', ?, NULL, ?, ?, 0, 0)",
        (f"s{n}", f"i{n}", mc, loader, version),
    )


db = database("instances.db", "9999")
instance(db, 1, "Fabulous", "Old name", "installed", "1.21.1", "fabric", "0.16.9", icon=ICON)
overrides = {
    "extra_launch_args": ["-Xmx3G", "-XX:+UseZGC", '-Dname="a \\ ñ"', LONG],
    "custom_env_vars": [["GAMEMODE", "1"]],
    "memory": {"maximum": 6144},
    "force_fullscreen": True,
    "game_resolution": [1280, 720],
    "hooks": {"pre_launch": "", "wrapper": "gamemoderun", "post_exit": ""},
}
db.execute(
    "INSERT INTO instance_launch_overrides VALUES ('i1', jsonb(?))",
    (json.dumps(overrides, ensure_ascii=False),),
)
instance(db, 2, "Vanilla", "Vanilla", "installed", "1.20.1", "vanilla", None)
instance(db, 3, "Half", "Half", "pack_installing", "1.20.1", "forge", "47.2.0")
instance(db, 4, "Unsafe", "Unsafe", "installed", "1.20.1", "forge", "47.2.0")
db.execute("INSERT INTO instance_quarantines VALUES ('i4')")
instance(db, 5, "../outside", "Escape", "installed", "1.20.1", "vanilla", None)
instance(db, 6, "Gone", "Gone", "installed", "1.20.1", "vanilla", None)
db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
db.execute("PRAGMA wal_autocheckpoint = 0")
db.execute(
    "UPDATE instances SET name = 'Fabulous ñ', last_played = 1796000000,"
    " submitted_time_played = 3600, recent_time_played = 120 WHERE id = 'i1'"
)
instance(db, 7, "Neo", "Neo", "installed", "1.21.1", "neoforge", "latest", time=(-5, 7))
# Closing it would write the -wal into the database.
for name in ["instances.db", "instances.db-wal"]:
    shutil.copy(HERE / name, HERE / (name + ".copy"))
db.close()
for name in ["instances.db", "instances.db-wal"]:
    (HERE / (name + ".copy")).replace(HERE / name)

db = database("profiles.db", "20260611")
db.execute("UPDATE settings SET custom_dir = ?", ("@" * 400,))
db.execute(
    "INSERT INTO profiles (path, install_stage, name, game_version, mod_loader,"
    " mod_loader_version, groups, created, modified, last_played, submitted_time_played,"
    " recent_time_played, override_extra_launch_args, override_custom_env_vars,"
    " override_mc_memory_max, override_mc_game_resolution_x, override_mc_game_resolution_y,"
    " override_mc_force_fullscreen) VALUES ('Old Pack', 'installed', 'Old Pack', '1.20.1',"
    " 'quilt', '0.26.0', jsonb('[]'), 0, 0, 1700000000, 50, 10, jsonb('[\"-Da=1\"]'), jsonb('[]'),"
    " 4096, 1920, 1080, 0)"
)
db.close()

(HERE / "tree.db").unlink(missing_ok=True)
db = sqlite3.connect(HERE / "tree.db", isolation_level=None)
db.execute("PRAGMA page_size = 512")
db.execute(
    'CREATE TABLE "t" (n INT, -- a comment, with a comma\n'
    " [odd name] TEXT DEFAULT 'a,)b', big NUMERIC(10, 2), r REAL, b BLOB, CHECK (n >= 0))"
)
db.execute("BEGIN")
for n in range(120):
    big = (-1) ** n * 3 ** (n % 40)
    row = (n, "é" * (n * 7 % 900), big, n / 4 + 0.1, bytes([n % 256]) * (n % 9))
    db.execute("INSERT INTO t VALUES (?, ?, ?, ?, ?)", row)
db.execute("ALTER TABLE t ADD COLUMN later TEXT DEFAULT 'x'")
db.execute("INSERT INTO t VALUES (120, 'last', 0, 1.5, NULL, 'here')")
db.execute("COMMIT")
db.close()
