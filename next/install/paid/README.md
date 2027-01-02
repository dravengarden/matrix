# Offline paid account staging

There are two kits. `share-providers` adds one account that works on both Machines of the new Matrix, next to the accounts that are already there. `install-pi` and `install-providers` stage one account alone on an unused Machine.

## One account on both Machines

1. `next/plugins/repack.py` makes the new signed version of the provider. The installed versions repeat a failed request by themselves, and the builder refuses them.
2. `share-providers/share.py stage` checks that package and writes its wrapper, its pack and `candidate.json` into a new private folder. It reads no key and reaches no host.
3. Put the candidate live with `next/release/service.py accounts CANDIDATE`, never by hand with `setting.sh`. `CANDIDATE.from` lies beside it and names the settings it was made from: when the live ones changed since, the tool refuses it, and `share.py` runs again on a fresh copy. The tool refuses a new account while the service that `back` goes to does not know its provider: when the new service then failed to start, nothing could go back. Pi DeepSeek is new in service 41, so it goes on one service release later.
4. A new account stays closed until the operator opens it on the service's host: `cli account SIGN_IN_DIRECTORY/account-SCOPE.sock open 1 "reason"`. Before that the service refuses a key for it. Opening the first scope is enough for both Machines.
5. `share-providers/share.py close` stops the account once a session exists. To take it out, sign out in Settings, wait for both Machines, then use `remove`, or `back` when it never had a session. The release kit refuses a configuration that loses an account before its key is gone. `service.py back` removes an account whose provider the previous service does not know, under the same rule. A removed account can be staged again with the same package, as a new account: its earlier sessions stay readable and do not go on.

Workers of one Unix user can read what the others of that user can read. An account beside Codex and Antigravity therefore needs its own key with a spending limit at the provider, and the owner's acceptance. Claude DeepSeek is refused: it runs Claude Code, which has its own Machine.

```sh
python3 -B next/install/paid/share-providers/test_share.py "$FRESH" "$STALE"
```

## One account alone on a Machine

Keep both subdirectories together. Run install-providers/stage.py --help for the required inputs. Stage one approved, previously unused Machine per account in a private directory. Its enrollment digest and project root must already be registered. Pass the Machine ID, project path, generation, exit and network explicitly from the reviewed inventory.

The offline check only sees the supplied service configuration. Check actual host isolation, installed programs, enrollment, egress, worker generation, absence of retained workers, release signatures and budgets independently before any key transfer. No credential or network access is needed to stage. The output includes an admitted account. It requires review and service configuration validation before use.

Run these checks in the project development shell from the repository root. For the package tests use disposable, signed fixture trees arranged as PROVIDER/active/content below each input directory. STALE holds prior defaults and FRESH holds the test builds with retries disabled. The tests read release files only.

```sh
python3 -B next/install/paid/install-providers/test_placement.py
python3 -B next/install/paid/install-providers/stage-test.py "$STALE" "$FRESH"
python3 -B next/install/paid/install-providers/pack-test.py "$FRESH"
```
