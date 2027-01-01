import json
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import Mock, patch

import page
import service


class Owner(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.object(page, "worker_proof", return_value="fixture"))
        for mod, name in ((page, "remote"), (service, "remote"), (service, "asked")):
            self.enterContext(patch.object(mod, name, side_effect=AssertionError("unexpected host call")))

    def test_actions_during_check(self):
        from kit.counts import sessions
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        tables = ("service_begin", "service_end", "service_ops")
        for table in ("service_sessions", *tables):
            db.execute(f"CREATE TABLE {table}(session, title, state)")
            db.execute(f"INSERT INTO {table} VALUES('a','first','active')")
        db.execute("CREATE TABLE service_tree_names(name)")
        before = sessions(db)
        db.commit()
        erase = [f"DELETE FROM {table}" for table in ("service_sessions", *tables)]
        removed = [*erase, "INSERT INTO service_tree_names VALUES('a')"]
        # Projection of each action onto the tables observed by the check.
        actions = {
            "owner deletes": removed, "automatic emptying": removed,
            "archive": ["UPDATE service_sessions SET state='archive'"],
            "trash": ["UPDATE service_sessions SET state='trash'"],
            "restore": ["UPDATE service_sessions SET state='active'"],
            "rename": ["UPDATE service_sessions SET title='second'"],
            "new session": ["INSERT INTO service_sessions VALUES('b','new','active')"],
            "draft": ["INSERT INTO service_ops(session) VALUES('a')"],
            "approval answered": ["INSERT INTO service_end(session) VALUES('a')"],
            "sign-in": [], "settings": [],
            "lost row": ["DELETE FROM service_begin","INSERT INTO service_tree_names VALUES('a')"],
            "unexplained disappearance": erase,
        }
        with tempfile.TemporaryDirectory() as tmp:
            for file in ("index.html","sw.js"):
                (Path(tmp)/file).write_bytes(b"ok")
            health = json.dumps(dict(blocked=False,machine_away_since_ms={"first":None}))
            def run(cmd, **kwargs):
                return Mock(returncode=0,stdout=health if cmd[-1].endswith("healthz") else b"ok")
            for action, changes in actions.items():
                for rolling in (True,False):
                    with self.subTest(action=action, rolling=rolling), patch.object(page,"back") as back, \
                            patch.object(page.subprocess,"run",run), patch.object(page,"counts",lambda:sessions(db)), \
                            patch.object(page,"asked",lambda _:""):
                        for sql in changes:
                            db.execute(sql)
                        if action in ("lost row","unexplained disappearance"):
                            with self.assertRaises(SystemExit):
                                page.check_or_back(Path(tmp),before,rolling=rolling)
                            self.assertEqual(back.call_count,int(not rolling))
                        else:
                            page.check_or_back(Path(tmp),before,rolling=rolling)
                            back.assert_not_called()
                        db.rollback()

    def test_rolling_exception_never_uses_ordinary_return(self):
        with patch.object(page,"healthy",side_effect=ValueError), patch.object(page,"back") as back:
            with self.assertRaises(SystemExit):
                page.check_or_back(None,{},rolling=True)
            back.assert_not_called()

    def test_switches_survive_service_and_page(self):
        names = ["agent_create","delete_permanently","empty_trash"]
        old = {"kind":"service","added":names}
        new = service.next_state({"kind":"page","under":old},commit="34")
        self.assertFalse(new.get("added"))
        config = dict.fromkeys(names+["trash"],True)
        def setting(name, change, *args, **kwargs):
            result = change(config)
            config.clear()
            config.update(result)
        with patch.object(page,"released",return_value={"kind":"page","under":new}), \
                patch.object(page,"remember"), patch.object(service,"setting",setting):
            with self.assertRaises(SystemExit):
                service.turn_off(["trash"])
            for name in names:
                service.turn_off([name])
            self.assertEqual(config, {"trash":True})

    def test_back_keeps_deletion(self):
        config = dict(page="/p",plugins=[],trash=True,agent_create=True,empty_trash=True,delete_permanently=True)
        for added in (["agent_create","delete_permanently","empty_trash"],[]):
            with patch.multiple(service,current=lambda:"n",live_config=lambda:config,manifest=lambda _:{"service":"s"},
                                remote=lambda _, stdin=None:(1,"") if "test -e" in _ else (0,""),put=Mock()) as _, patch.object(page,"remember"), patch.object(page,"released",return_value={"kind":"service"}):
                service.back(dict(kind="service",old="o",new="n",before="rev",added=added))
                self.assertEqual(service.put.call_args.args[0],{k:v for k,v in config.items() if k not in added or k=="delete_permanently"})
