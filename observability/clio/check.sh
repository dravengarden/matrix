#!/usr/bin/env bash
# Run from the repository root. Only synthetic records enter the scratch stream.
set -euo pipefail
plans=observability/clio
scratch=$(bash tools/gate-tmpdir.sh)
stream=$(mktemp -d -p "$scratch")
trap 'unlink "$stream/active.jsonl"; rmdir "$stream"' EXIT
jq -nc '
  def row($s; $code; $fields):
    {ts_ms: (1797156000000 + $s*1000), service:"cowboy-web-ui", level:"info",
     code:$code, msg:"fixture", fields:$fields};
  def http($s; $ms; $extra):
    row($s; "network.http_completed";
        ({surface:"mobile", route_class:"review", duration_ms:$ms,
          visibility_start:"visible", hidden_during_request:false} + $extra));
  def failure($s):
    http($s; 1000; {status:502, kind:"http"})
    | .code="network.http_failed" | .level="warning";
  def capture($s; $id):
    row($s; "delivery.send.captured"; {surface:"desktop",mode:"send",cmid:$id});
  http(61; 100; {}),
  failure(121), failure(122),
  (http(123; 300; {status:0,kind:"abort"}) | .code="network.http_failed"),
  http(124; 50000; {hidden_during_request:true}),
  capture(125; "a"), capture(126; "b"),
  row(126.5; "queue.mutation"; {surface:"desktop",cmid:"b",op_id:"durable"}),
  row(127; "delivery.settle"; {surface:"desktop",cmid:"b"}),
  row(128; "delivery.settle"; {surface:"desktop",cmid:"a",breadcrumb:true}),
  http(181; 200; {}),
  (failure(182) | .fields.context_only=true),
  (failure(183) | .fields.visibility_start="hidden"),
  capture(340; "pending")
' > "$stream/active.jsonl"

check_plan() {
  local file="$plans/$1.toml"
  clio plan check --file "$file" --json
  clio plan run --dir "$stream" --file "$file" --to 1797156360000 --json |
    jq -e "def group(\$k): [.results[] | select(.key == \$k) | .values | map_values(.value)][0];
           .coverage == \"complete\" and ($2)"
}
check_plan events 'group(["delivery.settle","desktop"]) |
  .rows == 2 and .breadcrumbs == 1 and .correlated == 1'
check_plan admission 'group(["desktop"]) | .admitted == 1 and .distinct_ids == 1 and .peak_ms == 500'
check_plan delivery '.track_loss == {} and (.results | length) == 1 and
  group(["desktop","send"]).unsettled == 1'
check_plan http 'group(["mobile","review","visible",false]) |
  .requests == 5 and .slow == 2 and .unexpected == 2 and .peak_ms == 1000'
check_plan failures 'group(["mobile","review",502,"http"]).unexpected == 2 and
  group(["mobile","review",0,"abort"]).unexpected == 0'
clio rule check --config "$plans/replay.toml" --json
clio replay --config "$plans/replay.toml" --dir "$stream" --rule foreground-http \
  --since 1797156000000 --until 1797156360000 --mode recompute --json |
  jq -e '.coverage == "complete" and [.transitions[].firing] == [true,false]'
