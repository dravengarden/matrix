# Sourced by the remote runner after taking its per-tree lock. The upload
# contains numbered command files. Only the train launcher adds this marker.
# Keep the PID-only queue format for readers and stale-ticket cleanup.
take_slot() {
  local base=$1 ticket=$2 space=$3 t pid ahead=0 ordinary=0 trains=0 earlier=0
  local train=0 available=0 eligible=0
  assigned=0
  # Serialize publication, priority selection and slot acquisition. Never
  # wait for a slot or a running train while holding the scheduler lock.
  exec 9>"$base/locks/schedule"
  flock 9
  if [[ ! -f $ticket ]]; then
    echo "$$" >"$base/tmp/${ticket##*/}.ticket"
    mv "$base/tmp/${ticket##*/}.ticket" "$ticket"
  fi
  for t in "$base"/queue/*; do
    read -r pid 2>/dev/null <"$t" || continue
    if [[ ! $pid =~ ^[1-9][0-9]*$ ]] || ! kill -0 "$pid" 2>/dev/null; then
      rm -f -- "$t"
      continue
    fi
    if [[ -f $base/jobs/${t##*/}/.shared-check-train ]]; then
      trains=$((trains + 1))
      if [[ $t == "$ticket" ]]; then train=1; fi
      if [[ $t < $ticket ]]; then earlier=$((earlier + 1)); fi
    else
      ordinary=$((ordinary + 1))
      if [[ $t < $ticket ]]; then ahead=$((ahead + 1)); fi
    fi
  done

  # FD 5 survives only in the selected train. Another train waits in its
  # own FIFO while ordinary work continues using every other free slot.
  exec 5>"$base/locks/shared-check-train"
  if flock -n 5; then available=1; fi
  if ((train)); then
    position="train queue position $((earlier + 1)) of $trains"
    if ((available && earlier == 0)); then
      eligible=1
      position="queue position 1 of $((ordinary + 1)) (train)"
    elif ((!available)); then
      position+=" (another train running)"
    fi
  else
    if ((available && trains)); then
      ahead=$((ahead + 1))
      ordinary=$((ordinary + 1))
    fi
    position="queue position $((ahead + 1)) of $ordinary"
    if ((ahead == 0)); then eligible=1; fi
  fi
  if ((eligible && space)); then
    n=$(<"$base/slots")
    for ((i = 1; i <= n; i++)); do
      exec 6>"$base/locks/slot$i"
      if flock -n 6; then
        assigned=1
        rm -f -- "$ticket"
        break
      fi
      exec 6>&-
    done
  fi
  if ((!assigned || !train)); then exec 5>&-; fi
  exec 9>&-
}
