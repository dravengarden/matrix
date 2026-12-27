# Archive of the earlier server

`archive-export` copies conversations out of the earlier server through the
read endpoints of its own clients. The service then serves the copy to signed-in
people, see `archive` in [the service's README](../service/README.md). This
program goes away together with the earlier server.

Run it on the earlier server's machine, as the user of the service, with a
private archive directory outside the page directory. The directory is created
on the first run, but its parent must exist.

```
archive-export export  --archive DIR --server 127.0.0.1:PORT --credential-file FILE
archive-export verify  --archive DIR
archive-export compare --archive DIR --server 127.0.0.1:PORT --credential-file FILE
archive-export compare --archive DIR --served https://NAME --cookie-file FILE
```

FILE for the export is the private device login that the earlier command line
client keeps. Prefer a login made only for the export: if the answer to a renewal
is lost, the server ends that login. The program renews it as that client does and never starts a login.
A login held through an account provider is renewed by any read command of the
client itself. The cookie file holds only the value of `__Host-session`.

| Exit | Meaning |
| --- | --- |
| 0 | Done |
| 75 | Stopped early. Give the same command later, finished sessions are kept |
| 1 | Failed, with the reason |
| 2 | The comparison found differences, listed in its output |

One request runs at a time, followed by a pause of at least `--pause-ms` and at
least the duration of the answer. A refusal, no answer, slow answers, no free
client place or a nearly full disk end the run. A repeat asks once per unchanged
session and reads changed ones again. The published archive changes only after
the whole new one was read back. If that finds damage, use `--fresh`.

A session that the server refuses with 500 or 503 ends the run too. After three
such runs, at least ten minutes apart, the next refusal leaves it out, if the
server still answers for one of three other sessions. `--allow-unreadable
SESSION` does so at once, for at most 20 named sessions. A copy from an earlier
run stays and says so. Every later run tries the session again.

The manifest lists every session that was left out: in the Trash, unreadable for
the server, always refused, a run of an automation, vanished during the run or
deleted since an earlier run. `unnamed` is the number of sessions that the server
counts but names nowhere, such as hidden helpers and old automation runs.

Texts that wait or were not sent cannot be copied, because the only answer that
has them writes to the server's database. The session's notes, its list row
(`archive_notes`) and the summary of the run say how many there are. Send or copy
them in the earlier GUI first if they matter.

A session whose server count differs from the events shown keeps both numbers.
Automations themselves, unsent texts outside a session, task outputs and review comments
are not copied. Files of a session deleted later stay on the disk, but are not
served.
