"""Guest runner. Require the named red control, not just a failing process."""
import subprocess
import sys
sys.path.insert(0, "/etc")
import endpoint

endpoint.isolated()


def test(binary, case, failure=None):
    result = subprocess.run(["/etc/" + binary, "--exact", case, "--nocapture"],
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                            timeout=20, text=True)
    print(result.stdout, flush=True)
    assert "running 1 test" in result.stdout
    if failure:
        assert result.returncode == 101 and failure in result.stdout
    else:
        assert result.returncode == 0 and "1 passed" in result.stdout


prefix = "join::provider::offline::"
test("service_tests", prefix + "guest_unset_mutant", "assertion failed: Joined::permits_launch")
test("service_tests", prefix + "guest_boundary")
test("rules", "guest_default_empty_mutant", "missing holds")
test("rules", "guest_missing_fields")
test("rules", "guest_other_budget_mutant", "automatic turn allowed")
test("rules", "guest_automatic_budget")
test("rules", "guest_wrong_key_mutant", "hold missed target")
test("rules", "guest_scoped_hold")
for case in ("freshness_starts_at_ping_and_boundaries_are_exclusive",
             "retirement_is_final_and_a_missing_policy_fails_closed",
             "permission_is_specific_to_vendor_policy_and_address",
             "connection_address_cannot_switch_between_vendor_pins"):
    test("machine_floor", "tests::" + case)
for case in ("after_a_release_the_sessions_take_turns",
             "a_restart_and_a_connection_begin_the_turns_again",
             "a_crash_loop_starts_nothing_but_what_a_person_does_once",
             "planned_restarts_are_no_loop_and_a_reboot_hides_none",
             "what_is_not_known_is_not_allowed"):
    test("rules", case)
if sys.argv[1] == "signals":
    test("service_tests", prefix + "guest_signals")
if sys.argv[1] == "agent":
    import os
    os.environ["SESSION_FIXTURE"] = "/etc/session-fixture"
    test("service_tests", "join::provider::intake::guest_agent")
