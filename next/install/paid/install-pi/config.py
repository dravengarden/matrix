"""Only Pi OpenAI may use this entry point."""
from pathlib import Path
import runpy


def add(previous, source, share, content, out, provider, scope, account, signer, *,
        machine, cwd, generation, exit_id, network):
    if provider != "matrix-pi-openai":
        raise ValueError("expected Pi OpenAI")
    common = Path(__file__).resolve().parents[1] / "install-providers/config.py"
    return runpy.run_path(str(common))["build"](
        previous, source, share, content, out, provider, scope, account, signer,
        machine=machine, cwd=cwd, generation=generation, exit_id=exit_id, network=network)
