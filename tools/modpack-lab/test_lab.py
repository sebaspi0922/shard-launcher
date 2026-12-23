#!/usr/bin/env python3
"""Tests of the modpack lab: `python3 -m unittest discover -s tools/modpack-lab`."""
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lab  # noqa: E402
from mirror import World, sha1, zip_bytes  # noqa: E402

URL = "https://cdn.modrinth.com/data/a/versions/1/a.jar"
FORGE = ("1.7.10", "forge", "10.13.4.1614")


def index(**changes) -> dict:
    file = {"path": "mods/a.jar", "hashes": {"sha1": sha1(b"a"), "sha512": "x"}, "downloads": [URL], "fileSize": 1}
    return {"formatVersion": 1, "game": "minecraft", "files": [file],
            "dependencies": {"minecraft": "1.20.1", "fabric-loader": "0.16.0"}, **changes}


class WhoseFault(unittest.TestCase):
    def blame(self, message="", kind="invalid_input", stage="files", game=FORGE, pack=None, **answers):
        never = mock.Mock(side_effect=AssertionError("it must not ask"))
        return lab.blame({"kind": kind, "message": message}, stage, pack or index(),
                         game, **{"published": never, "available": never, **answers})[0]

    def test_a_file(self):
        for there, verdict in [(True, "shard"), (False, "pack"), (None, "internet")]:
            got = self.blame(f"{URL}: expected x", "hash_mismatch", available=lambda f, there=there: there)
            self.assertEqual(got, verdict)

    def test_the_file_of_the_error_and_not_one_with_a_shorter_url(self):
        pack = index()
        pack["files"].append({**pack["files"][0], "path": "mods/b.jar", "downloads": [URL + ".b"]})
        got = lab.blame({"kind": "hash_mismatch", "message": f"downloaded from {URL}.b does not match"}, "files",
                        pack, FORGE, available=lambda f: True)
        self.assertEqual(got[0], "shard")
        self.assertIn("mods/b.jar", got[1])

    def test_two_files_with_the_same_url(self):
        pack = index()
        pack["files"].append({**pack["files"][0], "path": "mods/b.jar", "fileSize": 7})
        pack["files"].append({**pack["files"][0], "path": "mods/server.jar", "env": {"client": "unsupported"}})
        for expected, path in [("7 bytes", "mods/b.jar"), ("1 bytes", "mods/a.jar"), (sha1(b"a"), "mods/a.jar")]:
            got = lab.blame({"kind": "hash_mismatch", "message": f"downloaded from {URL} does not match (expected {expected}, got 2 bytes)"},
                            "files", pack, FORGE, available=lambda f: True)
            self.assertIn(path, got[1])

    def test_another_url_with_the_right_file_is_not_a_wrong_size(self):
        pack = index()
        pack["files"][0]["downloads"].append(URL + "?mirror")
        message = f"the file downloaded from {URL} does not match (expected 1 bytes, got 500 bytes)"
        got = lab.blame({"kind": "hash_mismatch", "message": message}, "files", pack, FORGE,
                        available=lambda f: URL + "?mirror" in f["downloads"])
        self.assertEqual(got[0], "shard")
        self.assertNotIn("size", got[1])

    def test_a_file_rejected_only_for_its_size(self):
        message = f"the file downloaded from {URL} does not match (expected 17468 bytes, got 16312 bytes)"
        error = {"kind": "hash_mismatch", "message": message}
        got = lab.blame(error, "files", index(), FORGE, available=lambda f: True)
        self.assertEqual(got, ("shard", "mods/a.jar: rejected only for its size (expected 17468 bytes, got 16312 bytes), "
                                        "its hash matches"))
        self.assertEqual(lab.blame(error, "files", index(), FORGE, available=lambda f: False)[0], "pack")

    def test_a_loader(self):
        for there, verdict in [(True, "shard"), (False, "pack"), (None, "unclear")]:
            self.assertEqual(self.blame("Forge x is not for y", published=lambda g, there=there: there), verdict)

    def test_a_broken_index_is_the_pack(self):
        two = index(dependencies={"minecraft": "1.20.1", "forge": "47.0.0", "neoforge": "47.1.0"})
        self.assertEqual(self.blame(pack=two), "pack")

    def test_the_network(self):
        self.assertEqual(self.blame("dns", "network", "game"), "internet")

    def test_anything_else_is_shard(self):
        self.assertEqual(self.blame("no such file", "io", "game"), "shard")


class Versions(unittest.TestCase):
    def test_core_version(self):
        for mc, declared, core in [
            ("1.7.10", "10.13.4.1614-1.7.10", "10.13.4.1614"), ("1.7.10", "1.7.10-10.13.4.1614-1.7.10", "10.13.4.1614"),
            ("1.20.1", "1.20.1-47.1.106", "47.1.106"), ("1.21.1", "21.1.77", "21.1.77"), ("1.21.1", "21.1.0-beta", "21.1.0-beta"),
        ]:
            self.assertEqual(lab.core_version(mc, declared), core)

    def test_same_version(self):
        self.assertTrue(lab.same_version("47.4.1", "1.20.1-forge-47.4.1"))
        self.assertTrue(lab.same_version("10.13.4.1614", "1.7.10-Forge10.13.4.1614-1.7.10"))
        self.assertFalse(lab.same_version("47.4.1", "1.20.1-forge-47.4.10"))

    def test_published_with_a_branch(self):
        xml = b"<version>1.7.10-10.13.4.1614-1.7.10</version><version>1.20.1-47.4.10</version>"
        answer = mock.MagicMock()
        answer.__enter__.return_value.read.return_value = xml
        with mock.patch.object(lab, "get", return_value=answer):
            self.assertTrue(lab.loader_published(FORGE))
            self.assertTrue(lab.loader_published(("1.20.1", "forge", "1.20.1-47.4.10")))
            self.assertFalse(lab.loader_published(("1.20.1", "forge", "47.4.1")))


class Disk(unittest.TestCase):
    def test_what_is_missing_wrong_or_should_not_be_there(self):
        with tempfile.TemporaryDirectory() as tmp:
            game, pack = Path(tmp) / "game", Path(tmp) / "p.mrpack"
            data = index()
            data["files"].append({"path": "mods/server.jar", "env": {"client": "unsupported"},
                                  "hashes": {"sha1": sha1(b"s"), "sha512": "x"}, "downloads": [URL]})
            pack.write_bytes(zip_bytes({
                "modrinth.index.json": json.dumps(data), "overrides/a.txt": b"1", "client-overrides/a.txt": b"2",
                "server-overrides/server.properties": b"s",
            }))
            for name, body in {"mods/a.jar": b"a", "a.txt": b"2"}.items():
                (game / name).parent.mkdir(parents=True, exist_ok=True)
                (game / name).write_bytes(body)

            def problems():
                return lab.disk_problems(game, lab.read_index(pack), *lab.overrides_of(pack))

            self.assertEqual(problems(), [])
            (game / "a.txt").write_bytes(b"1")
            (game / "mods/a.jar").unlink()
            (game / "mods/server.jar").write_bytes(b"s")
            (game / "server.properties").write_bytes(b"s")
            self.assertEqual(problems(), ["missing: mods/a.jar", "wrong content: a.txt",
                                          "only for the server: mods/server.jar", "only for the server: server.properties"])


class Report(unittest.TestCase):
    def test_the_error_is_the_one_that_the_reason_explains(self):
        """With several bad files, each attempt can stop at another one."""
        data = index()
        data["files"].append({**data["files"][0], "path": "mods/b.jar", "downloads": [URL + ".b"]})
        errors = [{"kind": "hash_mismatch", "message": f"downloaded from {u} does not match (expected 1 bytes, got 2 bytes)"}
                  for u in (URL, URL, URL + ".b")]
        probes = [{"stages": [{"name": "files", "ok": False, "error": e}]} for e in errors]
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)

            def fetch(url, dest):
                body = zip_bytes({"modrinth.index.json": json.dumps(data)}) if dest.name == "pack.mrpack" else b"a"
                dest.write_bytes(body)
                return {"size": len(body), "sha1": sha1(body)}

            args = mock.Mock(max_disk_gb=100, jobs=1, connections=1, retry_wait=0)
            with mock.patch.object(lab, "fetch", fetch), mock.patch.object(lab, "run_probe", side_effect=probes):
                got = lab.check(args, tmp / "data", {"slug": "x", "url": "https://x/p.mrpack"}, tmp)
        self.assertIn("mods/b.jar", got["reason"])
        self.assertIn(URL + ".b", got["error"]["message"])

    def test_the_java_that_the_game_asks_for(self):
        def java(chosen, wanted):
            return lab.table([{"slug": "x", "verdict": "ok", "java": chosen, "java_wanted": wanted}]).splitlines()[-1]
        self.assertIn("| 25 (asks for 17) |", java(25, 17))
        self.assertIn("| 17 |", java(17, 17))


class Choosing(unittest.TestCase):
    def test_the_quotas_add_up(self):
        self.assertEqual(sum(n for _, _, n in lab.QUOTAS), 100)

    def test_pin_prefers_the_newest_release_with_an_mrpack(self):
        def version(name, kind, date, filename="p.mrpack"):
            return {"id": name, "version_number": name, "version_type": kind, "date_published": date, "game_versions": ["1.20.1"],
                    "files": [{"filename": filename, "primary": True, "url": URL, "size": 1, "hashes": {"sha1": "a", "sha512": "b"}}]}
        found = [version("beta", "beta", "4"), version("zip", "release", "3", "server.zip"), version("new", "release", "2"), version("old", "release", "1")]
        with mock.patch.object(lab, "get_json", return_value=found):
            got = lab.pin({"project_id": "x", "slug": "x", "title": "x", "downloads": 1}, "fabric", ["1.20.1"])
        self.assertEqual(got["version_id"], "new")

    def test_shortlist_has_variety_and_no_failures(self):
        def result(slug, loader, mc, downloads, verdict="ok"):
            return {"slug": slug, "loader": loader, "minecraft": mc, "downloads": downloads, "verdict": verdict}
        results = [result("a", "fabric", "1.20.1", 9), result("b", "fabric", "1.20.1", 8), result("c", "forge", "1.12.2", 1),
                   result("d", "forge", "1.20.1", 2, "review"), result("e", "quilt", "1.20.1", 99, "shard")]
        self.assertEqual([r["slug"] for r in lab.shortlist(results, 4)], ["d", "a", "c", "b"])


class Mirror(unittest.TestCase):
    def test_fails_first_and_then_answers(self):
        world = World()
        world.put(URL, b"a", fail_first=1)
        self.assertEqual([world.answer("cdn.modrinth.com", "/data/a/versions/1/a.jar")[0] for _ in range(2)], [503, 200])
        self.assertEqual(world.answer("cdn.modrinth.com", "/other")[0], 404)


if __name__ == "__main__":
    unittest.main()
