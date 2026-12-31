"""Exercise the local nightly policy without touching the real installation."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import nightly_mac as n


class Nightly(unittest.TestCase):
    def test_ci_gate(self):
        for runs, ok in [
            ([], False),
            ([dict(head_sha="old", conclusion="success")], False),
            ([dict(head_sha="main", conclusion="failure")], False),
            ([dict(head_sha="main", conclusion=None)], False),
            ([dict(head_sha="main", conclusion="success")], True),
        ]:
            results = ["https://github.com/" + n.REPO, "", "main", "main",
                       json.dumps(dict(workflow_runs=runs))]
            with patch.object(n, "run", side_effect=results):
                if ok:
                    self.assertEqual(n.verified_main(), "main")
                else:
                    with self.assertRaises(RuntimeError):
                        n.verified_main()

    def policy(self, mode, *, live="old", limits=(8, 11), accept=(),
               idle=True, latest="new", old_version=None):
        ver = n.re.search(r'^version = "([\d.]+)"', Path("Cargo.toml").read_text(), n.re.M)[1]
        old = ("old", old_version or ver, live)
        new = ("new", ver, "new")
        with tempfile.TemporaryDirectory() as tmp, patch.multiple(
                n, STATE=Path(tmp), LIVE=Path(tmp) / "live",
                **{key: unittest.mock.DEFAULT for key in (
                    "run", "clean", "inspect", "verified_main", "formats", "build",
                    "idle", "exchange")}) as mock:
            mock["run"].return_value = "new"
            mock["inspect"].side_effect = [old, old, new, new]
            mock["verified_main"].side_effect = ["new", latest]
            mock["formats"].side_effect = [limits, (8, 11)]
            mock["idle"].return_value = idle
            try:
                n.nightly(mode, accept)
            except RuntimeError:
                mock["exchange"].assert_not_called()
                raise
            return mock["exchange"].call_count

    def test_refusals(self):
        for mode, args in [
            ("update", dict(live=None)),
            ("update", dict(limits=(8, 9))),
            ("enable", dict(accept=(8, 9))),
            ("enable", dict(limits=(8, 12), accept=(8, 11))),
            ("update", dict(latest="moved")),
            ("update", dict(old_version="999.0.0")),
        ]:
            with self.subTest(args=args), self.assertRaises(RuntimeError):
                self.policy(mode, **args)

    def test_swap_only_when_opted_in_and_idle(self):
        self.assertEqual(self.policy("stage"), 0)
        self.assertEqual(self.policy("update", idle=False), 0)
        self.assertEqual(self.policy("enable", live=None, accept=(8, 11)), 1)
        self.assertEqual(self.policy("update"), 1)

    @unittest.skipUnless(sys.platform == "darwin", "Darwin renamex_np")
    def test_atomic_swap_and_restore(self):
        with tempfile.TemporaryDirectory() as tmp:
            a, b = Path(tmp) / "live", Path(tmp) / "staged"
            a.mkdir()
            b.mkdir()
            (a / "old").touch()
            (b / "new").touch()
            n.exchange(a, b)
            self.assertTrue((a / "new").exists() and (b / "old").exists())
            n.exchange(a, b)
            self.assertTrue((a / "old").exists() and (b / "new").exists())


if __name__ == "__main__":
    unittest.main()
