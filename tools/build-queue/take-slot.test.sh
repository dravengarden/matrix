#!/usr/bin/env bash
set -euo pipefail
source tools/build-queue/take-slot.sh
base=$(mktemp -d -p "$(bash tools/gate-tmpdir.sh)")
trap 'rm -rf -- "$base"' EXIT
mkdir "$base"/{tmp,queue,locks,jobs}
echo 2 >"$base/slots"
# All simulated tickets have a live owner. Queue order follows the job IDs.
for job in {01..14}; do
  mkdir "$base/jobs/$job"
  echo $$ >"$base/queue/$job"
done
echo 99999999 >"$base/queue/00"
touch "$base/jobs/"{13,14}/.shared-check-train
exec 3>"$base/locks/slot1" 4>"$base/locks/slot2"
flock 3
flock 4
attempt() { take_slot "$base" "$base/queue/$1" "${2:-1}"; }
attempt 12
[[ $assigned == 0 && $position == "queue position 13 of 13" && ! -e "$base/queue/00" ]]
attempt 13
[[ $assigned == 0 && $position == "queue position 1 of 13 (train)" ]]
exec 3>&-
attempt 01
[[ $assigned == 0 && $position == "queue position 2 of 13" ]]
attempt 14
[[ $assigned == 0 && $position == "train queue position 2 of 2" ]]
attempt 13 0
[[ $assigned == 0 ]] # disk brake
attempt 13
[[ $assigned == 1 && $i == 1 ]]
exec 4>&-
# The parent holds the train and first slot. The next train may not
# take the other slot, nor prevent ordinary work using it.
(
  exec 5>&- 6>&-
  attempt 14
  [[ $assigned == 0 && $position == *"another train running"* ]]
  attempt 12
  [[ $assigned == 0 && $position == "queue position 12 of 12" ]]
  attempt 01
  [[ $assigned == 1 && $i == 2 ]]
)
exec 5>&- 6>&-
attempt 14
[[ $assigned == 1 && $i == 1 ]]
exec 5>&- 6>&-
attempt 02
[[ $assigned == 1 && $i == 1 ]]
echo "priority, single train, disk brake, stale tickets, FIFO and positions passed"
