"""Prepare only a private copy for a new provider release, before signing."""
from pathlib import Path
import sys
from test_paid_runtime import bundle, check


def prepare(provider, root):
    app = root / "app"
    if provider == "deepseek-harness":
        target = app / "cowboy-launch.mjs"
        substitutions = [("\n- id: acp\n  config:", "\n- id: llm-retry\n  disabled: true\n- id: acp\n  config:")]
    elif provider == "matrix-pi-openai":
        # Apply inside the OpenAI-only archive. Neither global nor project
        # preferences may re-enable a retry in the SDK or its agent loop.
        target = app / "node_modules/@earendil-works/pi-coding-agent/dist/core/settings-manager.js"
        substitutions = [
            ("enabled: this.getRetryEnabled(),", "enabled: false,"),
            ("maxRetries: this.settings.retry?.maxRetries ?? SETTINGS_DEFAULTS.retry.maxRetries,", "maxRetries: 0,"),
            ("maxRetries: this.settings.retry?.provider?.maxRetries,", "maxRetries: 0,"),
        ]
    else:
        raise ValueError("requires a private Harness or Pi OpenAI build")
    replace(root, target, substitutions)
    if provider == "matrix-pi-openai":
        # The subprocess executes dist/bundle/cli.js, independently of the
        # library entry point. Require exactly one matching compiled module.
        replace(root, bundle(target.parent.parent), [
            ("getRetryEnabled(){return this.settings.retry?.enabled??SETTINGS_DEFAULTS.retry.enabled}",
             "getRetryEnabled(){return false}"),
            ("enabled:this.getRetryEnabled(),maxRetries:this.settings.retry?.maxRetries??SETTINGS_DEFAULTS.retry.maxRetries,",
             "enabled:false,maxRetries:0,"),
            ("maxRetries:this.settings.retry?.provider?.maxRetries,", "maxRetries:0,"),
        ])
    check(provider, root)


def replace(root, target, substitutions):
    if not target.resolve().is_relative_to(root.resolve()) or target.stat().st_nlink != 1:
        raise ValueError("expected an unshared staging file")
    text = target.read_text()
    for old, new in substitutions:
        if text.count(old) != 1:
            raise ValueError("client changed, recheck retry policy")
        text = text.replace(old, new)
    target.write_text(text)


if __name__ == "__main__":
    prepare(sys.argv[1], Path(sys.argv[2]))
