"""Exercise the steering fragment inserted by the rolling guest generator."""
import json
from pathlib import Path
from textwrap import dedent
import unittest
from unittest.mock import Mock


def chunk(text, message="msg_ROLLsteer0", kind="agent_message_chunk"):
    update = dict(sessionUpdate=kind, messageId=message, content=dict(text=text))
    return dict(frame=json.dumps(dict(frame=dict(event=dict(update=update)))))


class Steering(unittest.TestCase):
    def scenario(self, pages):
        # The provider has flushed. A target is already available even if
        # the first delta hasn't reached Codex yet.
        sent = []
        reads = []

        def request(path, data, **headers):
            if path == "/v1/transcript":
                reads.append(data["session"])
                return dict(events=pages[min(len(reads), len(pages)) - 1])
            self.assertEqual(path, "/v1/commands")
            return dict(summary=dict(steer=dict(prompt="p", target="t")))

        def post(command):
            sent.append((command["tag"], len(reads)))
            return dict(tag="accepted")

        def until(label, check, seconds=15):
            for _ in range(len(pages)):
                if value := check():
                    return value
            raise TimeoutError(label)

        fixture = Path(__file__).with_name("fixtures") / "steering"
        scope = dict(request=request, post=post, until=until, json=json,
                     begin=Mock(), say=Mock(), db=Mock(), Path=Mock(), time=Mock())
        try:
            exec(compile(dedent(fixture.read_text()), str(fixture), "exec"), scope)
        except TimeoutError:
            self.assertFalse(sent)
            raise
        return sent

    def test_wait_for_complete_assistant_message_before_steering(self):
        pages = [[], [chunk("begin-ROLLsteer0", "old")],
                 [chunk("begin-ROLLsteer0", kind="user_message_chunk")],
                 [chunk("begin-")], [chunk("begin-"), chunk("ROLLsteer0")]]
        self.assertEqual(self.scenario(pages), [("save_draft", 5), ("steer", 5)])

    def test_missing_reordered_or_duplicated_text_stops_the_walk(self):
        for page in ([], [chunk("ROLLsteer0"), chunk("begin-")],
                     [chunk("begin-ROLLsteer0")] * 2):
            with self.subTest(page=page), self.assertRaises(TimeoutError):
                self.scenario([page])
