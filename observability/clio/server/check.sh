#!/usr/bin/env bash
# Run from the repository root with synthetic evidence only.
set -euo pipefail
plans=observability/clio/server
TMPDIR=$(bash tools/gate-tmpdir.sh)
stream=$(mktemp -d -p "${TMPDIR:?}")
trap 'rm -f "$stream/active.jsonl"; rmdir "$stream"' EXIT
jq -nc '
  def row($s; $svc; $level; $msg; $code; $fields):
    {ts_ms:(1797156000000 + $s*1000), service:$svc, level:$level,
     msg:$msg, code:$code, fields:$fields};
  def journal($s; $level; $msg):
    row($s; "matrix.service"; $level; $msg; "journal"; {});
  def milestone($s; $id; $phase):
    row($s; "cowboy-machine"; "info"; ""; ("cowboy.session.startup." + $phase);
        {"cowboy.session.id":$id});
  journal(61; "info"; " INFO WS/HTTP listening"),
  journal(62; "warning"; " WARN sqlite_error_scope database is locked"),
  journal(63; "info"; " WARN sqlite_error_scope slow statement"),
  journal(121; "info"; " ERROR provider request failed"),
  journal(122; "error"; " ERROR Machine runtime handshake failed"),
  journal(181; "info"; "Scheduled restart job"),
  journal(182; "info"; "provider initialized"),
  row(183; "cowboy-controller"; "info"; ""; "sqlite.lock.outlier";
      {"sqlite.hold_ms":501.5, "sqlite.wait_ms":1001.25}),
  row(184; "cowboy-machine"; "info"; ""; "cowboy.logs.writer.started"; {}),
  row(185; "cowboy-machine"; "error"; ""; "cowboy.provider.request_observed"; {}),
  row(186; "cowboy-machine"; "info"; ""; "cowboy.provider.request_observed"; {}),
  row(187; "cowboy-machine"; "error"; ""; "cowboy.process.failed"; {}),
  milestone(190; "a"; "native-spawn"),
  milestone(191; "b"; "ready"),
  milestone(192; "a"; "execution-retry"),
  milestone(193; "a"; "ready"),
  milestone(194; "c"; "native-spawn"),
  milestone(260; "c"; "ready")
' > "$stream/active.jsonl"

check_plan() {
  local file="$plans/$1.toml"
  clio plan check --file "$file" --json
  clio plan run --dir "$stream" --file "$file" --to 1797156360000 --json |
    jq -e "def group(\$svc): [.results[] | select(.key == [\$svc]) | .values | map_values(.value)][0];
           .coverage == \"complete\" and ($2)"
}
check_plan volume 'group("matrix.service") |
  .rows == 7 and .warnings == 1 and .errors == 1 and
  .text_warn == 2 and .text_error == 2 and .problems == 4'
check_plan runtime '(group("matrix.service") |
  .listening == 1 and .restarts == 1 and .machine_failures == 1 and .provider_problems == 1) and
  (group("cowboy-machine") | .writer_starts == 1 and .process_failures == 1 and
  .provider_requests == 2 and .provider_failures == 1 and .ready == 3 and .retries == 1)'
check_plan sqlite 'group("matrix.service") | .busy == 1 and .scope_warn == 2'
check_plan outliers 'group("cowboy-controller") |
  .outliers == 1 and .peak_hold_ms == 501.5 and .peak_wait_ms == 1001.25'
check_plan startup '.track_loss == {} and (group("cowboy-machine") | .pairs == 1 and .peak_ms == 3000)'
clio rule check --config "$plans/replay.toml" --json
clio replay --config "$plans/replay.toml" --dir "$stream" --rule server-errors \
  --since 1797156000000 --until 1797156360000 --mode recompute --json |
  jq -e '.coverage == "complete" and [.transitions[].firing] == [true,false]'
