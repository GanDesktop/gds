"""RFC 8620 cannotCalculateChanges and interrupted reconstruction, independent of Stalwart's HTTP 400 case."""

import os
from pathlib import Path
import sqlite3
import tempfile
import unittest


class Changes(unittest.TestCase):
    def test_stale_state_then_failed_rebuild_preserves_prior_copy_and_uid(self):
        worker = {}
        base = Path(__file__).resolve().parents[1] / "src/features/transport/jmap"
        for filename in ["../object_cache.py", "session.py", "state.py"]:
            exec((base / filename).read_text(), worker)
        error = worker["JmapError"]

        class Peer:
            account = "account"
            limit = 2
            state = "state-1"
            ids = ["one"]
            fail = False

            def boxes(self):
                return {
                    "in": dict(
                        id="in",
                        name="Inbox",
                        role="inbox",
                        myRights={"mayReadItems": True},
                    )
                }

            def get(self, ids, _):
                if self.fail:
                    raise TimeoutError("intentional interruption")
                return [
                    dict(
                        id=i,
                        mailboxIds={"in": True},
                        keywords={},
                        size=40,
                        headers=[{"name": "Subject", "value": i}],
                        blobId=i,
                        receivedAt="2025-01-01T00:00:00Z",
                    )
                    for i in ids
                ]

            def call(self, method, **args):
                if method == "Email/get":
                    return {"state": self.state}
                if method == "Email/query":
                    start = args["position"]
                    return {
                        "ids": self.ids[start : start + args["limit"]],
                        "queryState": self.state,
                    }
                if method != "Email/changes":
                    raise AssertionError(method)
                if args["sinceState"] != self.state:
                    raise error("cannotCalculateChanges")
                return dict(
                    created=[],
                    updated=[],
                    destroyed=[],
                    hasMoreChanges=False,
                    newState=self.state,
                )

        with tempfile.TemporaryDirectory() as tmp:
            from unittest.mock import patch

            with patch.dict(os.environ, GDS_MAIL_JMAP_MIRROR=tmp + "/mirror.sqlite3"):
                peer = Peer()
                first = worker["Mirror"](peer)
                snap = first.project({"folder": "INBOX"})
                first.db.close()
                peer.state = "state-2"
                peer.ids = ["one", "two"]
                peer.fail = True
                interrupted = worker["Mirror"](peer)
                with self.assertRaises(TimeoutError):
                    interrupted.project({"folder": "INBOX"})
                interrupted.db.close()
                with sqlite3.connect(tmp + "/mirror.sqlite3") as db:
                    self.assertEqual(
                        db.execute("SELECT v FROM meta WHERE k='state'").fetchone(),
                        ("state-1",),
                    )
                    self.assertEqual(
                        db.execute("SELECT count(*) FROM members").fetchone(), (1,)
                    )
                peer.fail = False
                resumed = worker["Mirror"](peer)
                final = resumed.project({"folder": "INBOX"})
                self.assertEqual(final["epoch"], snap["epoch"])
                self.assertEqual(resumed.meta("syncMode"), "rebuild")
                self.assertEqual(
                    [h["uid"] for h in final["headers"]], [snap["headers"][0]["uid"], 2]
                )
                resumed.db.close()


if __name__ == "__main__":
    unittest.main()
