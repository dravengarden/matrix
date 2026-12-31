# Offline paid account staging

Keep both subdirectories together. Run install-providers/stage.py --help for the required inputs. Stage one approved, previously unused Machine per account in a private directory. Its enrollment digest and project root must already be registered. Pass the Machine ID, project path, generation, exit and network explicitly from the reviewed inventory.

The offline check only sees the supplied service configuration. Check actual host isolation, installed programs, enrollment, egress, worker generation, absence of retained workers, release signatures and budgets independently before any key transfer. No credential or network access is needed to stage. The output includes an admitted account. It requires review and service configuration validation before use.

Run these checks in the project development shell from the repository root. For the package tests use disposable, signed fixture trees arranged as PROVIDER/active/content below each input directory. STALE holds prior defaults and FRESH holds the test builds with retries disabled. The tests read release files only.

```sh
python3 -B next/install/paid/install-providers/test_placement.py
python3 -B next/install/paid/install-providers/stage-test.py "$STALE" "$FRESH"
python3 -B next/install/paid/install-providers/pack-test.py "$FRESH"
```
