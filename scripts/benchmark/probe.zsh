if [[ -t 0 && -t 1 && -o interactive && -n "$BENCHMARK_DIR" && "$BENCHMARK_DIR" == "$ZDOTDIR" ]]; then
  setopt no_rcs
  zmodload zsh/datetime
  exec 3>"$BENCHMARK_DIR/events"
  print -u3 -- "shell $EPOCHREALTIME $$"
  stty raw -echo
  function ask {
    local result
    print -rn -- "$1"$'\e[4;7H\e[6n'
    if ! IFS= read -r -t 8 -d R result || [[ "$result" != *$'\e[4;7' ]]; then
      print -u3 -- "error $EPOCHREALTIME"
      exit 1
    fi
  }
  ask ''
  print -u3 -- "ready $EPOCHREALTIME"
  stty size >&3
  while [[ ! -e "$BENCHMARK_DIR/go" ]]; do sleep 0.1; done
  stty size >&3
  payload=$(<"$BENCHMARK_DIR/payload")
  integer i
  for i in {1..11}; do
    start=$EPOCHREALTIME
    ask ''
    print -u3 -- "ping $(( (EPOCHREALTIME - start) * 1000 ))"
  done
  for i in {1..3}; do
    start=$EPOCHREALTIME
    ask "$payload"
    print -u3 -- "burst $(( (EPOCHREALTIME - start) * 1000 ))"
  done
  print -u3 -- "done"
  exec /bin/sleep 25
fi
