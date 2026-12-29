"""Check only a staged, unsigned Linux client tree before signing."""
from pathlib import Path
import sys


def check(provider, root):
    app = root / "app"
    if provider == "deepseek-harness":
        source = (app / "cowboy-launch.mjs").read_text()
        assert '- id: llm-retry\n  disabled: true\n- id: acp' in source
    elif provider == "matrix-pi-openai":
        source = (app / "node_modules/@earendil-works/pi-coding-agent/dist/core/settings-manager.js").read_text()
        assert "getRetrySettings() {\n        return {\n            enabled: false,\n            maxRetries: 0," in source
        assert "getProviderRetrySettings() {" in source
        assert "maxRetries: this.settings.retry" not in source
        assert "maxRetries: 0," in source.split("getProviderRetrySettings() {")[1].split("}")[0]
    else:
        raise ValueError("not a supported paid client")


if __name__ == "__main__":
    check(sys.argv[1], Path(sys.argv[2]))
