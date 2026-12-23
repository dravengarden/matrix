# Sourced by the checks. `collect` reads one flat row per line and sends them
# to a private collector. Then $data has the store, until the shell exits.
# In a pipe it would run in a subshell, and nothing would stop the collector.
data=$(mktemp -d -p "$(bash tools/gate-tmpdir.sh)")
collector=
cleanup() {
  if [[ -n $collector ]]; then
    kill "$collector"
    wait "$collector" || true
  fi
  rm -r -- "${data:?}"
}
trap cleanup EXIT

collect() {
  printf '%s\n' "machine = 'fixture'" '[server]' "http_listen = '127.0.0.1:0'" \
    '[storage]' "data_dir = '$data/store'" \
    '[signals.logs]' 'enabled = true' "sync_interval = '0s'" >"$data/vela.toml"
  mkdir "$data/store"
  vela serve --config "$data/vela.toml" >"$data/serve.log" 2>&1 &
  collector=$!
  local url=
  for _ in {1..100}; do
    url=$(sed -n 's/.*listening on //p' "$data/serve.log" | head -n 1)
    [[ -n $url ]] && break
    kill -0 "$collector"
    sleep 0.1
  done
  jq -sc '
    def value:
      if type == "boolean" then {boolValue:.}
      elif type == "string" then {stringValue:.}
      elif . == floor then {intValue:tostring}
      else {doubleValue:.} end;
    def attributes: to_entries | map({key, value:(.value | value)});
    {resourceLogs: (group_by(.service) | map({
      resource: {attributes: ({"service.name": .[0].service} | attributes)},
      scopeLogs: [{logRecords: map({
        timeUnixNano: ((.ts_ms | tostring) + "000000"),
        observedTimeUnixNano: ((.ts_ms | tostring) + "000000"),
        severityNumber: {info:9, warning:13, error:17}[.level],
        eventName: .code,
        body: {stringValue: .msg},
        attributes: (.fields | attributes)
      })}]
    }))}' |
    curl --fail --silent --show-error --header 'content-type: application/json' \
      --data-binary @- "$url/v1/logs" |
    jq -e '(.partialSuccess.rejectedLogRecords // 0 | tonumber) == 0' >/dev/null
}
