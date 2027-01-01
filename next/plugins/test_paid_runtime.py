"""Check only a staged, unsigned Linux client tree before signing."""
from pathlib import Path
import sys

# One and the same client, bound to one provider by its signed contract.
PI = ("matrix-pi-openai", "matrix-pi-deepseek")


def bundle(dist):
    candidates = [p for p in (dist / "bundle/chunks").glob("*.js")
                  if "getProviderRetrySettings(){" in p.read_text()]
    if len(candidates) != 1:
        raise ValueError("Pi CLI bundle changed, review its retry settings")
    return candidates[0]


def check(provider, root):
    app = root / "app"
    if provider == "deepseek-harness":
        source = (app / "cowboy-launch.mjs").read_text()
        assert '- id: llm-retry\n  disabled: true\n- id: acp' in source
    elif provider in PI:
        source = (app / "node_modules/@earendil-works/pi-coding-agent/dist/core/settings-manager.js").read_text()
        assert "getRetrySettings() {\n        return {\n            enabled: false,\n            maxRetries: 0," in source
        assert "getProviderRetrySettings() {" in source
        assert "maxRetries: this.settings.retry" not in source
        assert "maxRetries: 0," in source.split("getProviderRetrySettings() {")[1].split("}")[0]
        cli = bundle(app / "node_modules/@earendil-works/pi-coding-agent/dist").read_text()
        assert "getRetryEnabled(){return false}" in cli
        assert "getRetrySettings(){return{enabled:false,maxRetries:0," in cli
        assert "maxRetries:0," in cli.split("getProviderRetrySettings(){")[1].split("}")[0]
    else:
        raise ValueError("not a supported paid client")


if __name__ == "__main__":
    check(sys.argv[1], Path(sys.argv[2]))
