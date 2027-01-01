"""Each fault which once hid a gap is found."""
import copy
import unittest

from answers import contradicted, listed, moved

GUI = "forked_from"
LIST = {
    "decisions": {"swarms": {"what": "Not built."}},
    "requests": {
        "GET /api/info": {"answer": "real"},
        "GET /api/watches": {"answer": "gap", "note": "Children are not shown."},
        "GET /api/swarm": {"answer": "refused", "decision": "swarms"},
        "POST /api/fork": {"answer": "real", "shown": "route"},
    },
    "messages": {}, "update_kinds": {},
    "session_fields": {"title": {"answer": "real"}, "forked_from": {"answer": "real", "shown": "code"}},
}
NO = {"status": 409, "text": "This action is unavailable for new sessions.", "bare": False, "asked": False}
OK = {"status": 200, "text": "", "bare": False, "asked": True}
SEEN = {
    "requests": {"GET /api/info": OK, "GET /api/watches": NO, "GET /api/swarm": NO,
                 "POST /api/fork": {"status": 409, "text": "Invalid fork.", "bare": False, "asked": True}},
    "messages": [], "update_kinds": [], "session_fields": ["title"],
}


class Answers(unittest.TestCase):
    def setUp(self):
        self.list, self.seen = copy.deepcopy(LIST), copy.deepcopy(SEEN)

    def faults(self):
        names = {part: set(LIST[part]) for part in LIST if part != "decisions"}
        return [*moved(self.list, names), *listed(self.list, GUI), *contradicted(self.list, self.seen)]

    def expect(self, text):
        faults = self.faults()
        self.assertEqual(len(faults), 1, faults)
        self.assertIn(text, faults[0])

    def test_a_true_list_passes(self):
        self.assertEqual(self.faults(), [])

    def test_a_refusal_nobody_decided(self):
        self.seen["requests"]["GET /api/info"] = NO
        self.expect("GET /api/info is refused (409) without a decision")

    def test_a_specific_action_that_falls_back_to_the_general_refusal(self):
        self.seen["requests"]["POST /api/fork"] = NO
        self.expect("POST /api/fork is refused")

    def test_an_action_that_is_not_found_or_breaks(self):
        for status in (404, 500):
            self.seen["requests"]["POST /api/fork"] = {**NO, "status": status, "text": ""}
            self.expect(f"POST /api/fork fails with {status}")

    def test_the_one_expected_not_found(self):
        self.list["requests"]["POST /api/fork"]["expect"] = "404 No such session."
        self.expect("fails with 409 Invalid fork.")
        self.seen["requests"]["POST /api/fork"].update(status=404, text="No such session.")
        self.assertEqual(self.faults(), [])

    def test_an_empty_list_the_page_made_up(self):
        self.seen["requests"]["GET /api/info"] = {**OK, "bare": True, "asked": False}
        self.expect("GET /api/info is made up")

    def test_a_request_without_an_answer(self):
        del self.list["requests"]["GET /api/watches"]
        self.expect("no answer for GET /api/watches")

    def test_a_refusal_without_its_decision(self):
        self.list["requests"]["GET /api/watches"] = {"answer": "refused", "decision": "because"}
        self.expect("names an unknown decision")
        del self.list["requests"]["GET /api/watches"]["decision"]
        self.expect("refused without a decision")

    def test_a_decision_for_many_things_needs_its_reason_each_time(self):
        self.list["decisions"]["swarms"]["each"] = True
        self.expect("refused without its own reason")
        self.list["requests"]["GET /api/swarm"]["note"] = "A swarm."
        self.assertEqual(self.faults(), [])

    def test_a_gap_can_be_decided_and_still_says_what_is_missing(self):
        gap = self.list["requests"]["GET /api/watches"]
        gap["decision"] = "swarms"
        self.assertEqual(self.faults(), [])
        del gap["note"]
        self.expect("does not say what is missing")

    def test_a_closed_gap(self):
        self.seen["requests"]["GET /api/watches"] = OK
        self.expect("is a gap in the list, but answers 200")

    def test_a_field_that_no_longer_arrives(self):
        self.seen["session_fields"] = []
        self.expect("title is called real and did not arrive")

    def test_a_field_the_adapter_never_names(self):
        self.list["session_fields"]["forked_from"]["shown"] = "code"
        self.assertIn("the adapter never names it", [*listed(self.list, "")][0])


if __name__ == "__main__":
    unittest.main()
