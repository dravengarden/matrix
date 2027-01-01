"""Run at the guest's fake worker entry point, before provider substitution."""
import os
import sys


def check(provider, environment):
    assert provider in ("matrix-pi-openai", "matrix-pi-deepseek", "codex-deepseek", "deepseek-harness", "grok")
    for name in ("MATRIX_CALL_CONTEXT", "COWBOY_CALL_CONTEXT"):
        if name in environment:
            raise AssertionError(f"{provider} was given {name}")


if __name__ == "__main__":
    check(sys.argv[1], os.environ)
