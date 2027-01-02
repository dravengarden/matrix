"""Check the isolated worker source and provider build inputs before signing."""
import json
from pathlib import Path
from prepare import manifest, patched, verify


def test_stale():
    for name in ("codex-deepseek", "grok"):
        verify(name, manifest(name))
        try:
            verify(name, json.loads(Path(f"plugins/{name}/provider.json").read_bytes()))
        except ValueError:
            continue
        raise AssertionError(name)


def test_worker():
    worker = patched("src/acp.rs", "nix/next-machine-copy/paid.patch")
    assert 'spec.id == "grok"' in worker and 'GrokPermissionMode::Default' in worker
    assert 'provider_id != "codex-deepseek"\n        && crate::provider::uses_config_full_access' in worker


def test_one_prompt_goes_out_once():
    """Only this worker. Legacy's keeps what its signed packages ask for."""
    name = "src/provider/mod.rs"
    once = "let second_try = false;\n    second_try\n        && !visible_update"
    assert once in patched(name, "nix/next-machine-copy/once.patch")
    assert "second_try" not in Path(name).read_text()
    assert "./once.patch ]" in Path("nix/next-machine-copy/worker.nix").read_text()


def test_deepseek():
    spec = manifest("codex-deepseek")
    rt = spec["runtime"]
    assert rt["behavior"]["default_preferences"]["reasoning_effort"] == "max"
    assert spec["configuration_presets"][0]["values"]["reasoning_effort"] == "max"
    args = rt["arguments"]
    for setting in ('features.memories=false', 'model_reasoning_effort="max"',
                    'approval_policy="on-request"', 'sandbox_mode="read-only"',
                    'model_providers.deepseek-local.request_max_retries=0',
                    'model_providers.deepseek-local.stream_max_retries=0'):
        assert [v for v in args if isinstance(v, str) and v.startswith(setting.split("=")[0]+"=")] == [setting]
    assert not any(rule.get("retry_once_without_visible_update") for rule in rt["behavior"]["error_rules"])


def test_grok():
    spec = manifest("grok")
    assert spec["runtime"]["environment"]["GROK_MAX_RETRIES"] == "0"
    assert spec["runtime"]["environment"]["GROK_TURN_TRANSIENT_RETRY"] == "false"
    assert spec["runtime"]["environment"]["GROK_TITLE_REFRESH"] == "false"
    assert spec["configuration_presets"][0]["values"]["permission_mode"] == "default"
    assert spec["runtime"]["behavior"]["default_preferences"]["permission_mode"] == "default"
    assert not {"--always-approve", "--experimental-memory"}.intersection(spec["runtime"]["arguments"])


if __name__ == "__main__":
    test_deepseek()
    test_grok()
    test_worker()
    test_stale()
